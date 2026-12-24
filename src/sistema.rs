//! Lo que toca de Windows: instalarse, arrancar al iniciar sesión y el icono junto al reloj.
//! Todo es del usuario actual, sin permisos de administrador, y `desinstalar` lo deshace.

use crate::{karaoke, NOMBRE};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winreg::RegKey;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const QUITAR: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VorzLetras";

fn yo() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

// ---------------------------------------------------------------- arranque

pub fn arranca_con_windows() -> bool {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).and_then(|k| k.get_value::<String, _>(NOMBRE)).is_ok()
}

pub fn arrancar_con_windows(si: bool) -> std::io::Result<()> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
    if si {
        k.set_value(NOMBRE, &format!("\"{}\" --inicio", yo().display()))
    } else {
        k.delete_value(NOMBRE)
    }
}

// ---------------------------------------------------------------- instalar

fn carpeta() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Programs").join(NOMBRE)
}

fn acceso() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join(r"Microsoft\Windows\Start Menu\Programs")
        .join(format!("{NOMBRE}.lnk"))
}

fn crear_acceso(exe: &std::path::Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let e = HSTRING::from(exe.as_os_str());
        sl.SetPath(&e)?;
        sl.SetDescription(w!("Reproductor flotante con la letra en modo karaoke"))?;
        sl.SetIconLocation(&e, 0)?;
        let pf: IPersistFile = sl.cast()?;
        pf.Save(&HSTRING::from(acceso().as_os_str()), true)
    }
}

fn instalado() -> PathBuf {
    carpeta().join("vorzletras.exe")
}

/// Es la copia instalada, y no una descargada o recién compilada.
pub fn es_la_instalada() -> bool {
    matches!((yo().canonicalize(), instalado().canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Si no se pudo cambiar por otra versión, sigue la que había.
pub fn reabrir() {
    let _ = std::process::Command::new(instalado()).arg("--inicio").spawn();
}

fn aviso(texto: &str, estilo: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(texto), &HSTRING::from(NOMBRE), estilo | MB_SETFOREGROUND) }
}

/// Doble clic en una copia que no es la instalada: ofrece instalarla. Devuelve si hay que seguir
/// y abrirlo tal cual, sin instalar.
/// Está mientras no se haya contado lo nuevo de esta versión.
fn recien() -> PathBuf {
    crate::datos().join("recien.txt")
}

pub fn ofrecer_instalar() -> bool {
    let (este, exe) = (yo(), instalado());
    if cfg!(debug_assertions) || es_la_instalada() {
        return true;
    }
    let ya = exe.exists();
    let igual = ya && std::fs::read(&este).ok() == std::fs::read(&exe).ok();
    let v = env!("CARGO_PKG_VERSION");
    let r = if igual {
        IDNO
    } else if ya {
        aviso(&format!("Ya tienes {NOMBRE} instalado.\n\n¿Quieres cambiarlo por esta versión ({v})? Tus ajustes se conservan."), MB_YESNOCANCEL | MB_ICONQUESTION)
    } else {
        aviso(
            &format!("¿Quieres instalar {NOMBRE}?\n\nSí: queda en el menú Inicio y se abre con Windows.\nNo: solo se abre ahora, sin instalar nada."),
            MB_YESNOCANCEL | MB_ICONQUESTION,
        )
    };
    match r {
        IDYES => {
            if let Err(e) = instalar() {
                aviso(&format!("No se pudo instalar.\n\n{e}"), MB_ICONERROR);
            }
            false
        }
        IDNO if ya => {
            let _ = std::process::Command::new(exe).spawn();
            false
        }
        IDNO => true,
        _ => false,
    }
}

/// Se copia a la carpeta de programas del usuario, con su acceso en Inicio, su arranque y su
/// entrada en «Aplicaciones instaladas». Al terminar, se abre.
pub fn instalar() -> Result<(), String> {
    let exe = instalado();
    let nueva = !exe.exists();
    karaoke::cerrar();
    std::fs::create_dir_all(carpeta()).map_err(|e| e.to_string())?;
    if yo() != exe {
        // Primero al lado y luego se cambia de golpe: si se corta la luz, no queda a medias.
        let copia = exe.with_extension("nuevo");
        std::fs::copy(yo(), &copia).map_err(|e| format!("copiar: {e}"))?;
        // Al cerrarse, Windows tarda un momento en soltar el archivo.
        let mut r = Ok(());
        for _ in 0..20 {
            r = std::fs::rename(&copia, &exe);
            if r.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            // La barra puede haberlo reabierto mientras tanto.
            karaoke::cerrar();
        }
        if let Err(e) = r {
            let _ = std::fs::remove_file(&copia);
            return Err(format!("cambiar: {e}"));
        }
    }
    crear_acceso(&exe).map_err(|e| format!("menú Inicio: {e}"))?;
    let registro = || -> std::io::Result<()> {
        let raiz = RegKey::predef(HKEY_CURRENT_USER);
        // Al actualizar se respeta si se había quitado del arranque.
        if nueva || arranca_con_windows() {
            raiz.create_subkey(RUN)?.0.set_value(NOMBRE, &format!("\"{}\" --inicio", exe.display()))?;
        }
        let (k, _) = raiz.create_subkey(QUITAR)?;
        if k.get_value::<String, _>("DisplayVersion").is_ok_and(|v| v != env!("CARGO_PKG_VERSION")) {
            let _ = std::fs::write(recien(), "");
        }
        k.set_value("DisplayName", &NOMBRE)?;
        k.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
        k.set_value("Publisher", &"Vorz")?;
        k.set_value("DisplayIcon", &format!("{},0", exe.display()))?;
        k.set_value("InstallLocation", &carpeta().display().to_string())?;
        k.set_value("UninstallString", &format!("\"{}\" --desinstalar", exe.display()))?;
        k.set_value("NoModify", &1u32)?;
        k.set_value("NoRepair", &1u32)
    };
    registro().map_err(|e| format!("registro: {e}"))?;
    karaoke::apuntar_exe(&exe);
    // Una actualización no lo activa si estaba desactivado.
    let mut c = std::process::Command::new(&exe);
    if !nueva {
        c.arg("--inicio");
    }
    c.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Quita el programa. Las preferencias y las letras guardadas se quedan en su carpeta.
pub fn desinstalar() {
    use std::os::windows::process::CommandExt;
    karaoke::desactivar();
    let raiz = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(k) = raiz.open_subkey_with_flags(RUN, KEY_SET_VALUE) {
        let _ = k.delete_value(NOMBRE);
    }
    let _ = raiz.delete_subkey_all(QUITAR);
    let _ = std::fs::remove_file(acceso());
    let exe = instalado();
    if exe.exists() {
        // Un programa no puede borrarse a sí mismo: lo hace la consola un segundo después.
        // `rmdir` sin /s solo quita la carpeta si se queda vacía.
        let orden = format!("/c ping -n 3 127.0.0.1 >nul & del \"{}\" & rmdir \"{}\"", exe.display(), carpeta().display());
        let _ = std::process::Command::new("cmd").raw_arg(orden).creation_flags(0x0800_0000).spawn();
    }
}

// ---------------------------------------------------------------- icono junto al reloj

const AVISO: u32 = WM_APP + 1;
/// Qué trae esta versión, en una o dos frases (Windows corta a los 255).
const NOVEDADES: &str = "Con Spotify cerrado ya no ocupa casi nada, y con la música en marcha gasta menos. Y desde ahora te avisa de lo nuevo cada vez que se actualiza.";
const PAGINA: PCWSTR = w!("https://github.com/jArt352/vorzletras/releases/latest");
static EXPLORADOR: AtomicU32 = AtomicU32::new(0);
static PULSADO: OnceLock<Box<dyn Fn(bool) + Send + Sync>> = OnceLock::new();

fn datos_icono(h: HWND) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: AVISO,
        ..Default::default()
    };
    for (a, b) in d.szTip.iter_mut().zip(NOMBRE.encode_utf16()) {
        *a = b;
    }
    unsafe {
        if let Ok(m) = GetModuleHandleW(None) {
            let (x, y) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            if let Ok(i) = LoadImageW(Some(m.into()), PCWSTR(1 as *const u16), IMAGE_ICON, x, y, LR_SHARED) {
                d.hIcon = HICON(i.0);
            }
        }
    }
    d
}

unsafe extern "system" fn atender(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        AVISO => {
            let boton = lp.0 as u32 & 0xFFFF;
            if boton == NIN_BALLOONUSERCLICK {
                let _ = ShellExecuteW(None, w!("open"), PAGINA, None, None, SW_SHOWNORMAL);
            }
            if let (WM_LBUTTONUP | WM_RBUTTONUP, Some(f)) = (boton, PULSADO.get()) {
                f(boton == WM_RBUTTONUP);
            }
            LRESULT(0)
        }
        // El Explorador se ha reiniciado: hay que volver a ponerlo.
        _ if m != 0 && m == EXPLORADOR.load(Ordering::Relaxed) => {
            let _ = Shell_NotifyIconW(NIM_ADD, &datos_icono(h));
            LRESULT(0)
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

/// El icono junto al reloj. Avisa con `false` al pulsarlo y con `true` si es el botón derecho.
pub struct Icono(Arc<AtomicBool>, isize);

impl Icono {
    pub fn poner(pulsado: impl Fn(bool) + Send + Sync + 'static) -> Icono {
        let _ = PULSADO.set(Box::new(pulsado));
        let puesto = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let p = puesto.clone();
        std::thread::spawn(move || unsafe {
            let clase = w!("VorzLetrasIcono");
            let Ok(m) = GetModuleHandleW(None) else { return };
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(atender), hInstance: m.into(), lpszClassName: clase, ..Default::default() });
            EXPLORADOR.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            // Una ventana normal que nunca se enseña: las «de mensajes» no reciben TaskbarCreated.
            let Ok(h) = CreateWindowExW(WS_EX_TOOLWINDOW, clase, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(m.into()), None) else { return };
            p.store(Shell_NotifyIconW(NIM_ADD, &datos_icono(h)).as_bool(), Ordering::Relaxed);
            let _ = tx.send(h.0 as isize);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        let h = rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(0);
        Icono(puesto, h)
    }

    /// Si se acaba de actualizar, un aviso de Windows lo cuenta. Al pulsarlo se abre la página de la
    /// versión. Solo sale una vez.
    pub fn novedades(&self) {
        if !self.0.load(Ordering::Relaxed) || !es_la_instalada() || std::fs::remove_file(recien()).is_err() {
            return;
        }
        let mut d = datos_icono(crate::hwnd(self.1));
        d.uFlags = NIF_INFO | NIF_ICON;
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        let titulo = format!("{NOMBRE} se ha actualizado a la {}", env!("CARGO_PKG_VERSION"));
        d.szInfoTitle.iter_mut().take(63).zip(titulo.encode_utf16()).for_each(|(a, b)| *a = b);
        d.szInfo.iter_mut().take(255).zip(NOVEDADES.encode_utf16()).for_each(|(a, b)| *a = b);
        unsafe {
            if let Ok(m) = GetModuleHandleW(None) {
                let l = GetSystemMetrics(SM_CXICON);
                if let Ok(i) = LoadImageW(Some(m.into()), PCWSTR(1 as *const u16), IMAGE_ICON, l, l, LR_SHARED) {
                    d.hBalloonIcon = HICON(i.0);
                }
            }
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
}

impl Drop for Icono {
    fn drop(&mut self) {
        if self.0.load(Ordering::Relaxed) {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &datos_icono(crate::hwnd(self.1)));
            }
        }
    }
}
