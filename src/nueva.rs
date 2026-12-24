//! El programa se actualiza solo: mira si hay una versión nueva en su página de GitHub, la baja,
//! comprueba que es la que GitHub dice (SHA-256) y la deja lista. El panel la instala cuando nadie
//! lo está usando. Solo lo hace la copia instalada, y se apaga desde el menú.

use crate::{datos, sistema, NOMBRE};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Uri;
use windows::Storage::Streams::{DataReader, IBuffer};
use windows::Web::Http::HttpClient;

const ULTIMA: &str = "https://api.github.com/repos/jArt352/vorzletras/releases/latest";
const DESCARGAS: &str = "https://github.com/jArt352/vorzletras/releases/download/";
const ARCHIVO: &str = "VorzLetras.exe";
/// Recién abierto hay cosas más urgentes que hacer.
const AL_ABRIR: Duration = Duration::from_secs(30);
const CADA: Duration = Duration::from_secs(6 * 3600);
/// Sin conexión (al encender el PC tarda en haberla) se reintenta al minuto, y luego cada vez más tarde.
const SI_FALLA: Duration = Duration::from_secs(60);
/// Si una versión no llega a quedar puesta, no se insiste para siempre.
const INTENTOS: u32 = 3;
const MAXIMO: u64 = 100 << 20;

type Version = [u32; 3];

fn reintento(fallos: u32) -> Duration {
    (SI_FALLA * 2u32.pow(fallos.min(12))).min(CADA)
}

/// `v0.2.1`
fn version(t: &str) -> Option<Version> {
    let mut p = t.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let v = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(v)
}

#[derive(PartialEq, Debug)]
struct Publicada {
    version: String,
    url: String,
    sha: String,
}

/// La publicada, si es más nueva que `mia` y trae todo lo necesario para comprobarla.
fn mas_nueva(v: &Value, mia: &str) -> Option<Publicada> {
    if v["draft"] == true || v["prerelease"] == true {
        return None;
    }
    let etiqueta = v["tag_name"].as_str()?;
    if version(etiqueta)? <= version(mia)? {
        return None;
    }
    let a = v["assets"].as_array()?.iter().find(|a| a["name"] == ARCHIVO)?;
    let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(DESCARGAS))?;
    let sha = a["digest"].as_str()?.strip_prefix("sha256:").filter(|s| s.len() == 64)?;
    if a["size"].as_u64()? > MAXIMO {
        return None;
    }
    Some(Publicada { version: etiqueta.trim_start_matches('v').into(), url: url.into(), sha: sha.to_lowercase() })
}

fn sha256(b: &[u8]) -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut h = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, b, &mut h) }.is_ok().then(|| h.iter().map(|x| format!("{x:02x}")).collect())
}

fn bajar(url: &str) -> windows::core::Result<Vec<u8>> {
    let c = HttpClient::new()?;
    c.DefaultRequestHeaders()?.UserAgent()?.TryParseAdd(&HSTRING::from("vorzletras"))?;
    let r = c.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.get()?;
    r.EnsureSuccessStatusCode()?;
    let b: IBuffer = r.Content()?.ReadAsBufferAsync()?.get()?.cast()?;
    let mut v = vec![0; b.Length()? as usize];
    DataReader::FromBuffer(&b)?.ReadBytes(&mut v)?;
    Ok(v)
}

fn carpeta() -> PathBuf {
    datos().join("actualizar")
}

/// Cuándo se miró por última vez: el programa se abre y se cierra a menudo, y no hay que preguntar cada vez.
fn buscado() -> PathBuf {
    datos().join("buscado.txt")
}

fn segundos() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Cuánto falta para volver a mirar, al abrirse.
fn primera(ultima: Option<u64>, ya: u64) -> Duration {
    let pasado = ultima.and_then(|u| ya.checked_sub(u)).map_or(CADA, Duration::from_secs);
    CADA.saturating_sub(pasado).max(AL_ABRIR)
}

fn intentos_de(v: &str) -> u32 {
    let t = std::fs::read_to_string(datos().join("actualizar.txt")).unwrap_or_default();
    t.split_once(' ').filter(|x| x.0 == v).and_then(|x| x.1.trim().parse().ok()).unwrap_or(0)
}

/// Si hay una nueva, la deja bajada y comprobada. Devuelve su versión y dónde está.
fn buscar() -> Result<Option<(String, PathBuf)>, String> {
    let v: Value = serde_json::from_slice(&bajar(ULTIMA).map_err(|e| format!("consultar: {e}"))?).map_err(|e| format!("consultar: {e}"))?;
    let Some(p) = mas_nueva(&v, env!("CARGO_PKG_VERSION")).filter(|p| intentos_de(&p.version) < INTENTOS) else {
        return Ok(None);
    };
    let b = bajar(&p.url).map_err(|e| format!("descargar: {e}"))?;
    if sha256(&b).as_ref() != Some(&p.sha) {
        return Err("descargar: el archivo no coincide con su huella".into());
    }
    let f = carpeta().join(format!("{NOMBRE}-{}.exe", p.version));
    std::fs::create_dir_all(carpeta()).and_then(|_| std::fs::write(&f, b)).map_err(|e| format!("guardar: {e}"))?;
    Ok(Some((p.version, f)))
}

pub struct Nueva {
    lista: Arc<Mutex<Option<(String, PathBuf)>>>,
    permitida: Arc<AtomicBool>,
    aviso: Option<Sender<()>>,
}

impl Nueva {
    pub fn vigilar(permitida: bool, demo: bool, avisar: impl Fn() + Send + 'static) -> Self {
        let lista = Arc::new(Mutex::new(None));
        let permitida = Arc::new(AtomicBool::new(permitida));
        if demo || !sistema::es_la_instalada() {
            return Nueva { lista, permitida, aviso: None };
        }
        let (tx, rx) = channel();
        let (l, p) = (lista.clone(), permitida.clone());
        std::thread::spawn(move || hilo(l, p, rx, avisar));
        Nueva { lista, permitida, aviso: Some(tx) }
    }

    /// Al encenderla se busca en el momento.
    pub fn permitir(&self, si: bool) {
        if self.permitida.swap(si, Ordering::Relaxed) != si && si {
            if let Some(a) = &self.aviso {
                let _ = a.send(());
            }
        }
    }

    pub fn hay(&self) -> bool {
        self.permitida.load(Ordering::Relaxed) && self.lista.lock().unwrap().is_some()
    }

    /// Abre la nueva, que cierra esta, se pone en su sitio y vuelve a abrirse como estaba.
    pub fn poner(&self) {
        let Some((v, f)) = self.lista.lock().unwrap().take() else { return };
        let _ = std::fs::write(datos().join("actualizar.txt"), format!("{v} {}", intentos_de(&v) + 1));
        let _ = std::process::Command::new(f).arg("--instalar").spawn();
    }
}

fn hilo(lista: Arc<Mutex<Option<(String, PathBuf)>>>, permitida: Arc<AtomicBool>, rx: Receiver<()>, avisar: impl Fn()) {
    let (mut limpia, mut fallos) = (false, 0);
    let mut espera = AL_ABRIR;
    // Con una versión recién puesta aún no se ha mirado.
    let ultima = std::fs::read_to_string(buscado()).ok().and_then(|t| t.trim().parse().ok());
    let mut falta = primera(ultima, segundos()).saturating_sub(AL_ABRIR);
    loop {
        match rx.recv_timeout(espera) {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) => falta = Duration::ZERO,
        }
        if !limpia {
            limpia = true;
            // Lo que quedara de la vez anterior.
            let _ = std::fs::remove_dir_all(carpeta());
        }
        if !falta.is_zero() {
            espera = std::mem::take(&mut falta);
            continue;
        }
        espera = CADA;
        if permitida.load(Ordering::Relaxed) && lista.lock().unwrap().is_none() {
            match buscar() {
                Ok(n) => {
                    fallos = 0;
                    let _ = std::fs::write(buscado(), segundos().to_string());
                    if n.is_some() {
                        *lista.lock().unwrap() = n;
                        avisar();
                    }
                }
                Err(e) => {
                    let _ = std::fs::write(datos().join("error.txt"), e);
                    espera = reintento(fallos);
                    fallos += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn publicada(tag: &str, url: &str, digest: &str) -> Value {
        serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false,
            "assets": [{"name": "otro.txt"}, {"name": ARCHIVO, "size": 5_000_000, "digest": digest, "browser_download_url": url}]})
    }

    #[test]
    fn versiones() {
        assert_eq!(version("v0.10.2"), Some([0, 10, 2]));
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!((version("v1.2"), version("1.2.3.4"), version("1.2.x"), version("")), (None, None, None, None));
    }

    #[test]
    fn solo_una_mas_nueva_y_comprobable() {
        let (url, sha) = (format!("{DESCARGAS}v0.4.0/{ARCHIVO}"), format!("sha256:{}", "a".repeat(64)));
        let v = publicada("v0.4.0", &url, &sha);
        assert_eq!(mas_nueva(&v, "0.3.9").map(|p| p.version), Some("0.4.0".into()));
        assert_eq!((mas_nueva(&v, "0.4.0"), mas_nueva(&v, "0.10.0")), (None, None));
        // Sin huella, o desde otro sitio, no.
        assert_eq!(mas_nueva(&publicada("v0.4.0", &url, ""), "0.3.0"), None);
        assert_eq!(mas_nueva(&publicada("v0.4.0", "https://example.com/VorzLetras.exe", &sha), "0.3.0"), None);
        let mut b = v.clone();
        b["prerelease"] = true.into();
        assert_eq!((mas_nueva(&b, "0.3.0"), mas_nueva(&Value::Null, "0.3.0")), (None, None));
    }

    #[test]
    fn al_abrirse_no_pregunta_cada_vez() {
        let ya = 1_000_000;
        assert_eq!((primera(None, ya), primera(Some(ya - 7 * 3600), ya)), (AL_ABRIR, AL_ABRIR));
        assert_eq!(primera(Some(ya - 3600), ya).as_secs(), 5 * 3600);
        // Con el reloj cambiado hacia atrás, como si no se supiera.
        assert_eq!(primera(Some(ya + 50), ya), AL_ABRIR);
    }

    #[test]
    fn sin_conexion_se_reintenta() {
        assert_eq!([0, 1, 2].map(|n| reintento(n).as_secs()), [60, 120, 240]);
        assert_eq!((reintento(9), reintento(u32::MAX)), (CADA, CADA));
    }

    #[test]
    fn huella() {
        assert_eq!(sha256(b"abc").as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    }

    /// Con la página de verdad: baja la última y comprueba su huella.
    #[test]
    #[ignore]
    fn en_github() {
        let v: Value = serde_json::from_slice(&bajar(ULTIMA).unwrap()).unwrap();
        let p = mas_nueva(&v, "0.0.1").unwrap();
        let b = bajar(&p.url).unwrap();
        println!("{p:?} {} bytes", b.len());
        assert_eq!(sha256(&b).unwrap(), p.sha);
    }
}
