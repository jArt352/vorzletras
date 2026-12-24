//! Escondido no hace falta ventana, y solo por tenerla la gráfica se queda con casi 100 MB. Pasado un
//! rato el programa se cierra y deja en su sitio esta espera, que ocupa unos pocos: conserva el icono
//! junto al reloj y vuelve a abrirlo cuando toca.

use crate::nueva::Nueva;
use crate::sistema::Icono;
use crate::{karaoke, NOMBRE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Solo puede haber uno. Con `espera`, el anterior se está cerrando para dejarle el sitio a este.
pub fn turno(espera: bool) -> bool {
    let fin = Instant::now() + Duration::from_secs(if espera { 5 } else { 0 });
    loop {
        unsafe {
            let m = CreateMutexW(None, true, &HSTRING::from(format!("Local\\{NOMBRE}Unico")));
            let ocupado = GetLastError() == ERROR_ALREADY_EXISTS;
            match m {
                Ok(m) if ocupado => drop(CloseHandle(m)),
                // Se suelta solo al terminar el programa.
                _ => return true,
            }
        }
        if Instant::now() >= fin {
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Abre otra copia de este programa para que siga ella, sin el cursor de «trabajando».
pub fn relevo(args: &str) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut orden: Vec<u16> = format!("\"{}\" {args}\0", exe.display()).encode_utf16().collect();
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, dwFlags: STARTF_FORCEOFFFEEDBACK, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    unsafe {
        if CreateProcessW(None, Some(PWSTR(orden.as_mut_ptr())), None, None, false, PROCESS_CREATION_FLAGS(0), None, None, &si, &mut pi).is_ok() {
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
    }
}

unsafe extern "system" fn atender(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(h, m, wp, lp)
}

/// La Barra y el instalador buscan el programa por su ventana: esta tiene el mismo título y no se ve.
unsafe fn doble() -> Option<HWND> {
    let m = GetModuleHandleW(None).ok()?;
    let clase = HSTRING::from(format!("{NOMBRE}Dormido"));
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(atender), hInstance: m.into(), lpszClassName: PCWSTR(clase.as_ptr()), ..Default::default() });
    let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, &clase, &HSTRING::from(karaoke::TITULO), WS_POPUP, 0, 0, 0, 0, None, None, Some(m.into()), None).ok()?;
    let _ = SetWindowRgn(h, Some(CreateRectRgn(0, 0, 0, 0)), false);
    Some(h)
}

pub enum Sigue {
    /// Nada que enseñar. `None`: hasta que avisen.
    Durmiendo(Option<Duration>),
    /// Hay que abrir la ventana, con estos argumentos.
    Despierta(String),
}

/// `mirar` dice si ya toca enseñarlo, y con qué argumentos se abriría para sacar su menú; recibe si
/// acaban de pedirlo desde la Barra o el icono.
pub fn dormir(actualizar: bool, mut mirar: impl FnMut(bool) -> (Sigue, String)) {
    if !turno(true) {
        return;
    }
    unsafe {
        let (Some(alternar), Ok(aviso), Some(_h)) = (karaoke::senal(), CreateEventW(None, false, false, None), doble()) else { return };
        let (pedido, menu) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let a = aviso.0 as isize;
        let avisar = move || drop(SetEvent(HANDLE(a as *mut _)));
        let (p, m) = (pedido.clone(), menu.clone());
        let icono = Icono::poner(move |derecho| {
            if derecho { &m } else { &p }.store(true, Ordering::Relaxed);
            avisar();
        });
        icono.novedades();
        let nueva = Nueva::vigilar(actualizar, false, avisar);
        let mut alternado = false;
        let sigue = loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                DispatchMessageW(&msg);
            }
            let hay = nueva.hay();
            if hay && !karaoke::pantalla_completa() {
                nueva.poner();
            }
            alternado |= pedido.swap(false, Ordering::Relaxed);
            let (toca, con_menu) = mirar(std::mem::take(&mut alternado));
            if menu.swap(false, Ordering::Relaxed) {
                break con_menu;
            }
            let espera = match toca {
                Sigue::Despierta(args) => break args,
                Sigue::Durmiendo(t) => t.or(hay.then_some(Duration::from_secs(30))),
            };
            let ms = espera.map_or(INFINITE, |d| d.as_millis() as u32);
            alternado = MsgWaitForMultipleObjects(Some(&[alternar, aviso]), false, ms, QS_ALLINPUT) == WAIT_OBJECT_0;
        };
        drop(icono);
        relevo(&sigue);
    }
}
