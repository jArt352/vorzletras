//! Qué suena en Spotify (lo cuenta el propio Windows, sin iniciar sesión en ningún sitio) y la
//! letra sincronizada, que se pide a lrclib.net solo si se ha dado permiso.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Sesion,
    GlobalSystemMediaTransportControlsSessionManager as Gestor,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Marcha,
};
use windows::Storage::Streams::DataReader;
use windows::Web::Http::HttpClient;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Pista {
    pub titulo: String,
    pub artista: String,
    pub album: String,
    pub duracion: f64,
}

/// Una imagen lista para pintar.
pub struct Imagen {
    pub lado: usize,
    pub rgba: Vec<u8>,
}

pub struct Portada {
    pub nitida: Imagen,
    /// La misma, muy desenfocada: el fondo de la ventana.
    pub fondo: Imagen,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Linea {
    pub t: f64,
    pub texto: String,
    /// Cuándo empieza cada palabra (segundo, letra en la que empieza), si la letra lo trae.
    pub palabras: Vec<(f64, usize)>,
}

#[derive(Clone)]
pub enum Letra {
    SinPermiso,
    Buscando,
    Sincronizada(Arc<Vec<Linea>>),
    Plana(Arc<Vec<Linea>>),
    Instrumental,
    /// Un anuncio, o el DJ de Spotify hablando entre canción y canción.
    NoCancion,
    /// Hay letra, pero de otra versión (o se ha descartado a mano).
    OtraVersion,
    NoHay,
    SinRed,
}

#[derive(Clone)]
pub struct Estado {
    pub hay: bool,
    pub pista: Arc<Pista>,
    pub sonando: bool,
    pos: f64,
    en: Instant,
    pub portada: Option<Arc<Portada>>,
    pub letra: Letra,
}

impl Estado {
    /// Segundo de la canción ahora mismo.
    pub fn segundo(&self) -> f64 {
        let p = self.pos + if self.sonando { self.en.elapsed().as_secs_f64() } else { 0.0 };
        // Windows tarda a veces unos segundos en dar la duración: mientras tanto es 0.
        if self.pista.duracion < 1.0 { p.max(0.0) } else { p.clamp(0.0, self.pista.duracion) }
    }

    /// Dónde acaba la última línea, que empieza en `t`.
    pub fn final_tras(&self, t: f64) -> f64 {
        if self.pista.duracion > t + 1.0 { self.pista.duracion } else { t + 6.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Orden {
    Pausa,
    Siguiente,
    Anterior,
    Ir(f64),
    /// Descartar la letra de esta canción porque no cuadra, o recuperarla.
    Descartar(bool),
}

pub struct Reproductor {
    estado: Arc<Mutex<Estado>>,
    ordenes: Sender<Orden>,
    permiso: Arc<AtomicBool>,
}

impl Reproductor {
    pub fn nuevo(ctx: eframe::egui::Context, permiso: bool, demo: bool) -> Self {
        let estado = Arc::new(Mutex::new(Estado {
            hay: false,
            pista: Arc::new(Pista::default()),
            sonando: false,
            pos: 0.0,
            en: Instant::now(),
            portada: None,
            letra: if permiso { Letra::Buscando } else { Letra::SinPermiso },
        }));
        let permiso = Arc::new(AtomicBool::new(permiso));
        let (ordenes, rx) = channel();
        let (e, p) = (estado.clone(), permiso.clone());
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if demo {
                hilo_demo(e, rx, ctx);
            } else {
                hilo(e, rx, p, ctx);
            }
        });
        Self { estado, ordenes, permiso }
    }

    pub fn estado(&self) -> Estado {
        self.estado.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn ordenar(&self, o: Orden) {
        let _ = self.ordenes.send(o);
    }

    pub fn permitir_letra(&self, si: bool) {
        self.permiso.store(si, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- lo que cuenta Windows

/// Reloj del sistema en las unidades de Windows (100 ns desde 1601).
fn ahora_ft() -> i64 {
    let t = unsafe { windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime() };
    ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64
}

/// Solo Spotify: lo que se ve en el navegador u otras apps no interesa (ni se consulta).
fn sesion(g: &Gestor) -> Option<Sesion> {
    g.GetSessions()
        .ok()?
        .into_iter()
        .find(|s| s.SourceAppUserModelId().is_ok_and(|a| a.to_string().to_lowercase().contains("spotify")))
}

/// Hay algo puesto en Spotify. Para cuando no hay ventana y no hace falta saber nada más.
pub struct Oido(Option<Gestor>);

impl Oido {
    pub fn nuevo() -> Self {
        unsafe {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Oido(None)
    }

    pub fn hay(&mut self) -> bool {
        if self.0.is_none() {
            self.0 = Gestor::RequestAsync().ok().and_then(|o| o.get().ok());
        }
        self.0.as_ref().and_then(sesion).is_some()
    }
}

/// El título de la ventana de Spotify («Artista - Canción»), que nunca llega tarde.
fn titulo_ventana(h: &mut Option<isize>, mirado: &mut Instant) -> String {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
    fn texto(h: HWND) -> String {
        let mut t = [0u16; 400];
        let n = unsafe { GetWindowTextW(h, &mut t) } as usize;
        String::from_utf16_lossy(&t[..n])
    }
    unsafe extern "system" fn cada(h: HWND, lp: LPARAM) -> BOOL {
        if !IsWindowVisible(h).as_bool() || texto(h).is_empty() {
            return BOOL(1);
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if crate::exe_del_proceso(pid).to_lowercase().ends_with("\\spotify.exe") {
            *(lp.0 as *mut isize) = h.0 as isize;
            return BOOL(0);
        }
        BOOL(1)
    }
    if let Some(v) = *h {
        let t = texto(HWND(v as *mut _));
        if !t.is_empty() {
            return t;
        }
        *h = None;
    }
    if mirado.elapsed().as_secs() < 2 {
        return String::new();
    }
    *mirado = Instant::now();
    let mut v = 0isize;
    unsafe {
        let _ = EnumWindows(Some(cada), LPARAM(&mut v as *mut isize as isize));
    }
    if v == 0 {
        return String::new();
    }
    *h = Some(v);
    texto(HWND(v as *mut _))
}

/// Windows a veces se queda con el título de la canción anterior, o lo da cuando ya se ha
/// cambiado otra vez. Si la ventana de Spotify dice otra cosa, manda la ventana.
#[derive(Default)]
struct Testigo {
    /// Lo que dice la ventana y desde cuándo no coincide.
    distinta: Option<(String, Instant)>,
    /// Canción corregida, y el título (atrasado) que daba Windows.
    corregida: Option<((String, String), String)>,
}

impl Testigo {
    /// (artista, título) de la ventana, si lo que dice Windows no es lo que suena.
    fn mirar(&mut self, ventana: &str, titulo: &str, ya: Instant) -> Option<(String, String)> {
        let Some((artista, cancion)) = ventana.split_once(" - ") else {
            // En pausa la ventana no dice la canción: sigue valiendo lo último que se supo.
            self.distinta = None;
            return self.corregida.as_ref().filter(|c| c.1 == titulo).map(|c| c.0.clone());
        };
        if ventana.ends_with(&format!(" - {titulo}")) {
            (self.distinta, self.corregida) = (None, None);
            return None;
        }
        if self.distinta.as_ref().is_none_or(|d| d.0 != ventana) {
            self.distinta = Some((ventana.into(), ya));
        }
        // La ventana cambia unas milésimas antes; no hace falta corregir eso.
        let desde = self.distinta.as_ref().map_or(ya, |d| d.1);
        let espera = if self.corregida.is_some() { 0 } else { 150 };
        if ya - desde < Duration::from_millis(espera) {
            return None;
        }
        self.corregida = Some(((artista.into(), cancion.into()), titulo.into()));
        self.corregida.as_ref().map(|c| c.0.clone())
    }
}

/// Spotify puede dar varios artistas; el primero basta.
fn primero(artista: &str) -> &str {
    artista.split([',', ';']).next().unwrap_or("").trim()
}

fn leer_portada(s: &Sesion, ultima: &mut Vec<u8>) -> Option<Portada> {
    let f = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
    let n = f.Size().ok()?.min(12_000_000) as u32;
    let r = DataReader::CreateDataReader(&f).ok()?;
    let leidos = r.LoadAsync(n).ok()?.get().ok()?;
    let mut b = vec![0u8; leidos as usize];
    r.ReadBytes(&mut b).ok()?;
    if b == *ultima {
        return None;
    }
    let p = preparar_portada(image::load_from_memory(&b).ok()?)?;
    *ultima = b;
    Some(p)
}

fn preparar_portada(i: image::DynamicImage) -> Option<Portada> {
    use image::imageops::{blur, resize, FilterType};
    let (w, h) = (i.width(), i.height());
    let l = w.min(h);
    if l == 0 {
        return None;
    }
    let i = i.crop_imm((w - l) / 2, (h - l) / 2, l, l).to_rgba8();
    let nitida = resize(&i, 480, 480, FilterType::Triangle);
    let fondo = blur(&resize(&i, 48, 48, FilterType::Triangle), 6.0);
    Some(Portada {
        nitida: Imagen { lado: 480, rgba: nitida.into_raw() },
        fondo: Imagen { lado: 48, rgba: fondo.into_raw() },
    })
}

fn hilo(estado: Arc<Mutex<Estado>>, rx: Receiver<Orden>, permiso: Arc<AtomicBool>, ctx: eframe::egui::Context) {
    let mut gestor: Option<Gestor> = None;
    let guardadas: Arc<Mutex<HashMap<String, Letra>>> = Default::default();
    let mut clave = String::new();
    let mut pedida = (String::new(), Instant::now());
    let mut cambio = 0i64; // cuándo empezó esta canción, si se vio empezar
    let mut album = String::new();
    // Cuándo volver a pedir la portada: Spotify la publica un poco después que el título.
    const PORTADA: [u64; 7] = [0, 150, 400, 900, 1800, 3500, 6000];
    let (mut portada_paso, mut portada_en) = (0, Instant::now());
    let mut cruda = vec![]; // la portada tal como llegó, para no preparar dos veces la misma
    let mut agil = Instant::now(); // hasta cuándo se mira muy seguido
    let (mut ventana, mut mirado) = (None, Instant::now() - Duration::from_secs(5));
    let mut testigo = Testigo::default();
    let mut dicho = String::new(); // último título de la ventana
    let mut quieto_hasta = Instant::now(); // tras una orden propia, no hacer caso al dato viejo
    let mut leido = Instant::now() - Duration::from_secs(5);
    loop {
        let orden = rx.recv_timeout(Duration::from_millis(if Instant::now() < agil { 45 } else { 200 }));
        if matches!(orden, Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) {
            return;
        }
        // Preguntarle a Windows por la canción es lo caro. El título de la ventana de Spotify delata
        // al momento cualquier cambio; si no lo hay, basta con repasarlo de vez en cuando.
        if orden.is_err() && Instant::now() >= agil {
            let sonando = estado.lock().unwrap_or_else(|e| e.into_inner()).sonando;
            let repaso = if sonando { 500 } else { 1000 };
            if titulo_ventana(&mut ventana, &mut mirado) == dicho && leido.elapsed().as_millis() < repaso {
                continue;
            }
        }
        leido = Instant::now();
        if gestor.is_none() {
            gestor = Gestor::RequestAsync().ok().and_then(|o| o.get().ok());
        }
        let Some(s) = gestor.as_ref().and_then(sesion) else {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            if e.hay {
                e.hay = false;
                e.sonando = false;
                clave.clear();
                album.clear();
                ctx.request_repaint();
            }
            continue;
        };
        if let Ok(Orden::Descartar(si)) = orden {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            descartar(&clave, &e.pista.album, si);
            e.letra = if si { Letra::OtraVersion } else { Letra::Buscando };
            if !si {
                pedida.0.clear();
                if let Ok(mut g) = guardadas.lock() {
                    g.remove(&clave);
                }
            }
            ctx.request_repaint();
            continue;
        }
        if let Ok(o) = orden {
            let hecho = match o {
                Orden::Pausa => s.TryTogglePlayPauseAsync(),
                Orden::Siguiente => s.TrySkipNextAsync(),
                Orden::Anterior => s.TrySkipPreviousAsync(),
                Orden::Descartar(_) => continue,
                Orden::Ir(t) => s.TryChangePlaybackPositionAsync((t * 1e7) as i64),
            };
            let ok = hecho.is_ok_and(|h| h.get().unwrap_or(false));
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            if ok {
                match o {
                    Orden::Ir(t) => (e.pos, e.en) = (t, Instant::now()),
                    Orden::Pausa => {
                        (e.pos, e.en) = (e.segundo(), Instant::now());
                        e.sonando = !e.sonando;
                    }
                    // Tanto una como otra empiezan desde el principio: se ve al momento.
                    Orden::Descartar(_) => {}
                    Orden::Siguiente | Orden::Anterior => (e.pos, e.en) = (0.0, Instant::now()),
                }
                quieto_hasta = Instant::now() + Duration::from_millis(if matches!(o, Orden::Ir(_) | Orden::Pausa) { 700 } else { 250 });
            }
            agil = Instant::now() + Duration::from_millis(2500);
            ctx.request_repaint();
            continue;
        }
        let Some(p) = s.TryGetMediaPropertiesAsync().ok().and_then(|o| o.get().ok()) else { continue };
        let Ok(l) = s.GetTimelineProperties() else { continue };
        let seg = |t: windows::core::Result<windows::Foundation::TimeSpan>| t.map(|t| t.Duration as f64 / 1e7).unwrap_or(0.0);
        let txt = |t: windows::core::Result<HSTRING>| t.map(|t| t.to_string()).unwrap_or_default();
        let mut pista = Pista {
            titulo: txt(p.Title()),
            artista: txt(p.Artist()),
            album: txt(p.AlbumTitle()),
            duracion: seg(l.EndTime()) - seg(l.StartTime()),
        };
        if pista.titulo.is_empty() {
            continue; // entre canción y canción
        }
        let sonando = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|m| m == Marcha::Playing);
        let ft = ahora_ft();
        let v = titulo_ventana(&mut ventana, &mut mirado);
        let mut corregida = false;
        if let Some((a, t)) = testigo.mirar(&v, &pista.titulo, Instant::now()) {
            pista = Pista { titulo: t, artista: a, album: String::new(), duracion: pista.duracion };
            corregida = true;
        }
        if v != dicho {
            dicho = v.clone();
            agil = Instant::now() + Duration::from_millis(2500);
        }
        let nueva = format!("{}\u{1}{}", pista.titulo, primero(&pista.artista));
        let otra = nueva != clave;
        if otra {
            cambio = if clave.is_empty() { 0 } else { ft };
            clave = nueva;
            pedida.0.clear(); // aunque sea la misma de antes: la letra se ha vuelto a poner en «Buscando»
        }
        if otra || album != pista.album {
            album = pista.album.clone();
            (portada_paso, portada_en) = (0, Instant::now());
        }
        // La posición viene con la hora a la que se midió.
        let medida = l.LastUpdatedTime().map(|t| t.UniversalTime).unwrap_or(0);
        let edad = (ft - medida) as f64 / 1e7;
        let mut pos = seg(l.Position()) + if sonando && (0.0..36_000.0).contains(&edad) { edad } else { 0.0 };
        // Recién cambiada la canción, el dato aún es de la anterior.
        if cambio != 0 && medida < cambio - 15_000_000 {
            pos = if sonando { (ft - cambio) as f64 / 1e7 } else { 0.0 };
        }
        {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            let mut avisar = otra || !e.hay;
            if !e.hay || otra || (Instant::now() > quieto_hasta && (e.sonando != sonando || (e.segundo() - pos).abs() > 0.12)) {
                avisar |= e.sonando != sonando;
                (e.pos, e.en, e.sonando) = (pos, Instant::now(), sonando);
            }
            e.hay = true;
            if *e.pista != pista {
                e.pista = Arc::new(pista);
                avisar = true;
            }
            if otra {
                e.letra = if permiso.load(Ordering::Relaxed) { Letra::Buscando } else { Letra::SinPermiso };
            }
            if avisar {
                ctx.request_repaint();
            }
        }
        if corregida {
            // La portada que da Windows es la de la otra canción: mejor ninguna.
            if portada_en.elapsed().as_millis() > 500 && !cruda.is_empty() {
                cruda.clear();
                estado.lock().unwrap_or_else(|e| e.into_inner()).portada = None;
                ctx.request_repaint();
            }
        } else if portada_paso >= PORTADA.len() && cruda.is_empty() && portada_en.elapsed().as_secs() >= 9 {
            // Sin portada todavía: se sigue probando cada pocos segundos.
            (portada_paso, portada_en) = (PORTADA.len() - 1, Instant::now() - Duration::from_secs(3));
        } else if portada_paso < PORTADA.len() && portada_en.elapsed().as_millis() as u64 >= PORTADA[portada_paso] {
            portada_paso += 1;
            if let Some(c) = leer_portada(&s, &mut cruda) {
                let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
                if e.portada.as_ref().is_none_or(|a| a.nitida.rgba != c.nitida.rgba) {
                    e.portada = Some(Arc::new(c));
                    ctx.request_repaint();
                }
            }
        }

        // ---- letra
        if !permiso.load(Ordering::Relaxed) {
            let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(e.letra, Letra::SinPermiso) {
                e.letra = Letra::SinPermiso;
                ctx.request_repaint();
            }
            pedida.0.clear();
            continue;
        }
        let e = estado.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let k = clave.clone();
        if !toca_pedir(&pedida.0, &k, &e.letra, pedida.1.elapsed()) {
            continue;
        }
        pedida = (k.clone(), Instant::now());
        if no_es_cancion(&e.pista) {
            estado.lock().unwrap_or_else(|e| e.into_inner()).letra = Letra::NoCancion;
            ctx.request_repaint();
            continue;
        }
        if let Some(l) = guardadas.lock().ok().and_then(|g| g.get(&k).cloned()) {
            estado.lock().unwrap_or_else(|e| e.into_inner()).letra = l;
            ctx.request_repaint();
            continue;
        }
        let (estado, guardadas, ctx, pista) = (estado.clone(), guardadas.clone(), ctx.clone(), e.pista.clone());
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            obtener(&estado, &guardadas, &ctx, &k, &pista);
        });
    }
}

// ---------------------------------------------------------------- la letra

/// La duración y el álbum pueden llegar después: no cuentan.
fn misma(a: &Pista, b: &Pista) -> bool {
    a.titulo == b.titulo && primero(&a.artista) == primero(&b.artista)
}

fn no_es_cancion(p: &Pista) -> bool {
    let (t, a) = (p.titulo.trim().to_lowercase(), p.artista.trim().to_lowercase());
    let dj = (a.starts_with("dj ") || a == "dj") && ["siguiente", "a continuación", "up next"].contains(&t.as_str());
    dj || ["advertisement", "anuncio", "publicidad"].contains(&t.as_str()) || (a == "spotify" && (t == "spotify" || t.is_empty()))
}

/// ¿Es la letra de otra versión? Con las transiciones del DJ, Spotify acorta las canciones (hasta
/// medio minuto, a veces más), pero nunca las alarga: si dura más que la de la letra, no es la misma. Si la letra es
/// del mismo disco, es la misma grabación y se admite un recorte mayor.
fn otra_version(dura: f64, album: &str, v: &serde_json::Value) -> bool {
    let suya = v["duration"].as_f64().unwrap_or(0.0);
    let recorte = if mismo_disco(album, v) { (suya * 0.4).max(45.0) } else { 45.0 };
    dura >= 1.0 && suya >= 1.0 && (dura > suya + 4.0 || dura < suya - recorte)
}

fn mismo_disco(album: &str, v: &serde_json::Value) -> bool {
    !album.is_empty() && v["albumName"].as_str().is_some_and(|a| a.trim().to_lowercase() == album.trim().to_lowercase())
}

/// Busca la letra de una canción, comprueba que sea de esa versión y la pone.
fn obtener(estado: &Mutex<Estado>, sin_letra: &Mutex<HashMap<String, Letra>>, ctx: &eframe::egui::Context, k: &str, pista: &Pista) {
    let inicio = Instant::now();
    let mirar = || estado.lock().unwrap_or_else(|e| e.into_inner());
    // Lo que se sabe ahora de la canción, si sigue siendo la misma.
    let sigue = || Some(mirar()).filter(|e| misma(&e.pista, pista)).map(|e| (e.pista.duracion, e.pista.album.clone()));
    let poner = |l: Letra| {
        let mut e = mirar();
        // Un fallo tardío no borra una letra que ya llegó por otro intento.
        let peor = matches!(l, Letra::SinRed) && !matches!(e.letra, Letra::Buscando);
        if misma(&e.pista, pista) && !matches!(e.letra, Letra::SinPermiso) && !peor {
            e.letra = l;
            ctx.request_repaint();
        }
    };
    if descartada(k, &pista.album) {
        return poner(Letra::OtraVersion);
    }
    let con_dura = |d: f64| format!("{k}\u{1}{}", d.round());
    // Las que se guardaron sin el disco no bastan para saber si es la misma recortada: se piden otra vez.
    let sirve = |v: &serde_json::Value| v["albumName"].is_string() || !otra_version(pista.duracion, "", v);
    let v = match letra_guardada(&con_dura(pista.duracion)).or_else(|| letra_guardada(k).filter(sirve)) {
        Some(v) => v,
        None => match buscar(pista, |v| {
            if sigue().is_some_and(|s| !otra_version(s.0, &s.1, v)) {
                if let Some(l) = de_json(v) {
                    poner(l);
                }
            }
        }) {
            Ok(Some(v)) => {
                if completa(&v) {
                    guardar_letra(k, &v);
                }
                v
            }
            Ok(None) => {
                if let Ok(mut g) = sin_letra.lock() {
                    g.insert(k.into(), Letra::NoHay);
                }
                return poner(Letra::NoHay);
            }
            Err(()) => return poner(Letra::SinRed),
        },
    };
    let letra = de_json(&v).unwrap_or(Letra::NoHay);
    let puesta = sigue().is_some_and(|s| !otra_version(s.0, &s.1, &v));
    if puesta {
        poner(letra.clone());
    }
    // Recién cambiada la canción, la duración aún puede ser la de la anterior: se comprueba después.
    std::thread::sleep(Duration::from_millis(1200).saturating_sub(inicio.elapsed()));
    let Some((dura, album)) = sigue() else { return };
    if descartada(k, &album) {
        return poner(Letra::OtraVersion);
    }
    if !otra_version(dura, &album, &v) {
        if !puesta {
            poner(letra);
        }
        return;
    }
    if puesta {
        poner(Letra::OtraVersion); // que no siga a la vista la que no es
    }
    let v = buscar_por_duracion(&Pista { album, ..pista.clone() }, dura);
    if let Some(v) = &v {
        guardar_letra(&con_dura(dura), v);
    }
    poner(v.as_ref().and_then(de_json).unwrap_or(Letra::OtraVersion));
}

/// ¿Hay que pedir la letra? Nunca se queda buscando para siempre: si no llega, se insiste.
fn toca_pedir(pedida: &str, clave: &str, letra: &Letra, hace: Duration) -> bool {
    pedida != clave
        || match letra {
            Letra::Buscando => hace.as_secs() >= 12,
            Letra::SinRed => hace.as_secs() >= 8,
            _ => false,
        }
}

fn codificar(t: &str) -> String {
    t.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// «Canción - Remastered 2011», «Canción (feat. Fulano)» → «Canción».
fn limpio(t: &str) -> String {
    let mut s = t.to_string();
    for (abre, cierra) in [('(', ')'), ('[', ']')] {
        while let (Some(a), Some(b)) = (s.find(abre), s.find(cierra)) {
            if b < a {
                break;
            }
            s.replace_range(a..b + cierra.len_utf8(), "");
        }
    }
    let s = s.split(" - ").next().unwrap_or("").trim().to_string();
    if s.is_empty() { t.trim().to_string() } else { s }
}

/// Solo letras y números, en minúsculas y sin acentos: para comparar nombres escritos de varias formas.
fn llano(t: &str) -> String {
    let sin = |c| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    };
    t.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(sin).collect()
}

/// El mismo título y el mismo artista, aunque alguno lleve algo añadido («Los Tal» y «Tal», «Tal y Cual»).
fn misma_cancion(titulo: &str, artista: &str, v: &serde_json::Value) -> bool {
    let (t, a) = (llano(&limpio(titulo)), llano(artista));
    let de = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let (st, sa) = (llano(&limpio(&de("trackName"))), llano(&de("artistName")));
    !t.is_empty() && t == st && a.chars().count().min(sa.chars().count()) >= 3 && (a.contains(&sa) || sa.contains(&a))
}

/// Palabras que dicen que es otra versión, con otros tiempos: «(Live)», « - Remix»… Solo cuentan en
/// el añadido del título: «Live Forever» o «Vivo por ella» son canciones normales.
fn version(t: &str) -> Vec<&'static str> {
    const MARCAS: [&str; 18] = [
        "live", "vivo", "directo", "acoustic", "acústic", "acustic", "remix", "mix", "rmx", "slowed", "sped", "reverb", "demo", "instrumental", "karaoke",
        "unplugged", "taylor's", "cover",
    ];
    let (t, base) = (t.to_lowercase(), limpio(t).to_lowercase());
    let extra = t.replacen(&base, "", 1);
    MARCAS.into_iter().filter(|m| extra.split(|c: char| !c.is_alphanumeric() && c != '\'').any(|p| p.starts_with(m))).collect()
}

fn pedir(ruta: &str) -> Result<Option<serde_json::Value>, ()> {
    // Siempre el mismo: así la conexión queda abierta y la siguiente canción llega antes.
    static CLIENTE: std::sync::OnceLock<Option<HttpClient>> = std::sync::OnceLock::new();
    let c = CLIENTE
        .get_or_init(|| {
            let c = HttpClient::new().ok()?;
            if let Ok(a) = c.DefaultRequestHeaders().and_then(|h| h.UserAgent()) {
                let _ = a.TryParseAdd(&HSTRING::from("vorzletras"));
            }
            Some(c)
        })
        .as_ref()
        .ok_or(())?;
    let u = Uri::CreateUri(&HSTRING::from(format!("https://lrclib.net/api/{ruta}"))).map_err(|_| ())?;
    let r = c.GetAsync(&u).and_then(|o| o.get()).map_err(|_| ())?;
    if !r.IsSuccessStatusCode().unwrap_or(false) {
        // 404: no la tienen. Lo demás es un fallo del servicio y se reintenta.
        return if r.StatusCode().is_ok_and(|c| c.0 == 404) { Ok(None) } else { Err(()) };
    }
    let t = r.Content().and_then(|c| c.ReadAsStringAsync()).and_then(|o| o.get()).map_err(|_| ())?;
    Ok(serde_json::from_str(&t.to_string()).ok())
}

fn de_json(v: &serde_json::Value) -> Option<Letra> {
    if v["instrumental"].as_bool() == Some(true) {
        return Some(Letra::Instrumental);
    }
    if let Some(l) = v["syncedLyrics"].as_str().map(leer_lrc).filter(|l| !l.is_empty()) {
        return Some(Letra::Sincronizada(Arc::new(l)));
    }
    let l: Vec<Linea> = v["plainLyrics"]
        .as_str()?
        .lines()
        .map(|t| Linea { t: 0.0, texto: t.trim().into(), palabras: vec![] })
        .collect();
    l.iter().any(|l| !l.texto.is_empty()).then(|| Letra::Plana(Arc::new(l)))
}

fn archivo_letra(clave: &str) -> std::path::PathBuf {
    // FNV-1a: nombre estable para cada canción.
    let h = clave.to_lowercase().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    crate::datos().join("letras").join(format!("{h:016x}.json"))
}

/// Las canciones ya escuchadas no se vuelven a pedir.
fn letra_guardada(clave: &str) -> Option<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(archivo_letra(clave)).ok()?).ok()?;
    // Sin la duración no se puede saber si es de esta versión.
    (completa(&v) && v["duration"].as_f64().is_some()).then_some(v)
}

fn archivo_descartada(clave: &str, album: &str) -> std::path::PathBuf {
    archivo_letra(&format!("{clave}\u{1}{album}")).with_extension("no")
}

fn descartada(clave: &str, album: &str) -> bool {
    archivo_descartada(clave, album).exists()
}

fn descartar(clave: &str, album: &str, si: bool) {
    let f = archivo_descartada(clave, album);
    if si {
        let _ = f.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(f, "");
    } else {
        let _ = std::fs::remove_file(f);
    }
}

fn guardar_letra(clave: &str, v: &serde_json::Value) {
    let f = archivo_letra(clave);
    let Some(d) = f.parent() else { return };
    let _ = std::fs::create_dir_all(d);
    let mut viejas: Vec<_> = std::fs::read_dir(d)
        .map(|r| r.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect())
        .unwrap_or_default();
    viejas.sort();
    for (_, p) in viejas.iter().take(viejas.len().saturating_sub(400)) {
        let _ = std::fs::remove_file(p);
    }
    let v = serde_json::json!({ "duration": v["duration"], "albumName": v["albumName"], "instrumental": v["instrumental"], "syncedLyrics": v["syncedLyrics"], "plainLyrics": v["plainLyrics"] });
    let _ = std::fs::write(f, v.to_string());
}

/// Con tiempos (o instrumental): no hay nada mejor que esperar.
fn completa(v: &serde_json::Value) -> bool {
    matches!(de_json(v), Some(Letra::Sincronizada(_) | Letra::Instrumental))
}

/// No se manda la duración: con las transiciones de Spotify, Windows da una más corta que la real
/// y se acabaría eligiendo otra versión, descuadrada.
/// Si solo aparece el texto sin tiempos, `mientras` lo recibe y se sigue buscando.
fn buscar(p: &Pista, mientras: impl Fn(&serde_json::Value)) -> Result<Option<serde_json::Value>, ()> {
    let marcas = version(&p.titulo);
    // De un remix o un directo no vale la letra de la canción normal.
    let titulo = if marcas.is_empty() { limpio(&p.titulo) } else { p.titulo.trim().to_string() };
    let es_esta = |v: &serde_json::Value| v["trackName"].as_str().is_some_and(|t| version(t) == marcas);
    let artista = primero(&p.artista).to_string();
    let mut exacta = format!("get?track_name={}&artist_name={}", codificar(&p.titulo), codificar(&artista));
    if !p.album.is_empty() {
        exacta += &format!("&album_name={}", codificar(&p.album));
    }
    let suelta = format!("get?track_name={}&artist_name={}", codificar(&titulo), codificar(&artista));
    let mut rutas = vec![exacta];
    if rutas[0] != suelta {
        rutas.push(suelta);
    }
    // Las dos a la vez. La del disco exacto tiene preferencia, pero solo se la espera un momento.
    let (tx, rx) = channel();
    let n = rutas.len();
    for (i, r) in rutas.into_iter().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let _ = tx.send((i, pedir(&r)));
        });
    }
    let (mut mejor, mut fallo): (Option<serde_json::Value>, bool) = (None, false);
    for _ in 0..n {
        let tope = if mejor.as_ref().is_some_and(completa) { Duration::from_millis(250) } else { Duration::from_secs(20) };
        match rx.recv_timeout(tope) {
            Ok((i, Ok(Some(v)))) if de_json(&v).is_some() && es_esta(&v) => {
                let gana = i == 0 && completa(&v);
                if mejor.is_none() || completa(&v) {
                    mejor = Some(v);
                }
                if gana {
                    break;
                }
            }
            Ok((_, Ok(_))) => {}
            Ok((_, Err(()))) => fallo = true,
            Err(_) => {
                fallo |= mejor.is_none();
                break;
            }
        }
    }
    // Último recurso, mucho más lento: buscar por parecido.
    if !mejor.as_ref().is_some_and(completa) && !(mejor.is_none() && fallo) {
        if let Some(v) = &mejor {
            mientras(v);
        }
        // Con una referencia, solo versiones que duren lo mismo: otra iría descuadrada.
        let dura = mejor.as_ref().and_then(|v| v["duration"].as_f64());
        let vale = |x: &&serde_json::Value| completa(x) && es_esta(x) && dura.is_none_or(|d| (x["duration"].as_f64().unwrap_or(0.0) - d).abs() <= 3.0);
        match pedir(&format!("search?track_name={}&artist_name={}", codificar(&titulo), codificar(&artista))) {
            Ok(Some(serde_json::Value::Array(v))) => {
                let x = v.iter().find(vale).or_else(|| v.iter().find(|x| mejor.is_none() && de_json(x).is_some() && es_esta(x)));
                if let Some(x) = x {
                    mejor = Some(x.clone());
                }
            }
            Ok(_) => {}
            Err(()) => fallo = true,
        }
        // Puede estar con el artista escrito de otra forma: se busca solo el título y se comprueba aquí.
        if mejor.is_none() && !fallo {
            match pedir(&format!("search?track_name={}", codificar(&limpio(&titulo)))) {
                Ok(Some(serde_json::Value::Array(v))) => {
                    let valen: Vec<_> = v.iter().filter(|x| es_esta(x) && de_json(x).is_some() && misma_cancion(&titulo, &artista, x)).collect();
                    mejor = valen.iter().find(|x| completa(x)).or(valen.first()).map(|x| (*x).clone());
                }
                Ok(_) => {}
                Err(()) => fallo = true,
            }
        }
    }
    // Si algo falló no se puede asegurar que no la tengan.
    if mejor.is_none() && fallo { Err(()) } else { Ok(mejor) }
}

/// La letra sincronizada de la versión que dura lo que esta.
fn buscar_por_duracion(p: &Pista, dura: f64) -> Option<serde_json::Value> {
    let r = pedir(&format!("search?track_name={}&artist_name={}", codificar(&limpio(&p.titulo)), codificar(primero(&p.artista)))).ok()??;
    la_mas_parecida(r.as_array()?, p, dura).cloned()
}

/// La que dura casi lo mismo, sin contar remixes ni directos. Si no hay, la del mismo disco: será esta, recortada.
fn la_mas_parecida<'a>(v: &'a [serde_json::Value], p: &Pista, dura: f64) -> Option<&'a serde_json::Value> {
    let marcas = version(&p.titulo);
    let de = |x: &serde_json::Value, k: &str| version(x[k].as_str().unwrap_or(""));
    let es_esta = |x: &serde_json::Value| de(x, "trackName") == marcas && (mismo_disco(&p.album, x) || de(x, "albumName").iter().all(|m| marcas.contains(m)));
    let lejos = |x: &serde_json::Value| (x["duration"].as_f64().unwrap_or(0.0) - dura).abs();
    let vale = |x: &serde_json::Value| lejos(x) <= 4.0 || (mismo_disco(&p.album, x) && !otra_version(dura, &p.album, x));
    v.iter()
        .filter(|x| completa(x) && x["duration"].as_f64().is_some_and(|d| d >= 1.0) && es_esta(x) && vale(x))
        .min_by(|a, b| lejos(a).total_cmp(&lejos(b)))
}

/// «mm:ss.cc» en segundos.
fn marca(t: &str) -> Option<f64> {
    let (m, s) = t.split_once(':')?;
    Some(m.trim().parse::<f64>().ok()? * 60.0 + s.trim().replace(':', ".").parse::<f64>().ok()?)
}

/// Formato LRC: «[mm:ss.cc] texto», con «<mm:ss.cc>» delante de cada palabra si es ampliado.
pub fn leer_lrc(t: &str) -> Vec<Linea> {
    let mut v = vec![];
    for fila in t.lines() {
        let mut resto = fila.trim();
        let mut tiempos = vec![];
        while let Some((m, r)) = resto.strip_prefix('[').and_then(|r| r.split_once(']')) {
            match marca(m) {
                Some(s) => tiempos.push(s),
                None => break,
            }
            resto = r.trim_start();
        }
        let (mut texto, mut palabras) = (String::new(), vec![]);
        while let Some((antes, r)) = resto.split_once('<') {
            texto.push_str(antes);
            match r.split_once('>').and_then(|(m, r)| Some((marca(m)?, r))) {
                Some((s, r)) => {
                    palabras.push((s, texto.chars().count()));
                    resto = r;
                }
                None => {
                    texto.push('<');
                    resto = r;
                }
            }
        }
        texto.push_str(resto);
        let texto = texto.trim_end().to_string();
        for s in tiempos {
            v.push(Linea { t: s, texto: texto.clone(), palabras: palabras.clone() });
        }
    }
    v.sort_by(|a, b| a.t.total_cmp(&b.t));
    v
}

/// Cuántas letras de la línea se llevan cantadas. Con marcas por palabra es exacto; si no, se
/// estima: se canta a ritmo normal y se espera a la línea siguiente.
pub fn cantado(l: &Linea, siguiente: f64, s: f64) -> f32 {
    let n = l.texto.chars().count() as f64;
    if n == 0.0 || s <= l.t {
        return 0.0;
    }
    if l.palabras.len() > 1 {
        let mut hecho = 0.0;
        for (i, (t, c)) in l.palabras.iter().enumerate() {
            let (t2, c2) = l.palabras.get(i + 1).map(|p| (p.0, p.1 as f64)).unwrap_or((siguiente.min(t + 1.2), n));
            if s >= *t {
                hecho = *c as f64 + (c2 - *c as f64) * ((s - t) / (t2 - t).max(0.05)).min(1.0);
            }
        }
        return hecho as f32;
    }
    let dura = ((siguiente - l.t) * 0.94).min(0.7 + n * 0.125).max(0.2);
    (n * ((s - l.t) / dura).min(1.0)) as f32
}

/// Línea que toca en ese segundo (None: aún no empieza).
pub fn actual(v: &[Linea], s: f64) -> Option<usize> {
    v.partition_point(|l| l.t <= s).checked_sub(1)
}

// ---------------------------------------------------------------- demostración

/// Canción inventada para enseñar y probar la ventana sin Spotify ni internet.
fn hilo_demo(estado: Arc<Mutex<Estado>>, rx: Receiver<Orden>, ctx: eframe::egui::Context) {
    let texto = "[00:04.00]Se apaga la pantalla y queda el mar\n[00:08.00]<00:08.00>Las <00:08.30>luces <00:08.80>van <00:09.10>bailando <00:10.00>en <00:10.20>el <00:10.40>cristal\n[00:12.00]Una ventana pequeña que se deja llevar de un borde al otro sin perder el compás\n[00:18.00]\n[00:25.00]Y si la agrandas, canta más\n[00:29.00]Y si la encoges, sigue igual\n[00:33.00]Cada palabra a su lugar\n[00:37.00]Se apaga la pantalla y queda el mar\n[00:42.00]\n[00:50.00]Fin de la prueba";
    let mut img = image::RgbaImage::new(300, 300);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (u, v) = (x as f32 / 300.0, y as f32 / 300.0);
        let d = ((u - 0.68).powi(2) + (v - 0.34).powi(2)).sqrt();
        *p = if d < 0.17 {
            image::Rgba([255, 214, 150, 255])
        } else {
            let onda = ((u * 9.0 + v * 14.0).sin() * 18.0) * (v > 0.6) as u8 as f32;
            image::Rgba([(226.0 - 150.0 * v + onda) as u8, (96.0 + 20.0 * u + onda) as u8, (120.0 + 90.0 * v + onda) as u8, 255])
        };
    }
    {
        let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
        e.hay = true;
        e.sonando = true;
        e.pista = Arc::new(Pista { titulo: "Canción de prueba".into(), artista: "VorzLetras".into(), album: "Demostración".into(), duracion: 56.0 });
        e.portada = preparar_portada(image::DynamicImage::ImageRgba8(img)).map(Arc::new);
        e.letra = Letra::Sincronizada(Arc::new(leer_lrc(texto)));
        e.en = Instant::now();
    }
    ctx.request_repaint();
    while let Ok(o) = rx.recv() {
        let mut e = estado.lock().unwrap_or_else(|e| e.into_inner());
        let s = e.segundo();
        (e.pos, e.en) = match o {
            Orden::Ir(t) => (t, Instant::now()),
            Orden::Pausa => (s, Instant::now()),
            _ => (0.0, Instant::now()),
        };
        if o == Orden::Pausa {
            e.sonando = !e.sonando;
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_lrc_normal_y_repetido() {
        let v = leer_lrc("[ar:Alguien]\n[00:10.50]Uno\n[00:05.00][01:00.00] Dos\n[00:20.00]\nsin marca");
        let r: Vec<(f64, &str)> = v.iter().map(|l| (l.t, l.texto.as_str())).collect();
        assert_eq!(r, [(5.0, "Dos"), (10.5, "Uno"), (20.0, ""), (60.0, "Dos")]);
    }

    #[test]
    fn lee_lrc_por_palabras() {
        let v = leer_lrc("[00:01.00]<00:01.00>Hola <00:02.00>mundo");
        assert_eq!(v[0].texto, "Hola mundo");
        assert_eq!(v[0].palabras, [(1.0, 0), (2.0, 5)]);
        assert_eq!(cantado(&v[0], 9.0, 1.5), 2.5);
        assert_eq!(cantado(&v[0], 9.0, 8.0), 10.0);
    }

    #[test]
    fn avanza_sin_pasarse() {
        let l = Linea { t: 10.0, texto: "a".repeat(20), palabras: vec![] };
        assert_eq!(cantado(&l, 12.0, 9.0), 0.0);
        assert_eq!(cantado(&l, 12.0, 12.0), 20.0);
        // Con mucha pausa detrás, no se estira hasta la línea siguiente.
        assert_eq!(cantado(&l, 60.0, 14.0), 20.0);
        let v = [l.clone(), Linea { t: 20.0, ..l }];
        assert_eq!((actual(&v, 5.0), actual(&v, 10.0), actual(&v, 25.0)), (None, Some(0), Some(1)));
    }

    #[test]
    fn limpia_titulos() {
        assert_eq!(limpio("Tema - Remastered 2011"), "Tema");
        assert_eq!(limpio("Tema (feat. Otra) [Live]"), "Tema");
        assert_eq!(limpio("(Entre paréntesis)"), "(Entre paréntesis)");
        assert_eq!(codificar("Año ñ&"), "A%C3%B1o%20%C3%B1%26");
    }

    #[test]
    fn nunca_se_queda_buscando() {
        let s = Duration::from_secs;
        assert!(toca_pedir("", "a", &Letra::Buscando, s(0)));
        assert!(!toca_pedir("a", "a", &Letra::Buscando, s(3)));
        assert!(toca_pedir("a", "a", &Letra::Buscando, s(12)));
        assert!(toca_pedir("a", "a", &Letra::SinRed, s(8)));
        assert!(!toca_pedir("a", "a", &Letra::NoHay, s(99)));
        let p = |d: f64| Pista { titulo: "t".into(), artista: "a".into(), album: "b".into(), duracion: d };
        assert!(misma(&p(206.0), &p(0.0)));
        let otra = Pista { titulo: "t".into(), artista: "z".into(), album: "b".into(), duracion: 206.0 };
        assert!(!misma(&p(206.0), &otra));
    }

    #[test]
    fn distingue_versiones() {
        assert_eq!(version("Tema - Remix"), vec!["remix"]);
        assert_eq!(version("The Reason - Live From The Wiltern"), vec!["live"]);
        assert_eq!(version("Tema (En Vivo) [Acústico]"), vec!["vivo", "acústic"]);
        for t in ["Live Forever", "Vivo Por Ella", "Tema - 2020 Remaster", "Tema (feat. Otra)", "Tema - Radio Edit"] {
            assert!(version(t).is_empty(), "{t}");
        }
        let v = |d: f64| serde_json::json!({ "duration": d });
        assert!(otra_version(250.4, "", &v(227.0))); // remix más largo
        assert!(!otra_version(259.7, "", &v(290.0))); // recortada por el DJ
        assert!(!otra_version(206.0, "", &v(218.0)) && !otra_version(228.0, "", &v(227.0)));
        assert!(!otra_version(0.0, "", &v(227.0))); // aún no se sabe
        assert!(otra_version(150.0, "", &v(227.0)));
        // Muy recortada: vale si es del mismo disco, no si es de otro.
        let v = serde_json::json!({ "duration": 288.0, "albumName": "El Disco" });
        assert!(!otra_version(242.2, "el disco", &v) && otra_version(242.2, "Otro", &v) && otra_version(242.2, "", &v));
        assert!(otra_version(150.0, "El Disco", &v) && otra_version(300.0, "El Disco", &v));
    }

    #[test]
    fn elige_la_que_dura_lo_mismo() {
        let v = |d: f64, disco: &str| serde_json::json!({ "trackName": "Tema", "albumName": disco, "duration": d, "syncedLyrics": "[00:01.00]a" });
        let p = Pista { titulo: "Tema".into(), artista: "a".into(), album: "El Disco".into(), duracion: 190.75 };
        let cual = |v: &[serde_json::Value], d: f64| la_mas_parecida(v, &p, d).map(|x| x["duration"].as_f64().unwrap());
        // Una entrada mal hecha, un remix y la del vídeo, más larga.
        let hay = [v(90.0, "El Disco"), v(191.0, "Tema (Tal remix)"), v(217.0, "El Disco"), v(194.0, "el disco"), v(193.0, "Tema")];
        assert_eq!(cual(&hay, 190.75), Some(193.0));
        assert_eq!(cual(&hay[..3], 190.75), Some(217.0));
        assert_eq!(cual(&hay[..2], 190.75), None);
        // Recortada: solo vale la del mismo disco, aunque otra se acerque algo más.
        assert_eq!(cual(&[v(180.0, "Otro"), v(200.0, "El Disco")], 170.0), Some(200.0));
        assert_eq!(cual(&[v(180.0, "Otro")], 170.0), None);
        assert_eq!(cual(&hay, 250.0), None);
    }

    #[test]
    fn reconoce_la_cancion_escrita_de_otra_forma() {
        let v = |t: &str, a: &str| serde_json::json!({ "trackName": t, "artistName": a });
        assert!(misma_cancion("Canción", "Los Tales", &v("cancion (Official Audio)", "Tales")));
        assert!(misma_cancion("Canción", "Tales", &v("Canción", "Tales & Cuales")));
        assert!(!misma_cancion("Canción", "Tales", &v("Otra canción", "Tales")));
        assert!(!misma_cancion("Canción", "Tales", &v("Canción", "Cuales")) && !misma_cancion("Canción", "Tales", &v("Canción", "")));
    }

    #[test]
    fn distingue_lo_que_no_es_cancion() {
        let p = |t: &str, a: &str| Pista { titulo: t.into(), artista: a.into(), album: String::new(), duracion: 0.0 };
        assert!(no_es_cancion(&p("Siguiente", "DJ Fabi")) && no_es_cancion(&p("Advertisement", "Spotify")));
        assert!(!no_es_cancion(&p("Siguiente", "Otra")) && !no_es_cancion(&p("Titanium", "DJ Snake")));
    }

    #[test]
    fn la_ventana_corrige_a_windows() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut t = Testigo::default();
        let hoy = Some(("Dos".to_string(), "Hoy".to_string()));
        assert!(t.mirar("Uno, Otro - Ayer - Live", "Ayer - Live", ms(0)).is_none());
        // Cambia la ventana; Windows aún no: se le da un momento y luego se la cree a ella.
        assert!(t.mirar("Dos - Hoy", "Ayer - Live", ms(100)).is_none());
        assert_eq!(t.mirar("Dos - Hoy", "Ayer - Live", ms(400)), hoy);
        // En pausa la ventana pone «Spotify Premium»: no se vuelve a la anterior.
        assert_eq!(t.mirar("Spotify Premium", "Ayer - Live", ms(450)), hoy);
        assert!(t.mirar("Spotify Premium", "Hoy", ms(480)).is_none());
        assert!(t.mirar("Dos - Hoy", "Hoy", ms(500)).is_none());
        // Windows anuncia tarde una por la que ya se pasó: sigue mandando la ventana.
        assert!(t.mirar("Dos - Hoy", "Mañana", ms(4000)).is_none());
        assert_eq!(t.mirar("Dos - Hoy", "Mañana", ms(4300)), hoy);
    }

    /// Solo mira: ¿da Windows la portada de lo que suena?
    #[test]
    #[ignore]
    fn portada_de_spotify() {
        unsafe {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for _ in 0..4 {
            let t = Instant::now();
            let g = Gestor::RequestAsync().unwrap().get().unwrap();
            let Some(s) = sesion(&g) else { return println!("sin sesión") };
            let p = s.TryGetMediaPropertiesAsync().unwrap().get().unwrap();
            let f = p.Thumbnail().and_then(|t| t.OpenReadAsync()).map(|o| o.get());
            println!("«{}» portada {:?} en {} ms; preparada {}", p.Title().unwrap_or_default(), f.map(|f| f.and_then(|f| Ok((f.Size()?, f.ContentType()?)))), t.elapsed().as_millis(), leer_portada(&s, &mut vec![]).is_some());
            std::thread::sleep(Duration::from_millis(1500));
        }
    }

    /// Pulsa los botones en el Spotify abierto y cronometra. No imprime la letra.
    #[test]
    #[ignore]
    fn botones_con_spotify() {
        let r = Reproductor::nuevo(eframe::egui::Context::default(), true, false);
        std::thread::sleep(Duration::from_millis(2500));
        let (mut ventana, mut mirado) = (None, Instant::now() - Duration::from_secs(5));
        let prueba = |nombre: &str, ordenes: &[Orden], seg: f64, v: &mut Option<isize>, m: &mut Instant| {
            let t = Instant::now();
            for o in ordenes {
                r.ordenar(*o);
                std::thread::sleep(Duration::from_millis(180));
            }
            let (mut bien, mut letra) = (None, None);
            while t.elapsed().as_secs_f64() < seg {
                let e = r.estado();
                let w = titulo_ventana(v, m);
                if w.ends_with(&format!(" - {}", e.pista.titulo)) {
                    bien.get_or_insert(t.elapsed().as_millis());
                } else {
                    (bien, letra) = (None, None);
                }
                if bien.is_some() && !matches!(e.letra, Letra::Buscando) && letra.is_none() {
                    letra = Some((t.elapsed().as_millis(), match e.letra { Letra::Sincronizada(_) => "sincronizada", Letra::Plana(_) => "plana", Letra::NoHay => "no hay", Letra::SinRed => "sin red", _ => "otra" }));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let e = r.estado();
            println!("{nombre}: «{}» título correcto {bien:?} ms, letra {letra:?}, segundo {:.1}, dura {:.0}", e.pista.titulo, e.segundo(), e.pista.duracion);
        };
        let (v, m) = (&mut ventana, &mut mirado);
        prueba("siguiente", &[Orden::Siguiente], 8.0, v, m);
        prueba("siguiente", &[Orden::Siguiente], 8.0, v, m);
        prueba("anterior x2", &[Orden::Anterior, Orden::Anterior], 6.0, v, m);
        prueba("anterior x1", &[Orden::Anterior], 3.0, v, m);
        prueba("siguiente x3", &[Orden::Siguiente; 3], 8.0, v, m);
    }

    /// Usa internet: `cargo test en_red -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn letra_en_red() {
        let p = Pista { titulo: "Silent Night - Remastered".into(), artista: "Bing Crosby".into(), album: String::new(), duracion: 158.0 };
        println!("{}", match buscar(&p, |_| {}).map(|v| v.as_ref().and_then(de_json)) {
            Ok(Some(Letra::Sincronizada(v))) => format!("sincronizada, {} líneas", v.len()),
            Ok(Some(Letra::Plana(v))) => format!("plana, {} líneas", v.len()),
            Ok(None) => "no hay".into(),
            Err(()) => "sin red".into(),
            _ => "otra".into(),
        });
        // Spotify la recorta más de lo normal, y también se encuentra con el artista mal escrito.
        let c = Pista { titulo: "El Che y los Rolling Stones".into(), artista: "Los Rancheros".into(), album: "Ni por Todo el Oro del Mundo".into(), duracion: 242.2 };
        let v = buscar(&c, |_| {}).unwrap().unwrap();
        assert!(completa(&v) && !otra_version(c.duracion, &c.album, &v), "{}", v["duration"]);
        let c = Pista { artista: "Los Rancheros Oficial".into(), album: String::new(), ..c };
        assert!(completa(&buscar(&c, |_| {}).unwrap().unwrap()));
        let c = Pista { titulo: "On My Way".into(), artista: "Alan Walker".into(), album: "World Of Walker".into(), duracion: 190.75 };
        let v = buscar_por_duracion(&c, c.duracion).unwrap();
        println!("con una entrada mala delante: {} s", v["duration"]);
        assert!((v["duration"].as_f64().unwrap() - 193.0).abs() < 1.5);
        let n = Pista { titulo: "zzqx prueba inexistente".into(), artista: "zzqx".into(), album: String::new(), duracion: 100.0 };
        assert!(matches!(buscar(&n, |_| {}), Ok(None)));
        // La versión con B.o.B dura 250 s y solo existe la letra de la normal, de 227.
        let r = Pista { titulo: "The One That Got Away".into(), artista: "Katy Perry".into(), album: "The One That Got Away (feat. B.o.B)".into(), duracion: 250.4 };
        let v = buscar(&r, |_| {}).unwrap().unwrap();
        assert!(buscar_por_duracion(&r, 250.4).is_none());
        assert!(otra_version(250.4, &r.album, &v) && !otra_version(227.0, &r.album, &v));
    }
}
