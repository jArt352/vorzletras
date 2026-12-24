//! Reproductor flotante de Spotify con la letra en modo karaoke.
//!
//! Se arrastra desde cualquier sitio, se agranda desde los bordes y se pega a los de la
//! pantalla. Según el tamaño, cambia de formato.

use crate::dormido::{self, Sigue};
use crate::menu::{self, Nodo};
use crate::musica::{self, Estado, Letra, Linea, Orden, Reproductor};
use crate::nueva::Nueva;
use crate::sistema::{self, Icono};
use crate::{abrir, blanco, datos, estilo_de_sistema, hwnd, poner_estilo, seguir_fondo, tono, velo, CRISTAL, TENUE, TEXTO};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Context, CornerRadius, CursorIcon, FontFamily, FontId, Galley, Id, Painter,
    Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, Vec2,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const TITULO: &str = "VorzLetras · Reproductor"; // distinto del de una carpeta con ese nombre
const AIRE: f32 = 12.0; // margen transparente alrededor, para la sombra
const RADIO: u8 = 18;
const SEPARA: f32 = 8.0; // distancia al borde cuando se ancla
const IMAN: f32 = 16.0;
const MIN: Vec2 = vec2(280.0, 76.0);
const MAX: Vec2 = vec2(900.0, 1000.0);
const FUERTE: &str = "fuerte";

// ---------------------------------------------------------------- lo que se recuerda

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Preferencias {
    /// Está activado: se abre al iniciar sesión.
    activo: bool,
    /// Dónde está este programa, para que otros (la Barra) puedan abrirlo.
    exe: String,
    /// Sitio y tamaño del panel, en píxeles (0 de ancho: aún sin colocar).
    x: i32,
    y: i32,
    ancho: i32,
    alto: i32,
    /// A qué borde está pegado: -1 izquierda/arriba, 1 derecha/abajo, 0 a ninguno.
    ancla: (i32, i32),
    karaoke: bool,
    encima: bool,
    fijo: bool,
    /// Permiso para pedir la letra a lrclib.net.
    letra: bool,
    /// Se esconde mientras la ventana de Spotify está delante.
    auto: bool,
    /// Adelanto de la letra, en segundos.
    ajuste: f64,
    /// El programa se pone al día solo.
    actualizar: bool,
}

impl Default for Preferencias {
    fn default() -> Self {
        Self {
            activo: false,
            exe: String::new(),
            x: 0,
            y: 0,
            ancho: 0,
            alto: 0,
            ancla: (1, 1),
            karaoke: true,
            encima: true,
            fijo: false,
            letra: false,
            auto: true,
            ajuste: 0.0,
            actualizar: true,
        }
    }
}

fn archivo() -> PathBuf {
    datos().join("ajustes.json")
}

fn cargar() -> Preferencias {
    std::fs::read_to_string(archivo()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn guardar(p: &Preferencias) {
    if let Ok(t) = serde_json::to_string_pretty(p) {
        let _ = std::fs::write(archivo(), t);
    }
}

fn ventana() -> Option<HWND> {
    unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(TITULO)).ok() }
}

pub fn activo() -> bool {
    cargar().activo
}

pub fn apuntar_exe(exe: &std::path::Path) {
    let mut p = cargar();
    p.exe = exe.display().to_string();
    guardar(&p);
}

pub fn abierto() -> bool {
    ventana().is_some()
}

/// Está a la vista (escondido tiene una región vacía).
fn visible() -> bool {
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, NULLREGION};
    ventana().is_some_and(|h| unsafe { GetWindowRgnBox(h, &mut RECT::default()) != NULLREGION })
}

/// Lo enseña o lo esconde. Es la misma señal que usa la Barra.
pub fn senal() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::Threading::CreateEventW;
    unsafe { CreateEventW(None, false, false, &HSTRING::from("Local\\VorzLetrasAlternar")).ok() }
}

/// Lo enseña si está abierto pero escondido.
pub fn sacar() {
    if visible() {
        return;
    }
    if let Some(e) = senal() {
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(e);
            let _ = windows::Win32::Foundation::CloseHandle(e);
        }
    }
}

/// Cierra la ventana sin cambiar si está puesto o no.
pub fn cerrar() {
    if let Some(h) = ventana() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let t = Instant::now();
        while ventana().is_some() && t.elapsed().as_secs() < 2 {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

fn poner(si: bool) {
    let mut p = cargar();
    if p.activo != si {
        p.activo = si;
        guardar(&p);
    }
}

pub fn activar() {
    poner(true);
}

pub fn desactivar() {
    poner(false);
    cerrar();
}

/// Lo que se elige en el menú de clic derecho.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Elegido {
    Karaoke,
    Encima,
    Fijo,
    Auto,
    Minimizar,
    /// Que se abra al iniciar sesión, o que no.
    Arranque,
    /// Que el programa se actualice solo, o que no.
    Actualizar,
    /// Los del fondo de pantalla, en todo el kit.
    Colores,
    CerrarSpotify,
    /// Apagarlo del todo; cerrarlo solo lo quita hasta que se vuelva a abrir Spotify.
    Desactivar,
    Letra,
    Ajuste(f64),
    /// La letra no cuadra: no enseñarla más en esta canción (o volver a enseñarla).
    Descartar(bool),
    Tamano(f32, f32),
    Spotify,
    Cerrar,
}

// ---------------------------------------------------------------- sitio y tamaño (píxeles)

#[derive(Clone, Copy, PartialEq, Debug)]
struct Caja {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

fn area() -> Caja {
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    Caja { x0: r.left as f32, y0: r.top as f32, x1: r.right as f32, y1: r.bottom as f32 }
}

/// El área de la pantalla en la que está el punto (con varios monitores).
fn area_en(x: f32, y: f32) -> Caja {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    unsafe {
        let m = MonitorFromPoint(POINT { x: x as i32, y: y as i32 }, MONITOR_DEFAULTTONEAREST);
        let mut i = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut i).as_bool() {
            let r = i.rcWork;
            return Caja { x0: r.left as f32, y0: r.top as f32, x1: r.right as f32, y1: r.bottom as f32 };
        }
    }
    area()
}

/// Mueve el panel; cerca de un borde (o del centro) se pega. Devuelve también a qué se pegó.
fn mover(c: Caja, a: Caja, separa: f32, iman: f32) -> (Caja, (i32, i32)) {
    let eje = |v0: f32, v1: f32, a0: f32, a1: f32| -> (f32, i32) {
        let l = v1 - v0;
        // Los bordes son un tope: por mucho que se empuje, no se sale.
        let v0 = v0.clamp(a0 + separa, (a1 - separa - l).max(a0 + separa));
        let opciones = [(a0 + separa, -1), (a1 - separa - l, 1), ((a0 + a1 - l) / 2.0, 0)];
        match opciones.into_iter().filter(|o| (o.0 - v0).abs() <= iman).min_by(|p, q| (p.0 - v0).abs().total_cmp(&(q.0 - v0).abs())) {
            Some(o) => o,
            None => (v0, 0),
        }
    };
    let (x, ax) = eje(c.x0, c.x1, a.x0, a.x1);
    let (y, ay) = eje(c.y0, c.y1, a.y0, a.y1);
    (Caja { x0: x, y0: y, x1: x + c.x1 - c.x0, y1: y + c.y1 - c.y0 }, (ax, ay))
}

/// Cambia el tamaño tirando de los lados indicados (-1, 0, 1 en cada eje).
fn estirar(c: Caja, lados: (i32, i32), d: (f32, f32), a: Caja, separa: f32, iman: f32, ppp: f32) -> Caja {
    let eje = |v0: f32, v1: f32, lado: i32, d: f32, a0: f32, a1: f32, min: f32, max: f32| -> (f32, f32) {
        let pega = |v: f32, g: f32| if (v - g).abs() <= iman { g } else { v };
        match lado {
            -1 => (pega(v0 + d, a0 + separa).max(a0 + separa).clamp(v1 - max, v1 - min), v1),
            1 => (v0, pega(v1 + d, a1 - separa).min(a1 - separa).clamp(v0 + min, v0 + max)),
            _ => (v0, v1),
        }
    };
    let (x0, x1) = eje(c.x0, c.x1, lados.0, d.0, a.x0, a.x1, MIN.x * ppp, MAX.x * ppp);
    let (y0, y1) = eje(c.y0, c.y1, lados.1, d.1, a.y0, a.y1, MIN.y * ppp, MAX.y * ppp);
    Caja { x0, y0, x1, y1 }
}

/// Lo recoloca cuando cambia el área libre (la barra pasa a otro borde, otra resolución…).
fn recolocar(c: Caja, ancla: (i32, i32), a: Caja, separa: f32) -> Caja {
    let eje = |v0: f32, v1: f32, an: i32, a0: f32, a1: f32| {
        let l = (v1 - v0).min(a1 - a0 - 2.0 * separa);
        let x = match an {
            -1 => a0 + separa,
            1 => a1 - separa - l,
            _ => v0.clamp(a0 + separa, (a1 - separa - l).max(a0 + separa)),
        };
        (x, x + l)
    };
    let (x0, x1) = eje(c.x0, c.x1, ancla.0, a.x0, a.x1);
    let (y0, y1) = eje(c.y0, c.y1, ancla.1, a.y0, a.y1);
    Caja { x0, y0, x1, y1 }
}

fn cursor() -> (f32, f32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x as f32, p.y as f32)
}

fn boton_pulsado() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    // Con los botones del ratón intercambiados, el principal es el otro.
    unsafe {
        let b = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(b.0 as i32) < 0
    }
}

/// Un juego o un vídeo ocupa toda la pantalla: el reproductor no debe taparlo.
pub fn pantalla_completa() -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    unsafe {
        let h = GetForegroundWindow();
        let mut clase = [0u16; 64];
        let n = GetClassNameW(h, &mut clase) as usize;
        let clase = String::from_utf16_lossy(&clase[..n]);
        if h.0.is_null() || ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&clase.as_str()) {
            return false;
        }
        let mut r = RECT::default();
        let mut i = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        GetWindowRect(h, &mut r).is_ok()
            && GetMonitorInfoW(m, &mut i).as_bool()
            && GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0
            && r.left <= i.rcMonitor.left
            && r.top <= i.rcMonitor.top
            && r.right >= i.rcMonitor.right
            && r.bottom >= i.rcMonitor.bottom
    }
}

// ---------------------------------------------------------------- cuándo se ve

/// Decide si el reproductor está a la vista.
#[derive(Default)]
struct Presencia {
    /// Escondido con el botón de minimizar.
    minimizado: bool,
    /// Escondido con la X: vuelve al abrir de nuevo la ventana de Spotify.
    cerrado: bool,
    ventana: bool,
    /// Pedido a propósito desde la barra, aunque ahora le tocara esconderse.
    forzado: bool,
    /// Hay algo puesto en Spotify, y desde cuándo ya no.
    abierto: bool,
    sin_nada: Option<Instant>,
    /// La ventana de Spotify está delante, y desde cuándo ya no.
    delante: bool,
    detras: Option<Instant>,
}

struct Ahora {
    hay: bool,
    delante: bool,
    completa: bool,
    auto: bool,
    alternar: bool,
    /// La ventana de Spotify está abierta (ni cerrada a la bandeja ni minimizada).
    ventana: bool,
}

impl Presencia {
    /// Para dársela al programa que sigue.
    fn escrita(&self) -> String {
        [self.minimizado, self.cerrado, self.ventana, self.forzado, self.abierto, self.delante].map(|b| if b { '1' } else { '0' }).iter().collect()
    }

    fn leida(t: &str) -> Self {
        let b = |i: usize| t.as_bytes().get(i) == Some(&b'1');
        Presencia { minimizado: b(0), cerrado: b(1), ventana: b(2), forzado: b(3), abierto: b(4), delante: b(5), ..Default::default() }
    }

    fn cerrar(&mut self) {
        (self.minimizado, self.cerrado, self.forzado) = (true, true, false);
    }

    fn decidir(&mut self, a: Ahora, t: Instant) -> bool {
        // Entre canción y canción, o al pasar de una ventana a otra, hay huecos muy cortos.
        let sigue = |ahora: bool, antes: bool, desde: &mut Option<Instant>, ms: u64| {
            if ahora {
                *desde = None;
                return true;
            }
            antes && t - *desde.get_or_insert(t) < Duration::from_millis(ms)
        };
        let abierto = sigue(a.hay, self.abierto, &mut self.sin_nada, 1500);
        self.delante = sigue(a.delante, self.delante, &mut self.detras, 300);
        if abierto != self.abierto {
            // Al abrir o cerrar Spotify se empieza de cero.
            (self.minimizado, self.cerrado, self.forzado) = (false, false, false);
        }
        if self.cerrado && a.ventana && !self.ventana {
            (self.minimizado, self.cerrado) = (false, false);
        }
        self.ventana = a.ventana;
        self.abierto = abierto;
        let toca = abierto && !(a.auto && self.delante);
        if toca {
            self.forzado = false;
        }
        if a.alternar {
            self.cerrado = false;
            if self.forzado || (toca && !self.minimizado) {
                (self.minimizado, self.forzado) = (true, false);
            } else {
                (self.minimizado, self.forzado) = (false, !toca);
            }
        }
        !a.completa && (self.forzado || (toca && !self.minimizado))
    }
}

/// ¿Es de Spotify la ventana que se está usando? `None`: no se sabe (o es una de las nuestras).
fn spotify_delante(ultima: &mut (isize, Option<bool>)) -> Option<bool> {
    unsafe {
        let h = GetForegroundWindow();
        if h.0.is_null() {
            return None;
        }
        if ultima.0 != h.0 as isize {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let e = crate::exe_del_proceso(pid).to_lowercase();
            let nuestra = pid == std::process::id();
            *ultima = (h.0 as isize, if nuestra { None } else { Some(e.ends_with("\\spotify.exe")) });
        }
        ultima.1
    }
}

/// ¿Tiene Spotify su ventana abierta? Minimizada o cerrada a la bandeja no cuenta.
fn spotify_abierta(sabida: &mut (Option<isize>, Instant)) -> bool {
    use windows::core::BOOL;
    unsafe fn a_la_vista(h: HWND) -> bool {
        IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool()
    }
    unsafe extern "system" fn cada(h: HWND, lp: LPARAM) -> BOOL {
        if !a_la_vista(h) || GetWindowTextLengthW(h) == 0 {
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
    unsafe {
        if sabida.0.is_some_and(|h| a_la_vista(hwnd(h))) {
            return true;
        }
        if sabida.1.elapsed().as_millis() < 600 {
            return false;
        }
        let mut h = 0isize;
        let _ = EnumWindows(Some(cada), LPARAM(&mut h as *mut _ as isize));
        *sabida = ((h != 0).then_some(h), Instant::now());
        h != 0
    }
}

/// Cierra Spotify del todo. Si su botón de cerrar solo lo manda a la bandeja, se termina.
fn cerrar_spotify() {
    use windows::core::BOOL;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe extern "system" fn cada(h: HWND, lp: LPARAM) -> BOOL {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if GetWindowTextLengthW(h) > 0 && crate::exe_del_proceso(pid).to_lowercase().ends_with("\\spotify.exe") {
            (*(lp.0 as *mut Vec<(isize, u32)>)).push((h.0 as isize, pid));
        }
        BOOL(1)
    }
    let mut v: Vec<(isize, u32)> = vec![];
    unsafe {
        let _ = EnumWindows(Some(cada), LPARAM(&mut v as *mut _ as isize));
        for (h, _) in &v {
            if IsWindowVisible(hwnd(*h)).as_bool() {
                let _ = PostMessageW(Some(hwnd(*h)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        std::thread::sleep(Duration::from_millis(2500));
        for (_, pid) in v {
            if crate::exe_del_proceso(pid).to_lowercase().ends_with("\\spotify.exe") {
                if let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(p, 0);
                    let _ = CloseHandle(p);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- dibujo

fn fuerte(t: f32) -> FontId {
    FontId::new(t, FontFamily::Name(FUERTE.into()))
}

/// Letra del sistema, normal y seminegrita; las de chino, japonés y coreano solo si hacen falta.
fn poner_letras(ctx: &Context, asiaticas: bool) {
    let mut f = egui::FontDefinitions::default();
    let mut reserva = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut cargar = |nombre: &str, archivo: &str| {
        let Some(b) = eframe::fuente(std::path::Path::new(&format!(r"C:\Windows\Fonts\{archivo}"))) else { return false };
        f.font_data.insert(nombre.into(), Arc::new(b));
        true
    };
    let (mut normal, mut negrita) = (vec![], vec![]);
    if cargar("segoe", "segoeui.ttf") {
        normal.push("segoe".to_string());
    }
    if cargar("segoe-sb", "seguisb.ttf") || cargar("segoe-sb", "segoeuib.ttf") {
        negrita.push("segoe-sb".to_string());
    }
    negrita.extend(normal.clone());
    if asiaticas {
        for (n, a) in [("ja", "YuGothM.ttc"), ("ko", "malgun.ttf"), ("zh", "msyh.ttc")] {
            if cargar(n, a) {
                reserva.push(n.into());
            }
        }
    }
    normal.extend(reserva.clone());
    negrita.extend(reserva);
    f.families.insert(FontFamily::Proportional, normal);
    f.families.insert(FontFamily::Name(FUERTE.into()), negrita);
    ctx.set_fonts(f);
}

fn es_asiatica(t: &str) -> bool {
    t.chars().any(|c| matches!(c as u32, 0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF))
}

/// Texto en una línea, con «…» si no cabe.
fn recortado(p: &Painter, t: &str, f: FontId, c: Color32, ancho: f32) -> Arc<Galley> {
    let mut j = egui::text::LayoutJob::simple_singleline(t.to_string(), f, c);
    j.wrap = egui::text::TextWrapping::truncate_at_width(ancho.max(10.0));
    p.layout_job(j)
}

/// La línea con las primeras `hecho` letras ya cantadas; el límite es un degradado suave.
fn pintar_linea(p: &Painter, g: &Arc<Galley>, en: Pos2, hecho: f32, base: Color32, viva: Color32) {
    p.galley_with_override_text_color(en, g.clone(), base);
    if hecho <= 0.0 {
        return;
    }
    let mut antes = 0.0;
    for fila in &g.rows {
        let n = fila.glyphs.len() as f32;
        if hecho <= antes || n == 0.0 {
            antes += n;
            if n > 0.0 {
                break;
            }
            continue;
        }
        let r = fila.rect.translate(en.to_vec2());
        let dentro = hecho - antes;
        let franja = |x0: f32, x1: f32| p.with_clip_rect(Rect::from_min_max(pos2(x0, r.top()), pos2(x1, r.bottom())).intersect(p.clip_rect()));
        if dentro >= n {
            franja(r.left() - 4.0, r.right() + 4.0).galley_with_override_text_color(en, g.clone(), viva);
        } else {
            let i = dentro.floor() as usize;
            let l = &fila.glyphs[i];
            let x = en.x + l.pos.x + l.advance_width * dentro.fract();
            franja(r.left() - 4.0, x).galley_with_override_text_color(en, g.clone(), viva);
            const PASOS: i32 = 6;
            for k in 0..PASOS {
                let x0 = x + k as f32 * 3.0;
                franja(x0, x0 + 3.0).galley_with_override_text_color(en, g.clone(), viva.gamma_multiply(1.0 - (k + 1) as f32 / (PASOS + 1) as f32));
            }
        }
        antes += n;
    }
}

/// Tres puntos que se van llenando: la música sigue, pero aún no toca cantar.
fn pintar_pausa(p: &Painter, c: Pos2, tam: f32, avance: f32, t: f64, alfa: f32) {
    for k in 0..3 {
        let lleno = (avance * 3.0 - k as f32).clamp(0.0, 1.0);
        let late = 1.0 + 0.12 * ((t * 3.2 - k as f64 * 0.6).sin() as f32);
        let q = c + vec2((k as f32) * tam * 0.95 + tam * 0.3, 0.0);
        p.circle_filled(q, tam * 0.2 * late, blanco(70).gamma_multiply(alfa));
        p.circle_filled(q, tam * 0.2 * late, Color32::WHITE.gamma_multiply(lleno * alfa));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Dibujo {
    Play,
    Pausa,
    Siguiente,
    Anterior,
    Micro,
    Candado(bool),
    Mas,
    Minimizar,
    Cerrar,
}

fn dibujar(p: &Painter, d: Dibujo, c: Pos2, r: f32, col: Color32) {
    let tri = |a: Pos2, b: Pos2, q: Pos2| Shape::convex_polygon(vec![a, b, q], col, Stroke::new(r * 0.16, col));
    let tz = Stroke::new((r * 0.17).max(1.4), col);
    match d {
        Dibujo::Play => {
            p.add(tri(c + vec2(-r * 0.42, -r * 0.62), c + vec2(r * 0.66, 0.0), c + vec2(-r * 0.42, r * 0.62)));
        }
        Dibujo::Pausa => {
            for s in [-1.0, 1.0] {
                p.rect_filled(Rect::from_center_size(c + vec2(s * r * 0.34, 0.0), vec2(r * 0.34, r * 1.24)), CornerRadius::same(1), col);
            }
        }
        Dibujo::Siguiente | Dibujo::Anterior => {
            let s = if d == Dibujo::Siguiente { 1.0 } else { -1.0 };
            p.add(tri(c + vec2(-s * r * 0.58, -r * 0.56), c + vec2(s * r * 0.36, 0.0), c + vec2(-s * r * 0.58, r * 0.56)));
            p.rect_filled(Rect::from_center_size(c + vec2(s * r * 0.58, 0.0), vec2(r * 0.22, r * 1.26)), CornerRadius::same(1), col);
        }
        Dibujo::Micro => {
            p.rect_stroke(Rect::from_center_size(c + vec2(0.0, -r * 0.28), vec2(r * 0.66, r * 1.12)), CornerRadius::same((r * 0.33) as u8), tz, StrokeKind::Middle);
            let v: Vec<Pos2> = (0..=12)
                .map(|k| {
                    let a = std::f32::consts::PI * k as f32 / 12.0;
                    c + vec2(a.cos() * r * 0.66, a.sin() * r * 0.66 - r * 0.02)
                })
                .collect();
            p.add(Shape::line(v, tz));
            p.line_segment([c + vec2(0.0, r * 0.64), c + vec2(0.0, r * 0.96)], tz);
        }
        Dibujo::Candado(cerrado) => {
            let cuerpo = Rect::from_center_size(c + vec2(0.0, r * 0.32), vec2(r * 1.24, r * 0.98));
            if cerrado {
                p.rect_filled(cuerpo, CornerRadius::same((r * 0.24) as u8), col);
            } else {
                p.rect_stroke(cuerpo, CornerRadius::same((r * 0.24) as u8), tz, StrokeKind::Middle);
            }
            // El arco; abierto, suelto por un lado.
            let (rx, alto) = (r * 0.38, if cerrado { -r * 0.42 } else { -r * 0.52 });
            let mut v = vec![c + vec2(-rx, -r * 0.16)];
            v.extend((0..=10).map(|k| {
                let a = std::f32::consts::PI * (1.0 + k as f32 / 10.0);
                c + vec2(a.cos() * rx, alto + a.sin() * rx)
            }));
            if cerrado {
                v.push(c + vec2(rx, -r * 0.16));
            }
            p.add(Shape::line(v, tz));
        }
        Dibujo::Minimizar => {
            p.line_segment([c + vec2(-r * 0.55, r * 0.05), c + vec2(r * 0.55, r * 0.05)], tz);
        }
        Dibujo::Mas => {
            for k in -1..=1 {
                p.circle_filled(c + vec2(k as f32 * r * 0.6, 0.0), r * 0.15, col);
            }
        }
        Dibujo::Cerrar => {
            let q = r * 0.5;
            p.line_segment([c + vec2(-q, -q), c + vec2(q, q)], tz);
            p.line_segment([c + vec2(q, -q), c + vec2(-q, q)], tz);
        }
    }
}

fn hora(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---------------------------------------------------------------- la ventana

struct Gesto {
    raton: (f32, f32),
    caja: Caja,
    /// (0, 0): mover; si no, los lados de los que se tira.
    lados: (i32, i32),
}

struct Karaoke {
    nueva: Nueva,
    pref: Preferencias,
    rep: Reproductor,
    demo: bool,
    h: Option<isize>,
    caja: Option<Caja>,
    puesta: Option<Caja>,
    area: Option<Caja>,
    gesto: Option<Gesto>,
    menu: Option<menu::Abierto>,
    portada: Option<(usize, TextureHandle, TextureHandle)>,
    previa: Option<(TextureHandle, Instant)>,
    asiaticas: bool,
    /// Desplazamiento de la letra, y cuándo se movió a mano con la rueda.
    sube: f32,
    rueda: Option<Instant>,
    letra_de: usize,
    saltando: Option<f64>,
    revisado: Instant,
    oculta: bool,
    presencia: Presencia,
    /// La barra ha pedido enseñarlo o esconderlo.
    pedido: Arc<std::sync::atomic::AtomicBool>,
    frente: (isize, Option<bool>),
    spotify: (Option<isize>, Instant),
    mirado: Instant,
    visible: bool,
    /// 0: escondido; 1: a la vista.
    alfa: f32,
    /// Con la barra puesta hay dónde volver a sacarlo.
    /// La barra del Personalizador está puesta: tiene un botón para sacarlo.
    con_barra: bool,
    entorno: Entorno,
    /// Desde cuándo no se ve.
    escondido: Instant,
    pintado: Instant,
    menu_pedido: Arc<std::sync::atomic::AtomicBool>,
    _icono: Option<Icono>,
    salir: bool,
}

/// Se ha cerrado la ventana para seguir esperando sin ella, y cómo estaba.
static A_DORMIR: Mutex<Option<String>> = Mutex::new(None);
/// Escondido este rato, ya no merece la pena tener la ventana.
const SUENO: Duration = Duration::from_secs(45);

/// Espera sin ventana hasta que toque enseñarse.
pub fn dormir(estado: &str) {
    let pref = cargar();
    let mut p = Presencia::leida(estado);
    let mut oido = musica::Oido::nuevo();
    let (mut hay, mut oido_en) = (false, None::<Instant>);
    let mut frente = (0, None);
    let mut spotify = (None, Instant::now() - Duration::from_secs(1));
    dormido::dormir(pref.actualizar, move |alternar| {
        if oido_en.is_none_or(|t| t.elapsed().as_millis() > if hay { 900 } else { 1500 }) {
            (hay, oido_en) = (oido.hay(), Some(Instant::now()));
        }
        let delante = spotify_delante(&mut frente).unwrap_or(p.delante);
        let ventana = !p.cerrado || spotify_abierta(&mut spotify);
        let ver = p.decidir(Ahora { hay, delante, completa: pantalla_completa(), auto: pref.auto, alternar, ventana }, Instant::now());
        let sigue = if ver {
            Sigue::Despierta(format!("--despertar {}", p.escrita()))
        } else {
            // Con música puesta solo hay que ver cuándo se deja de mirar Spotify, y conviene no tardar.
            Sigue::Durmiendo(Some(Duration::from_millis(if hay { 350 } else { 1500 })))
        };
        (sigue, format!("--menu {}", p.escrita()))
    });
}

pub fn despertar(estado: &str, menu: bool) -> eframe::Result {
    abrir_como(false, Presencia::leida(estado), menu)
}

/// `ver`: se enseña aunque Spotify esté cerrado o delante.
pub fn abrir_ventana(demo: bool, ver: bool) -> eframe::Result {
    abrir_como(demo, Presencia { forzado: ver, ..Default::default() }, false)
}

fn abrir_como(demo: bool, presencia: Presencia, menu: bool) -> eframe::Result {
    if !dormido::turno(!demo) {
        if presencia.forzado && !demo {
            sacar();
        }
        return Ok(());
    }
    let mut pref = cargar();
    // Copiado a mano a otro sitio, se apunta el nuevo; si no, manda el instalado.
    if !demo && !std::path::Path::new(&pref.exe).exists() {
        pref.exe = std::env::current_exe().unwrap_or_default().display().to_string();
        guardar(&pref);
    }
    if demo {
        pref = Preferencias { letra: true, activo: pref.activo, ..Default::default() };
    }
    let opciones = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITULO)
            .with_inner_size([404.0, 484.0])
            .with_position([-4000.0, -4000.0]) // se coloca antes de enseñarla
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false)
            .with_resizable(false),
        ..Default::default()
    };
    let r = eframe::run_native(
        TITULO,
        opciones,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            seguir_fondo(&cc.egui_ctx);
            poner_estilo(&cc.egui_ctx);
            poner_letras(&cc.egui_ctx, false);
            // Es un reproductor: el texto no se selecciona.
            cc.egui_ctx.style_mut(|s| s.interaction.selectable_labels = false);
            let pedido = Arc::new(std::sync::atomic::AtomicBool::new(false));
            if let Some(e) = senal() {
                let (e, p, c) = (e.0 as isize, pedido.clone(), cc.egui_ctx.clone());
                std::thread::spawn(move || {
                    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
                    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                    while unsafe { WaitForSingleObject(HANDLE(e as *mut _), INFINITE) } == WAIT_OBJECT_0 {
                        p.store(true, std::sync::atomic::Ordering::Relaxed);
                        c.request_repaint();
                    }
                });
            }
            let menu_pedido = Arc::new(std::sync::atomic::AtomicBool::new(menu));
            let icono = (!demo).then(|| {
                let (p, m, c) = (pedido.clone(), menu_pedido.clone(), cc.egui_ctx.clone());
                Icono::poner(move |derecho| {
                    if derecho { &m } else { &p }.store(true, std::sync::atomic::Ordering::Relaxed);
                    c.request_repaint();
                })
            });
            if let Some(i) = &icono {
                i.novedades();
            }
            let (c, c2) = (cc.egui_ctx.clone(), cc.egui_ctx.clone());
            Ok(Box::new(Karaoke {
                entorno: Entorno::vigilar(move || c2.request_repaint()),
                escondido: Instant::now(),
                pintado: Instant::now(),
                nueva: Nueva::vigilar(pref.actualizar, demo, move || c.request_repaint()),
                menu_pedido,
                _icono: icono,
                presencia,
                pedido,
                frente: (0, None),
                spotify: (None, Instant::now() - Duration::from_secs(1)),
                mirado: Instant::now() - Duration::from_secs(1),
                visible: false,
                alfa: 0.0,
                con_barra: false,
                rep: Reproductor::nuevo(cc.egui_ctx.clone(), pref.letra, demo),
                pref,
                demo,
                h: None,
                caja: None,
                puesta: None,
                area: None,
                gesto: None,
                menu: None,
                portada: None,
                previa: None,
                asiaticas: false,
                sube: 0.0,
                rueda: None,
                letra_de: 0,
                saltando: None,
                revisado: Instant::now(),
                oculta: false,
                salir: false,
            }))
        }),
    );
    if let Some(p) = A_DORMIR.lock().unwrap().take() {
        dormido::relevo(&format!("--dormido {p}"));
    }
    r
}

/// Mira aparte qué ventana se está usando, si se mueve la Barra o si algo ocupa toda la pantalla, y solo
/// entonces despierta al reproductor: redibujarlo por si acaso era buena parte de lo que gastaba.
struct Entorno(Arc<Mutex<(f32, f32, Instant)>>);

impl Entorno {
    fn vigilar(avisar: impl Fn() + Send + 'static) -> Self {
        // El centro del panel, y cuándo cambió algo por última vez.
        let comun = Arc::new(Mutex::new((0.0, 0.0, Instant::now())));
        let c = Arc::downgrade(&comun);
        std::thread::spawn(move || {
            let (mut antes, mut n) = ((0, false, None, false), 0u32);
            loop {
                let Some(c) = c.upgrade() else { return };
                let (x, y, _) = *c.lock().unwrap();
                let mut a = antes;
                (a.0, a.1) = (unsafe { GetForegroundWindow().0 as isize }, pantalla_completa());
                if n % 4 == 0 {
                    (a.2, a.3) = (Some(area_en(x, y)), unsafe { FindWindowW(PCWSTR::null(), w!("Personalizador Dock")).is_ok() });
                }
                n = n.wrapping_add(1);
                if a != antes {
                    antes = a;
                    c.lock().unwrap().2 = Instant::now();
                    avisar();
                }
                drop(c);
                std::thread::sleep(Duration::from_millis(120));
            }
        });
        Entorno(comun)
    }

    /// Algo acaba de cambiar: conviene estar atento.
    fn movido(&self) -> bool {
        self.0.lock().unwrap().2.elapsed().as_millis() < 1500
    }
}

impl Karaoke {
    fn guardar(&mut self) {
        if let Some(c) = self.caja {
            (self.pref.x, self.pref.y) = (c.x0 as i32, c.y0 as i32);
            (self.pref.ancho, self.pref.alto) = ((c.x1 - c.x0) as i32, (c.y1 - c.y0) as i32);
        }
        if !self.demo {
            // Esto puede haber cambiado desde fuera.
            let p = cargar();
            (self.pref.activo, self.pref.exe) = (p.activo, p.exe);
            guardar(&self.pref);
        }
    }

    /// Sitio, tamaño, orden en pantalla y arrastres. Todo en píxeles y directo a Windows.
    fn colocar(&mut self, ctx: &Context, ppp: f32) {
        if self.h.is_none() {
            self.h = ventana().map(|h| h.0 as isize);
        }
        let Some(h) = self.h.map(hwnd) else { return };
        estilo_de_sistema(h);
        if self.caja.is_none() {
            let a = if self.pref.ancho > 0 { area_en((self.pref.x + self.pref.ancho / 2) as f32, (self.pref.y + self.pref.alto / 2) as f32) } else { area() };
            let (w, al) = if self.pref.ancho > 0 { (self.pref.ancho as f32, self.pref.alto as f32) } else { (360.0 * ppp, 440.0 * ppp) };
            let c = Caja { x0: self.pref.x as f32, y0: self.pref.y as f32, x1: self.pref.x as f32 + w, y1: self.pref.y as f32 + al };
            self.caja = Some(recolocar(c, self.pref.ancla, a, SEPARA * ppp));
            self.area = Some(a);
        }
        if let Some(g) = &self.gesto {
            let m = cursor();
            let d = (m.0 - g.raton.0, m.1 - g.raton.1);
            if boton_pulsado() {
                let a = area_en(m.0, m.1);
                if g.lados == (0, 0) {
                    let c = Caja { x0: g.caja.x0 + d.0, y0: g.caja.y0 + d.1, x1: g.caja.x1 + d.0, y1: g.caja.y1 + d.1 };
                    let (c, ancla) = mover(c, a, SEPARA * ppp, IMAN * ppp);
                    self.caja = Some(c);
                    self.pref.ancla = ancla;
                } else {
                    self.caja = Some(estirar(g.caja, g.lados, d, a, SEPARA * ppp, IMAN * ppp * 0.6, ppp));
                }
                self.area = Some(a);
                ctx.request_repaint();
            } else {
                self.gesto = None;
                self.guardar();
            }
        } else if self.revisado.elapsed().as_millis() > 100 {
            self.revisado = Instant::now();
            if let Some(c) = self.caja {
                let (x, y) = ((c.x0 + c.x1) / 2.0, (c.y0 + c.y1) / 2.0);
                {
                    let mut e = self.entorno.0.lock().unwrap();
                    (e.0, e.1) = (x, y);
                }
                let a = area_en(x, y);
                if self.area != Some(a) {
                    self.area = Some(a);
                    self.caja = Some(recolocar(c, self.pref.ancla, a, SEPARA * ppp));
                }
            }
            self.con_barra = unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from("Personalizador Dock")).is_ok() };
        }
        if self.caja != self.puesta {
            if let Some(c) = self.caja {
                let m = AIRE * ppp;
                unsafe {
                    let _ = SetWindowPos(
                        h,
                        Some(if self.pref.encima { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                        (c.x0 - m).round() as i32,
                        (c.y0 - m).round() as i32,
                        (c.x1 - c.x0 + 2.0 * m).round() as i32,
                        (c.y1 - c.y0 + 2.0 * m).round() as i32,
                        SWP_NOACTIVATE,
                    );
                }
                self.puesta = self.caja;
                ctx.request_repaint();
            }
        }
    }

    /// Se enseña o se esconde según lo que pase con Spotify, con un fundido corto.
    fn aparecer(&mut self, ctx: &Context, hay: bool) {
        let Some(h) = self.h.map(hwnd) else { return };
        let alternar = self.pedido.swap(false, std::sync::atomic::Ordering::Relaxed);
        // Con un menú abierto o a medio arrastrar no desaparece.
        let ocupado = self.menu.is_some() || self.gesto.is_some();
        if alternar || (!ocupado && self.mirado.elapsed().as_millis() >= 120) {
            self.mirado = Instant::now();
            let delante = spotify_delante(&mut self.frente).unwrap_or(self.presencia.delante);
            // Solo hace falta saberlo cuando se ha cerrado con la X.
            let ventana = !self.presencia.cerrado || spotify_abierta(&mut self.spotify);
            let a = Ahora { hay: hay || self.demo, delante: delante && !self.demo, completa: pantalla_completa(), auto: self.pref.auto, alternar, ventana };
            self.visible = self.presencia.decidir(a, Instant::now());
        }
        let meta = if self.visible { 1.0 } else { 0.0 };
        if self.alfa != meta {
            let paso = ctx.input(|i| i.stable_dt).min(0.05) / 0.16;
            self.alfa = if meta > self.alfa { (self.alfa + paso).min(1.0) } else { (self.alfa - paso).max(0.0) };
            ctx.request_repaint();
        }
        let ocultar = self.alfa == 0.0;
        if ocultar != self.oculta {
            self.oculta = ocultar;
            use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
            unsafe {
                let r = ocultar.then(|| CreateRectRgn(0, 0, 0, 0));
                let _ = SetWindowRgn(h, r, true);
            }
            self.puesta = None; // al volver, otra vez encima
        }
    }

    fn elegir(&mut self, e: Elegido, ppp: f32) {
        match e {
            Elegido::Descartar(si) => {
                self.rep.ordenar(Orden::Descartar(si));
                return;
            }
            Elegido::Auto => self.pref.auto = !self.pref.auto,
            Elegido::Minimizar => {
                self.pedido.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            Elegido::CerrarSpotify => {
                if self.rep.estado().sonando {
                    self.rep.ordenar(Orden::Pausa);
                }
                std::thread::spawn(cerrar_spotify);
                return;
            }
            Elegido::Arranque => {
                let _ = sistema::arrancar_con_windows(!sistema::arranca_con_windows());
                return;
            }
            Elegido::Actualizar => {
                self.pref.actualizar = !self.pref.actualizar;
                self.nueva.permitir(self.pref.actualizar);
            }
            Elegido::Colores => tono::poner(!tono::activo()),
            Elegido::Karaoke => self.pref.karaoke = !self.pref.karaoke,
            Elegido::Encima => {
                self.pref.encima = !self.pref.encima;
                self.puesta = None;
            }
            Elegido::Fijo => self.pref.fijo = !self.pref.fijo,
            Elegido::Letra => {
                self.pref.letra = !self.pref.letra;
                self.rep.permitir_letra(self.pref.letra);
            }
            Elegido::Ajuste(d) => self.pref.ajuste = if d == 0.0 { 0.0 } else { (self.pref.ajuste + d).clamp(-5.0, 5.0) },
            Elegido::Tamano(w, al) => {
                if let (Some(c), Some(a)) = (self.caja, self.area) {
                    // Crece desde el borde al que está pegado.
                    let (w, al) = (w * ppp, al * ppp);
                    let x0 = if self.pref.ancla.0 == 1 { c.x1 - w } else { c.x0 };
                    let y0 = if self.pref.ancla.1 == 1 { c.y1 - al } else { c.y0 };
                    self.caja = Some(recolocar(Caja { x0, y0, x1: x0 + w, y1: y0 + al }, self.pref.ancla, a, SEPARA * ppp));
                }
            }
            Elegido::Spotify => abrir("spotify:"),
            Elegido::Cerrar if !self.demo => {
                // Se mira ahora mismo si Spotify está abierto: solo cuenta que se abra después.
                self.spotify.1 = Instant::now() - Duration::from_secs(1);
                self.presencia.cerrar();
                self.presencia.ventana = spotify_abierta(&mut self.spotify);
                self.visible = false;
                return;
            }
            Elegido::Cerrar | Elegido::Desactivar => {
                self.guardar();
                if !self.demo {
                    self.pref.activo = false;
                    guardar(&self.pref);
                }
                self.salir = true;
                return;
            }
        }
        self.guardar();
    }

    /// Nadie lo está tocando, así que se puede cerrar un momento para actualizarse.
    fn sin_usar(&self) -> bool {
        let m = cursor();
        let encima = !self.oculta && self.caja.is_some_and(|c| m.0 >= c.x0 && m.0 <= c.x1 && m.1 >= c.y0 && m.1 <= c.y1);
        !encima && self.gesto.is_none() && self.menu.is_none() && !pantalla_completa()
    }

    fn abrir_menu(&mut self, ctx: &Context) {
        let o = |t: &str, e: Elegido| menu::orden(t, e);
        let m = |t: &str, si: bool, e: Elegido| if si { Nodo::Marcada(t.into(), e) } else { menu::orden(t, e) };
        let p = &self.pref;
        let nodos = vec![
            m("Modo karaoke", p.karaoke, Elegido::Karaoke),
            m("Buscar la letra en lrclib.net", p.letra, Elegido::Letra),
            Nodo::Grupo(
                if p.ajuste == 0.0 { "Sincronía de la letra".into() } else { format!("Sincronía de la letra ({:+.2} s)", p.ajuste) },
                vec![
                    o("Adelantar 0,25 s", Elegido::Ajuste(0.25)),
                    o("Atrasar 0,25 s", Elegido::Ajuste(-0.25)),
                    Nodo::Raya,
                    o("Restablecer", Elegido::Ajuste(0.0)),
                ],
            ),
            match self.rep.estado().letra {
                Letra::Sincronizada(_) | Letra::Plana(_) => o("Esta letra no es de esta versión", Elegido::Descartar(true)),
                _ => o("Volver a buscar la letra", Elegido::Descartar(false)),
            },
            Nodo::Raya,
            Nodo::Grupo(
                "Tamaño".into(),
                vec![
                    o("Compacto", Elegido::Tamano(420.0, 84.0)),
                    o("Mediano", Elegido::Tamano(360.0, 440.0)),
                    o("Grande", Elegido::Tamano(520.0, 720.0)),
                ],
            ),
            m("Siempre encima", p.encima, Elegido::Encima),
            m("Bloquear posición y tamaño", p.fijo, Elegido::Fijo),
            m("Ocultar mientras uso Spotify", p.auto, Elegido::Auto),
            Nodo::Raya,
            o("Abrir Spotify", Elegido::Spotify),
        ];
        let mut nodos = nodos;
        if self.rep.estado().hay {
            nodos.push(o("Cerrar Spotify", Elegido::CerrarSpotify));
        }
        nodos.push(Nodo::Raya);
        nodos.push(m("Abrir al iniciar Windows", sistema::arranca_con_windows(), Elegido::Arranque));
        nodos.push(m("Colores del fondo de pantalla", tono::activo(), Elegido::Colores));
        nodos.push(m("Actualizar el programa solo", self.pref.actualizar, Elegido::Actualizar));
        nodos.push(Nodo::Raya);
        nodos.push(o(if self.visible { "Minimizar" } else { "Mostrar" }, Elegido::Minimizar));
        nodos.push(o("Cerrar hasta que abra Spotify", Elegido::Cerrar));
        nodos.push(o("Desactivar el reproductor", Elegido::Desactivar));
        self.menu = Some(menu::abrir(nodos, ctx.clone()));
    }

    fn actualizar_portada(&mut self, ctx: &Context, e: &Estado) {
        let Some(p) = &e.portada else {
            if let Some(vieja) = self.portada.take() {
                self.previa = Some((vieja.2, Instant::now()));
            }
            return;
        };
        let id = Arc::as_ptr(p) as usize;
        if self.portada.as_ref().is_some_and(|a| a.0 == id) {
            return;
        }
        let tex = |n: &str, i: &musica::Imagen| {
            ctx.load_texture(n, egui::ColorImage::from_rgba_unmultiplied([i.lado, i.lado], &i.rgba), egui::TextureOptions::LINEAR)
        };
        let nueva = (id, tex("portada", &p.nitida), tex("fondo", &p.fondo));
        if let Some(vieja) = self.portada.replace(nueva) {
            self.previa = Some((vieja.2, Instant::now()));
        }
    }

    fn fondo(&mut self, ctx: &Context, p: &Painter, r: Rect) {
        let rad = CornerRadius::same(RADIO);
        p.add(egui::Shadow { offset: [0, 3], blur: 14, spread: 0, color: Color32::from_black_alpha(120) }.as_shape(r, rad));
        p.rect_filled(r, rad, tono::oscuro(CRISTAL));
        // La portada desenfocada llena el panel sin deformarse.
        let (w, h) = (r.width(), r.height());
        let uv = if w > h { vec2(1.0, h / w) } else { vec2(w / h, 1.0) } * 0.86;
        let uv = Rect::from_center_size(pos2(0.5, 0.5), uv);
        let cubrir = |t: &TextureHandle, a: f32| {
            egui::Image::new(t).uv(uv).corner_radius(rad).tint(Color32::WHITE.gamma_multiply(a)).paint_at_con(p, r);
        };
        let mut nueva = 1.0;
        if let Some((t, en)) = &self.previa {
            nueva = (en.elapsed().as_secs_f32() / 0.7).min(1.0);
            // Sin portada nueva, la vieja se va apagando.
            cubrir(t, if self.portada.is_some() { 1.0 } else { 1.0 - nueva });
        }
        if let Some((_, _, t)) = &self.portada {
            cubrir(t, nueva * nueva * (3.0 - 2.0 * nueva));
        }
        if self.previa.is_some() {
            ctx.request_repaint();
            if nueva >= 1.0 {
                self.previa = None;
            }
        }
        // Se oscurece para que el texto blanco se lea sobre cualquier portada.
        p.rect_filled(r, rad, Color32::from_black_alpha(if self.portada.is_some() { 132 } else { 0 }));
        p.rect_stroke(r, rad, Stroke::new(1.0f32, velo(44)), StrokeKind::Inside);
    }

    fn boton(&self, ui: &mut egui::Ui, id: &str, d: Dibujo, c: Pos2, tam: f32, encendido: bool, ayuda: &str) -> bool {
        let r = Rect::from_center_size(c, vec2(tam, tam));
        let resp = ui.interact(r, Id::new(("boton", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        let p = ui.painter();
        if encendido {
            p.circle_filled(c, tam / 2.0, velo(40));
        }
        p.circle_filled(c, tam / 2.0, velo((34.0 * t) as u8));
        let col = if encendido { Color32::WHITE } else { blanco((150.0 + 105.0 * t) as u8) };
        dibujar(p, d, c, tam * 0.29, col);
        let pulsado = resp.clicked();
        if !ayuda.is_empty() && self.gesto.is_none() {
            resp.on_hover_text(egui::RichText::new(ayuda).size(12.0));
        }
        pulsado
    }

    fn mandos(&mut self, ui: &mut egui::Ui, c: Pos2, e: &Estado, grande: f32) {
        let paso = grande * 1.28;
        if self.boton(ui, "anterior", Dibujo::Anterior, c - vec2(paso, 0.0), grande * 0.86, false, "") {
            self.rep.ordenar(Orden::Anterior);
        }
        if self.boton(ui, "siguiente", Dibujo::Siguiente, c + vec2(paso, 0.0), grande * 0.86, false, "") {
            self.rep.ordenar(Orden::Siguiente);
        }
        let resp = ui.interact(Rect::from_center_size(c, vec2(grande, grande)), Id::new("pausa"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
        ui.painter().circle_filled(c, grande / 2.0 * (1.0 + 0.05 * t), Color32::from_rgb(246, 247, 250));
        dibujar(ui.painter(), if e.sonando { Dibujo::Pausa } else { Dibujo::Play }, c, grande * 0.27, Color32::from_rgb(18, 20, 26));
        if resp.clicked() {
            self.rep.ordenar(Orden::Pausa);
        }
    }

    /// Barra de progreso; se puede pulsar o arrastrar para saltar.
    fn progreso(&mut self, ui: &mut egui::Ui, r: Rect, e: &Estado) {
        let sin_dato = e.pista.duracion < 1.0;
        let dur = e.pista.duracion.max(0.1);
        let resp = ui.interact(r.expand2(vec2(0.0, 8.0)), Id::new("progreso"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        if sin_dato {
            self.saltando = None;
        } else if resp.is_pointer_button_down_on() || resp.dragged() {
            if let Some(q) = resp.interact_pointer_pos() {
                self.saltando = Some(((q.x - r.left()) / r.width()).clamp(0.0, 1.0) as f64 * dur);
            }
        } else if let Some(s) = self.saltando.take() {
            self.rep.ordenar(Orden::Ir(s));
        }
        let f = if sin_dato { 0.0 } else { (self.saltando.unwrap_or(e.segundo()) / dur) as f32 };
        let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || self.saltando.is_some(), 0.12);
        let g = 4.0 + 2.0 * t;
        let pista = Rect::from_center_size(r.center(), vec2(r.width(), g));
        let p = ui.painter();
        p.rect_filled(pista, CornerRadius::same(3), velo(56));
        // De medio en medio punto: no se nota, y evita redibujarla treinta veces por segundo.
        let x = ((pista.left() + pista.width() * f) * 2.0).round() / 2.0;
        p.rect_filled(Rect::from_min_max(pista.min, pos2(x, pista.bottom())), CornerRadius::same(3), tono::acento());
        p.circle_filled(pos2(x, pista.center().y), 6.0 * t, Color32::WHITE);
    }

    /// Segundo de la canción para la letra, con el ajuste de quien la usa.
    fn segundo_letra(&self, e: &Estado) -> f64 {
        self.saltando.unwrap_or(e.segundo()) + self.pref.ajuste
    }

    /// La letra entera, con la línea actual centrada y la anterior y la siguiente atenuadas.
    fn letra(&mut self, ui: &mut egui::Ui, r: Rect, e: &Estado, v: &Arc<Vec<Linea>>, sincronizada: bool) {
        let ctx = ui.ctx().clone();
        let id = Arc::as_ptr(v) as usize;
        let s = self.segundo_letra(e);
        let ahora = if sincronizada { musica::actual(v, s) } else { None };
        let tam = if sincronizada { (r.width() * 0.066).clamp(17.0, 38.0).min(r.height() * 0.24).max(15.0) } else { (r.width() * 0.046).clamp(14.0, 22.0) };
        let hueco = tam * if sincronizada { 0.62 } else { 0.25 };
        let p = ui.painter().with_clip_rect(r.expand2(vec2(6.0, 0.0)).intersect(ui.clip_rect()));
        let mut y = 0.0;
        let filas: Vec<(f32, Arc<Galley>)> = v
            .iter()
            .map(|l| {
                let g = p.layout(l.texto.clone(), fuerte(tam), Color32::WHITE, r.width());
                let aqui = y;
                y += g.size().y.max(tam) + hueco;
                (aqui, g)
            })
            .collect();
        // Dónde debe quedar: la línea actual algo por encima del centro.
        let meta = match ahora {
            Some(i) => filas[i].0 + filas[i].1.size().y / 2.0 - r.height() * 0.42,
            None if sincronizada => -r.height() * 0.42 + tam,
            None => 0.0,
        };
        let sobre = ui.rect_contains_pointer(r);
        let rueda = if sobre { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        if rueda != 0.0 {
            self.sube -= rueda;
            self.rueda = Some(Instant::now());
        }
        if self.letra_de != id {
            self.letra_de = id;
            self.rueda = None;
            self.sube = meta;
        }
        let a_mano = self.rueda.is_some_and(|t| !sincronizada || t.elapsed().as_secs_f32() < 3.0);
        if a_mano {
            self.sube = self.sube.clamp((-r.height() * 0.42).min(0.0) * sincronizada as u8 as f32, (y - r.height() * 0.6).max(0.0));
        } else if sincronizada {
            self.rueda = None;
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            self.sube += (meta - self.sube) * (1.0 - (-dt * 7.5).exp());
            if (meta - self.sube).abs() > 0.4 {
                // El último tramo casi no se mueve: le basta el ritmo de la letra.
                if (meta - self.sube).abs() > 4.0 {
                    ctx.request_repaint();
                }
            } else {
                self.sube = meta;
            }
        }
        // Se desvanece arriba y abajo.
        let orilla = (r.height() * 0.2).min(56.0);
        let alfa = |yc: f32| ((yc - r.top()).min(r.bottom() - yc) / orilla).clamp(0.0, 1.0);
        let raton = ctx.pointer_hover_pos().filter(|q| sobre && r.contains(*q) && self.gesto.is_none());
        let pulsado = raton.is_some() && ctx.input(|i| i.pointer.primary_clicked());
        let t = ctx.input(|i| i.time);
        for (i, (yf, g)) in filas.iter().enumerate() {
            let en = pos2(r.left(), r.top() + yf - self.sube);
            let alto = g.size().y.max(tam);
            if en.y + alto < r.top() || en.y > r.bottom() {
                continue;
            }
            let a = alfa(en.y + alto / 2.0);
            let sig = v.get(i + 1).map_or_else(|| e.final_tras(v[i].t), |l| l.t);
            if !sincronizada {
                p.galley_with_override_text_color(en, g.clone(), Color32::WHITE.gamma_multiply(0.86 * a));
                continue;
            }
            let viva = ctx.animate_bool_with_time(Id::new(("viva", id, i)), ahora == Some(i), 0.28);
            if v[i].texto.is_empty() {
                if viva > 0.0 && sig - v[i].t > 2.5 {
                    pintar_pausa(&p, pos2(en.x, en.y + alto / 2.0), tam, ((s - v[i].t) / (sig - v[i].t)).clamp(0.0, 1.0) as f32, t, a * viva);
                }
                continue;
            }
            let zona = Rect::from_min_size(en - vec2(6.0, hueco / 2.0), vec2(r.width() + 12.0, alto + hueco));
            let encima = raton.is_some_and(|q| zona.contains(q));
            if encima {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
                if pulsado {
                    self.rep.ordenar(Orden::Ir((v[i].t - self.pref.ajuste + 0.02).max(0.0)));
                    self.rueda = None;
                }
            }
            let pasada = ahora.is_some_and(|n| i < n);
            let tenue = if encima { 0.72 } else if pasada { 0.34 } else { 0.4 };
            let base = Color32::WHITE.gamma_multiply((tenue + 0.06 * viva) * a);
            let hecho = if viva > 0.0 && !pasada { musica::cantado(&v[i], sig, s) } else if pasada && viva > 0.0 { g.rows.iter().map(|f| f.glyphs.len()).sum::<usize>() as f32 } else { 0.0 };
            // Al acabar, lo cantado se va apagando.
            pintar_linea(&p, g, en, hecho, base, Color32::WHITE.gamma_multiply(a * if pasada { viva } else { 1.0 }));
        }
        // Introducción: aún no ha empezado la primera línea.
        if sincronizada && ahora.is_none() {
            if let Some(l) = v.first().filter(|l| l.t > 2.5) {
                let yc = r.top() - self.sube - tam * 0.9;
                pintar_pausa(&p, pos2(r.left(), yc), tam, (s / l.t).clamp(0.0, 1.0) as f32, t, alfa(yc));
            }
        }
    }

    /// Formato compacto: la línea actual, en una sola fila que se desliza si no cabe.
    fn letra_corta(&self, ui: &egui::Ui, r: Rect, e: &Estado, v: &[Linea], tam: f32) {
        let s = self.segundo_letra(e);
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let i = musica::actual(v, s);
        let (ini, sig) = match i {
            Some(i) => (v[i].t, v.get(i + 1).map_or_else(|| e.final_tras(v[i].t), |l| l.t)),
            None => (0.0, v.first().map_or(0.0, |l| l.t)),
        };
        let texto = i.map_or("", |i| v[i].texto.as_str());
        if texto.is_empty() {
            pintar_pausa(&p, pos2(r.left(), r.center().y), tam, ((s - ini) / (sig - ini).max(0.1)).clamp(0.0, 1.0) as f32, ui.input(|i| i.time), 1.0);
            return;
        }
        let l = &v[i.unwrap_or(0)];
        let g = p.layout_no_wrap(l.texto.clone(), fuerte(tam), Color32::WHITE);
        let hecho = musica::cantado(l, sig, s);
        let total = l.texto.chars().count().max(1) as f32;
        let sobra = (g.size().x - r.width() + 6.0).max(0.0);
        let x = r.left() - sobra * ((hecho / total - 0.3) / 0.5).clamp(0.0, 1.0);
        // Entra con suavidad.
        let a = ((s - l.t) / 0.22).clamp(0.0, 1.0) as f32;
let en = pos2(x, r.center().y - g.size().y / 2.0 + (1.0 - a) * 5.0);
        let tramo = |x0: f32, x1: f32, a: f32| {
            let q = p.with_clip_rect(Rect::from_min_max(pos2(x0, r.top()), pos2(x1, r.bottom())).intersect(p.clip_rect()));
            pintar_linea(&q, &g, en, hecho, Color32::WHITE.gamma_multiply(0.42 * a), Color32::WHITE.gamma_multiply(a));
        };
        // Si sobresale, se desvanece por ese lado en vez de cortarse.
        const N: i32 = 8;
        const PASO: f32 = 3.0;
        let (izq, der) = (x < r.left() - 1.0, x + g.size().x > r.right() + 1.0);
        let borde = N as f32 * PASO;
        tramo(r.left() + if izq { borde } else { 0.0 }, r.right() - if der { borde } else { 0.0 }, a);
        for k in 0..N {
            let (d, al) = (k as f32 * PASO, a * (k as f32 + 0.5) / N as f32);
            if izq {
                tramo(r.left() + d, r.left() + d + PASO, al);
            }
            if der {
                tramo(r.right() - d - PASO, r.right() - d, al);
            }
        }
    }

    /// Lo que se dice cuando no hay letra que enseñar.
    fn aviso(&mut self, ui: &mut egui::Ui, r: Rect, l: &Letra) {
        let (t, sub) = match l {
            Letra::SinPermiso => ("Letra sincronizada", "Se busca en lrclib.net, un servicio abierto. Se le envían el título, el artista y el álbum de cada canción, nada más."),
            Letra::Buscando => ("Buscando la letra…", ""),
            Letra::Instrumental => ("Instrumental", "Esta canción no tiene letra."),
            Letra::NoHay => ("Sin letra", "Nadie la ha añadido todavía a lrclib.net."),
            Letra::OtraVersion => ("Sin letra para esta versión", "La que hay es de otra versión y no cuadraría."),
            Letra::NoCancion => ("Ahora habla Spotify", "La letra vuelve con la próxima canción."),
            Letra::SinRed => ("Sin conexión", "Se volverá a intentar en unos segundos."),
            _ => return,
        };
        let pide = matches!(l, Letra::SinPermiso);
        let ancho = (r.width() - 16.0).min(340.0);
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let g1 = p.layout(t.into(), fuerte(19.0), TEXTO, ancho);
        let mut j = egui::text::LayoutJob::simple(sub.into(), FontId::proportional(13.0), blanco(190), ancho);
        j.halign = egui::Align::Center;
        let g2 = p.layout_job(j);
        let con_sub = !sub.is_empty() && r.height() > 110.0 + g2.size().y * pide as u8 as f32;
        let alto = g1.size().y + if con_sub { 8.0 + g2.size().y } else { 0.0 } + if pide { 52.0 } else { 0.0 };
        let mut y = r.center().y - alto / 2.0;
        p.galley(pos2(r.center().x - g1.size().x / 2.0, y), g1.clone(), TEXTO);
        y += g1.size().y;
        if con_sub {
            p.galley(pos2(r.center().x, y + 8.0), g2.clone(), TEXTO);
            y += 8.0 + g2.size().y;
        }
        if pide && self.pildora(ui, pos2(r.center().x, y + 34.0), "Mostrar la letra") {
            self.pref.letra = true;
            self.rep.permitir_letra(true);
            self.guardar();
        }
    }

    fn pildora(&self, ui: &mut egui::Ui, c: Pos2, t: &str) -> bool {
        let g = ui.painter().layout_no_wrap(t.into(), fuerte(14.0), Color32::from_rgb(18, 20, 26));
        let r = Rect::from_center_size(c, g.size() + vec2(34.0, 16.0));
        let resp = ui.interact(r, Id::new(("pildora", t)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let f = if resp.hovered() { Color32::WHITE } else { Color32::from_rgb(232, 235, 242) };
        ui.painter().rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), f);
        ui.painter().galley(r.center() - g.size() / 2.0, g, TEXTO);
        resp.clicked()
    }

    fn pintar_portada(&self, ui: &egui::Ui, r: Rect, radio: u8) {
        match &self.portada {
            Some((_, t, _)) => egui::Image::new(t).corner_radius(CornerRadius::same(radio)).paint_at_con(ui.painter(), r),
            None => {
                ui.painter().rect_filled(r, CornerRadius::same(radio), velo(26));
                dibujar(ui.painter(), Dibujo::Micro, r.center(), r.width() * 0.2, TENUE);
            }
        }
    }

    fn compacto(&mut self, ui: &mut egui::Ui, r: Rect, e: &Estado) {
        let lado = r.height() - 20.0;
        let pr = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(lado, lado));
        self.pintar_portada(ui, pr, 9);
        let con_mandos = r.width() >= 300.0;
        let g = (lado * 0.62).clamp(30.0, 40.0);
        let ancho_mandos = if con_mandos { g * 3.5 } else { 0.0 };
        if con_mandos {
            self.mandos(ui, pos2(r.right() - 14.0 - ancho_mandos / 2.0, r.center().y - 2.0), e, g);
        }
        let zona = Rect::from_min_max(pos2(pr.right() + 13.0, r.top() + 9.0), pos2(r.right() - 16.0 - ancho_mandos, r.bottom() - 13.0));
        let pista = format!("{} · {}", e.pista.titulo, e.pista.artista);
        let alto = zona.height();
        match &e.letra {
            Letra::Sincronizada(v) if self.pref.karaoke => {
                let g = recortado(ui.painter(), &pista, FontId::proportional(12.0), blanco(190), zona.width());
                ui.painter().galley(zona.min, g, TEXTO);
                let z = Rect::from_min_max(pos2(zona.left(), zona.top() + 16.0), zona.max);
                self.letra_corta(ui, z, e, v, (alto * 0.36).clamp(17.0, 26.0));
            }
            _ => {
                let a = recortado(ui.painter(), &e.pista.titulo, fuerte(15.5), TEXTO, zona.width());
                let nota = match &e.letra {
                    _ if !self.pref.karaoke => "",
                    Letra::Buscando => " · buscando la letra…",
                    Letra::NoHay => " · sin letra",
                    Letra::OtraVersion => " · sin letra de esta versión",
                    Letra::Instrumental => " · instrumental",
                    Letra::SinRed => " · letra sin conexión",
                    _ => "",
                };
                let b = recortado(ui.painter(), &format!("{}{nota}", e.pista.artista), FontId::proportional(13.0), blanco(190), zona.width());
                let y = zona.center().y - (a.size().y + b.size().y) / 2.0;
                ui.painter().galley(pos2(zona.left(), y), a.clone(), TEXTO);
                ui.painter().galley(pos2(zona.left(), y + a.size().y), b, TEXTO);
            }
        }
        if ui.rect_contains_pointer(r) && self.gesto.is_none() {
            let q = pos2(r.right() - 14.0, r.top() + 12.0);
            if self.boton(ui, "cerrar", Dibujo::Cerrar, q, 18.0, false, "Cerrar (vuelve al abrir Spotify)") {
                self.elegir(Elegido::Cerrar, 1.0);
            }
            if self.boton(ui, "minimizar", Dibujo::Minimizar, q - vec2(20.0, 0.0), 18.0, false, "Minimizar") {
                self.elegir(Elegido::Minimizar, 1.0);
            }
        }
        self.progreso(ui, Rect::from_min_max(pos2(pr.right() + 13.0, r.bottom() - 10.0), pos2(r.right() - 16.0, r.bottom() - 6.0)), e);
    }

    fn normal(&mut self, ui: &mut egui::Ui, r: Rect, e: &Estado, ctx: &Context) {
        let m = 16.0;
        let letra = self.pref.karaoke;
        // ---- cabecera
        let mut x = r.left() + m;
        let cab = r.top() + 14.0;
        if letra {
            self.pintar_portada(ui, Rect::from_min_size(pos2(x, cab), vec2(46.0, 46.0)), 8);
            x += 58.0;
        }
        let by = cab + 17.0;
        // En estrecho se quedan los imprescindibles; el resto está en el menú.
        let mut botones = vec![("cerrar", Dibujo::Cerrar, false, "Cerrar (vuelve al abrir Spotify)", Some(Elegido::Cerrar))];
        let t = if self.con_barra { "Minimizar (vuelve con el botón de música de la barra)" } else { "Minimizar (vuelve desde su icono, junto al reloj)" };
        botones.push(("minimizar", Dibujo::Minimizar, false, t, Some(Elegido::Minimizar)));
        botones.push(("mas", Dibujo::Mas, false, "Más opciones", None));
        if r.width() >= 400.0 {
            let t = if self.pref.fijo { "Desbloquear para moverlo" } else { "Bloquear posición y tamaño" };
            botones.push(("fijo", Dibujo::Candado(self.pref.fijo), self.pref.fijo, t, Some(Elegido::Fijo)));
        }
        if r.width() >= 330.0 {
            botones.push(("karaoke", Dibujo::Micro, letra, if letra { "Ocultar la letra" } else { "Modo karaoke" }, Some(Elegido::Karaoke)));
        }
        let mut bx = r.right() - m - 10.0 + 31.0;
        for (id, d, si, ayuda, que) in botones {
            bx -= 31.0;
            if self.boton(ui, id, d, pos2(bx, by), 29.0, si, ayuda) {
                match que {
                    Some(q) => self.elegir(q, 1.0),
                    None => self.abrir_menu(ctx),
                }
            }
        }
        let ancho = bx - 22.0 - x;
        let a = recortado(ui.painter(), &e.pista.titulo, fuerte(15.5), TEXTO, ancho);
        let b = recortado(ui.painter(), &e.pista.artista, FontId::proportional(13.0), blanco(190), ancho);
        let y = cab + 23.0 - (a.size().y + b.size().y) / 2.0;
        ui.painter().galley(pos2(x, y), a.clone(), TEXTO);
        ui.painter().galley(pos2(x, y + a.size().y), b, TEXTO);

        // ---- pie: progreso y mandos
        let alto = r.height() >= 300.0;
        let pie = if alto { r.bottom() - 96.0 } else { r.bottom() - 54.0 };
        let (ini, fin) = (hora(self.saltando.unwrap_or(e.segundo())), if e.pista.duracion < 1.0 { "–:––".into() } else { hora(e.pista.duracion) });
        let f = FontId::proportional(11.5);
        if alto {
            let y = pie + 12.0;
            self.progreso(ui, Rect::from_min_max(pos2(r.left() + m, y - 2.0), pos2(r.right() - m, y + 2.0)), e);
            ui.painter().text(pos2(r.left() + m, y + 9.0), Align2::LEFT_TOP, ini, f.clone(), blanco(180));
            ui.painter().text(pos2(r.right() - m, y + 9.0), Align2::RIGHT_TOP, fin, f, blanco(180));
            self.mandos(ui, pos2(r.center().x, r.bottom() - 40.0), e, 44.0);
        } else {
            let c = pos2(r.left() + m + 54.0, r.bottom() - 29.0);
            self.mandos(ui, c, e, 34.0);
            let x0 = c.x + 72.0;
            self.progreso(ui, Rect::from_min_max(pos2(x0 + 34.0, c.y - 2.0), pos2(r.right() - m - 36.0, c.y + 2.0)), e);
            ui.painter().text(pos2(x0, c.y), Align2::LEFT_CENTER, ini, f.clone(), blanco(180));
            ui.painter().text(pos2(r.right() - m, c.y), Align2::RIGHT_CENTER, fin, f, blanco(180));
        }

        // ---- centro: la letra o la portada en grande
        let centro = Rect::from_min_max(pos2(r.left() + m + 4.0, cab + 54.0), pos2(r.right() - m - 4.0, pie));
        if centro.height() < 24.0 {
            return;
        }
        if !letra {
            let l = centro.width().min(centro.height() - 16.0);
            self.pintar_portada(ui, Rect::from_center_size(centro.center(), vec2(l, l)), 14);
            return;
        }
        match e.letra.clone() {
            Letra::Sincronizada(v) => self.letra(ui, centro, e, &v, true),
            Letra::Plana(v) => {
                let r2 = Rect::from_min_max(centro.min, centro.max - vec2(0.0, 22.0));
                self.letra(ui, r2, e, &v, false);
                ui.painter().text(centro.center_bottom() - vec2(0.0, 4.0), Align2::CENTER_BOTTOM, "Letra sin sincronizar · usa la rueda", FontId::proportional(11.5), blanco(150));
            }
            l => self.aviso(ui, centro, &l),
        }
    }

    fn sin_spotify(&mut self, ui: &mut egui::Ui, r: Rect) {
        let q = pos2(r.right() - 22.0, r.top() + 22.0);
        if self.boton(ui, "cerrar", Dibujo::Cerrar, q, 26.0, false, "Cerrar (vuelve al abrir Spotify)") {
            self.elegir(Elegido::Cerrar, 1.0);
        }
        if self.boton(ui, "minimizar", Dibujo::Minimizar, q - vec2(28.0, 0.0), 26.0, false, "Minimizar") {
            self.elegir(Elegido::Minimizar, 1.0);
        }
        if r.height() < 130.0 {
            ui.painter().text(r.left_center() + vec2(18.0, 0.0), Align2::LEFT_CENTER, "No hay nada sonando", fuerte(15.0), TEXTO);
            if self.pildora(ui, pos2(r.right() - 130.0, r.center().y), "Abrir") {
                abrir("spotify:");
            }
            return;
        }
        ui.painter().text(r.center() - vec2(0.0, 40.0), Align2::CENTER_CENTER, "No hay nada sonando", fuerte(19.0), TEXTO);
        ui.painter().text(r.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, "Pon una canción en Spotify y aparecerá aquí.", FontId::proportional(13.0), blanco(190));
        if self.pildora(ui, r.center() + vec2(0.0, 24.0), "Abrir Spotify") {
            abrir("spotify:");
        }
    }
}

/// Pintar una imagen con un pintor cualquiera (la de egui pide una `Ui`).
trait PintarEn {
    fn paint_at_con(&self, p: &Painter, r: Rect);
}

impl PintarEn for egui::Image<'_> {
    fn paint_at_con(&self, p: &Painter, r: Rect) {
        let o = self.image_options();
        if let egui::ImageSource::Texture(t) = self.source(p.ctx()) {
            p.add(egui::epaint::RectShape::filled(r, o.corner_radius, o.tint).with_texture(t.id, o.uv));
        }
    }
}

impl eframe::App for Karaoke {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &Context, _f: &mut eframe::Frame) {
        if self.salir {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // A 60 por segundo se ve fluido; al arrastrarlo, al doble para que no se quede atrás.
        let ritmo = Duration::from_millis(if self.gesto.is_some() { 8 } else { 16 });
        std::thread::sleep(ritmo.saturating_sub(self.pintado.elapsed()));
        self.pintado = Instant::now();
        let ppp = ctx.pixels_per_point();
        if let Some(fin) = self.menu.as_mut().and_then(|m| m.elegida()) {
            self.menu = None;
            if let Some(e) = fin {
                self.elegir(e, ppp);
                ctx.request_repaint();
            }
        }
        if self.menu_pedido.swap(false, std::sync::atomic::Ordering::Relaxed) && self.menu.is_none() {
            self.abrir_menu(ctx);
        }
        self.colocar(ctx, ppp);
        let e = self.rep.estado();
        self.aparecer(ctx, e.hay);
        if self.nueva.hay() && self.sin_usar() {
            self.nueva.poner();
        }
        self.actualizar_portada(ctx, &e);
        if !self.asiaticas {
            let hay = es_asiatica(&e.pista.titulo)
                || es_asiatica(&e.pista.artista)
                || matches!(&e.letra, Letra::Sincronizada(v) | Letra::Plana(v) if v.iter().any(|l| es_asiatica(&l.texto)));
            if hay {
                self.asiaticas = true;
                poner_letras(ctx, true);
            }
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            if self.oculta {
                return;
            }
            ui.set_opacity(self.alfa * self.alfa * (3.0 - 2.0 * self.alfa));
            let todo = ui.max_rect();
            let r = todo.shrink(AIRE);
            if r.width() < 40.0 || r.height() < 30.0 {
                return;
            }
            // Detrás de todo: arrastrar para mover, tirar de los bordes, clic derecho para el menú.
            let base = ui.interact(todo, Id::new("base"), Sense::click_and_drag());
            let lados = |q: Pos2| -> (i32, i32) {
                let b = 7.0;
                let eje = |v: f32, a: f32, z: f32| if v < a + b { -1 } else if v > z - b { 1 } else { 0 };
                let (mut x, mut y) = (eje(q.x, r.left(), r.right()), eje(q.y, r.top(), r.bottom()));
                // Las esquinas son más generosas.
                let c = 18.0;
                if x != 0 || y != 0 {
                    x = if q.x < r.left() + c { -1 } else if q.x > r.right() - c { 1 } else { x };
                    y = if q.y < r.top() + c { -1 } else if q.y > r.bottom() - c { 1 } else { y };
                }
                (x, y)
            };
            if base.secondary_clicked() {
                self.abrir_menu(ui.ctx());
            }
            let mirar = self.gesto.as_ref().map(|g| g.lados).or_else(|| base.hover_pos().map(lados));
            if let (Some(l), false) = (mirar, self.pref.fijo) {
                let c = match l {
                    (0, 0) if self.gesto.is_some() => CursorIcon::Grabbing,
                    (0, 0) => CursorIcon::Default,
                    (0, _) => CursorIcon::ResizeVertical,
                    (_, 0) => CursorIcon::ResizeHorizontal,
                    (a, b) if a == b => CursorIcon::ResizeNwSe,
                    _ => CursorIcon::ResizeNeSw,
                };
                if c != CursorIcon::Default {
                    ui.ctx().set_cursor_icon(c);
                }
            }
            if base.drag_started_by(egui::PointerButton::Primary) && !self.pref.fijo {
                if let (Some(q), Some(c)) = (ui.input(|i| i.pointer.press_origin()), self.caja) {
                    // Desde donde se pulsó, no desde donde se detectó el arrastre.
                    let raton = (c.x0 + (q.x - AIRE) * ppp, c.y0 + (q.y - AIRE) * ppp);
                    self.gesto = Some(Gesto { raton, caja: c, lados: lados(q) });
                    ui.ctx().request_repaint();
                }
            }
            let pintor = ui.painter().clone();
            self.fondo(ui.ctx(), &pintor, r);
            if !e.hay {
                self.sin_spotify(ui, r);
            } else if r.height() < 150.0 {
                self.compacto(ui, r, &e);
            } else {
                self.normal(ui, r, &e, ctx);
            }
        });

        // Con la letra corriendo, fluido; en pausa, casi sin gastar.
        let corre = e.hay && e.sonando && !self.oculta;
        let espera = match &e.letra {
            // Son 30 por segundo: egui resta a la espera lo que calcula que tarda en dibujar (1/60).
            Letra::Sincronizada(_) if corre && self.pref.karaoke => 50,
            // Spotify se acaba de abrir o cerrar, o se ha pasado a otra ventana.
            _ if self.entorno.movido() || e.hay != self.presencia.abierto => 120,
            Letra::Sincronizada(_) if corre => 250,
            _ if corre => 500,
            _ => 1000,
        };
        if !self.oculta || self.menu.is_some() || self.demo {
            self.escondido = Instant::now();
        } else if self.escondido.elapsed() > SUENO && !self.salir {
            *A_DORMIR.lock().unwrap() = Some(self.presencia.escrita());
            self.salir = true;
            ctx.request_repaint();
        }
        ctx.request_repaint_after(Duration::from_millis(espera));
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_presencia_pasa_de_un_programa_a_otro() {
        let p = Presencia { minimizado: true, abierto: true, delante: true, ..Default::default() };
        let q = Presencia::leida(&p.escrita());
        assert_eq!((q.minimizado, q.cerrado, q.ventana, q.forzado, q.abierto, q.delante), (true, false, false, false, true, true));
        assert!(!Presencia::leida("").abierto && !Presencia::leida("x").minimizado);
    }

    const A: Caja = Caja { x0: 84.0, y0: 0.0, x1: 1920.0, y1: 1080.0 };
    fn caja(x: f32, y: f32) -> Caja {
        Caja { x0: x, y0: y, x1: x + 400.0, y1: y + 300.0 }
    }

    #[test]
    fn se_pega_a_los_bordes() {
        let (c, a) = mover(caja(1520.0, 775.0), A, 8.0, 16.0);
        assert_eq!((c.x1, c.y1, a), (1912.0, 1072.0, (1, 1)));
        let (c, a) = mover(caja(80.0, 400.0), A, 8.0, 16.0);
        assert_eq!((c.x0, a.0), (92.0, -1));
        let (c, a) = mover(caja(500.0, 200.0), A, 8.0, 16.0);
        assert_eq!((c, a), (caja(500.0, 200.0), (0, 0)));
    }

    #[test]
    fn nunca_se_sale() {
        for (x, y) in [(-900.0, -900.0), (5000.0, 5000.0), (-900.0, 5000.0), (1700.0, 900.0)] {
            let (c, a) = mover(caja(x, y), A, 8.0, 16.0);
            assert!(c.x0 >= 92.0 && c.y0 >= 8.0 && c.x1 <= 1912.0 && c.y1 <= 1072.0, "{c:?}");
            assert!(a.0 != 0 && a.1 != 0); // queda anclado a esa esquina
        }
        let c = estirar(caja(1300.0, 600.0), (1, 1), (900.0, 900.0), A, 8.0, 10.0, 1.0);
        assert_eq!((c.x1, c.y1), (1912.0, 1072.0));
        let c = estirar(caja(300.0, 200.0), (-1, -1), (-900.0, -900.0), A, 8.0, 10.0, 1.0);
        assert_eq!((c.x0, c.y0), (92.0, 8.0));
    }

    #[test]
    fn estirar_respeta_el_minimo_y_el_lado_contrario() {
        let c = estirar(caja(500.0, 200.0), (-1, 0), (5000.0, 0.0), A, 8.0, 10.0, 1.0);
        assert_eq!((c.x0, c.x1), (900.0 - MIN.x, 900.0));
        let c = estirar(caja(500.0, 200.0), (1, 1), (100.0, -5000.0), A, 8.0, 10.0, 1.0);
        assert_eq!((c.x0, c.x1, c.y1), (500.0, 1000.0, 200.0 + MIN.y));
    }

    #[test]
    fn aparece_y_se_esconde_cuando_toca() {
        let t0 = Instant::now();
        let mut p = Presencia::default();
        let mut ve = |ms: u64, hay, delante, completa, auto, alternar| p.decidir(Ahora { hay, delante, completa, auto, alternar, ventana: true }, t0 + Duration::from_millis(ms));
        assert!(!ve(0, false, false, false, true, false)); // Spotify cerrado
        assert!(!ve(1000, true, true, false, true, false)); // se abre, delante
        assert!(!ve(1100, true, false, false, true, false)); // un instante no cuenta
        assert!(ve(1500, true, false, false, true, false)); // minimizado o detrás
        assert!(!ve(2000, true, false, true, true, false)); // juego a pantalla completa
        assert!(ve(3000, true, false, false, true, false));
        assert!(!ve(3100, true, false, false, true, true)); // minimizar
        assert!(!ve(4000, true, false, false, true, false));
        assert!(ve(4100, true, false, false, true, true)); // vuelve desde la barra
        assert!(!ve(5000, true, true, false, true, false)); // Spotify delante
        assert!(ve(5100, true, true, false, true, true)); // pedido a propósito
        assert!(ve(5200, true, true, false, true, false));
        assert!(ve(6000, true, false, false, true, false)); // detrás otra vez: normal
        assert!(ve(6400, true, false, false, true, false));
        assert!(!ve(7000, true, true, false, true, false)); // y vuelve a esconderse solo
        assert!(ve(8000, true, true, false, false, false)); // con «ocultar» desactivado
        ve(8500, true, false, false, true, false);
        assert!(ve(9000, false, false, false, true, false)); // hueco entre canciones
        assert!(ve(9500, true, false, false, true, false));
        assert!(!ve(9600, true, false, false, true, true)); // minimizado...
        ve(10_000, false, false, false, true, false);
        assert!(!ve(12_000, false, false, false, true, false)); // ...se cierra Spotify...
        assert!(ve(13_000, true, false, false, true, false)); // ...y al abrirlo, aparece
        ve(14_000, false, false, false, true, false);
        assert!(!ve(16_000, false, false, false, true, false));
        assert!(ve(16_100, false, false, false, true, true)); // se puede sacar sin Spotify
        assert!(!ve(17_000, true, true, false, true, false)); // y se aparta al abrirlo
    }

    #[test]
    fn cerrado_vuelve_al_abrir_spotify() {
        let t0 = Instant::now();
        let mut p = Presencia::default();
        let ve = |p: &mut Presencia, ms: u64, hay, delante, ventana, alternar| {
            p.decidir(Ahora { hay, delante, completa: false, auto: true, alternar, ventana }, t0 + Duration::from_millis(ms))
        };
        assert!(ve(&mut p, 0, true, false, true, false));
        p.cerrar();
        assert!(!ve(&mut p, 1000, true, false, true, false)); // sigue cerrado aunque Spotify suene
        assert!(!ve(&mut p, 2000, true, true, true, false)); // y aunque se pase por su ventana
        assert!(!ve(&mut p, 3000, true, false, true, false));
        assert!(!ve(&mut p, 4000, true, false, false, false)); // Spotify a la bandeja
        assert!(!ve(&mut p, 5000, true, true, true, false)); // se abre: está delante
        assert!(ve(&mut p, 6000, true, false, true, false) || ve(&mut p, 6400, true, false, true, false)); // vuelve
        p.cerrar();
        assert!(!ve(&mut p, 7000, true, false, true, false));
        assert!(ve(&mut p, 8000, true, false, true, true)); // desde la barra
        p.cerrar();
        assert!(!ve(&mut p, 9000, false, false, false, false));
        assert!(!ve(&mut p, 11_000, false, false, false, false)); // Spotify cerrado del todo
        assert!(ve(&mut p, 12_000, true, false, false, false)); // abierto otra vez y sonando
    }

    #[test]
    fn sigue_a_la_barra() {
        // Pegado abajo a la derecha; la barra pasa de la izquierda a abajo.
        let b = Caja { x0: 0.0, y0: 0.0, x1: 1920.0, y1: 996.0 };
        let c = recolocar(caja(1512.0, 772.0), (1, 1), b, 8.0);
        assert_eq!((c.x1, c.y1), (1912.0, 988.0));
        // Suelto y dentro: no se mueve.
        assert_eq!(recolocar(caja(500.0, 200.0), (0, 0), b, 8.0), caja(500.0, 200.0));
    }
}
