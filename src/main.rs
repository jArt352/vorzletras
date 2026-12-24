#![windows_subsystem = "windows"]
//! VorzLetras: reproductor flotante con la letra en modo karaoke, compatible con Spotify.
//!
//! Sin argumentos lo abre (o lo saca, si estaba escondido). Otros programas pueden manejarlo con
//! los argumentos de `main` y con lo que publica en `ajustes.json`; está explicado en el README.

mod dormido;
mod karaoke;
mod menu;
mod musica;
mod nueva;
mod sistema;
mod tono;

use eframe::egui::{self, Color32, Context, CornerRadius, FontFamily, Stroke};
use std::path::PathBuf;
use std::sync::Arc;
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const NOMBRE: &str = "VorzLetras";

const CRISTAL: Color32 = Color32::from_rgb(20, 22, 28);
const TEXTO: Color32 = Color32::from_rgb(236, 239, 246);
const TENUE: Color32 = Color32::from_rgb(150, 157, 174);

/// Velo blanco de opacidad exacta (`blanco` sale más claro por la corrección gamma).
fn velo(a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(a, a, a, a)
}

fn blanco(a: u8) -> Color32 {
    Color32::from_white_alpha(a)
}

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut std::ffi::c_void)
}

/// Carpeta con las preferencias y las letras ya vistas.
fn datos() -> PathBuf {
    let base = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()));
    let p = base.join(NOMBRE);
    let _ = std::fs::create_dir_all(&p);
    p
}

fn abrir(ruta: &str) {
    unsafe {
        let _ = ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(ruta), None, None, SW_SHOWNORMAL);
    }
}

fn exe_del_proceso(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut b = vec![0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        if r.is_ok() { String::from_utf16_lossy(&b[..n as usize]) } else { String::new() }
    }
}

/// Fuera de Alt+Tab y de la barra de tareas, y sin quitar el foco a la ventana en uso.
fn estilo_de_sistema(h: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let n = ((ex | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0) | WS_EX_NOACTIVATE.0;
        if n != ex {
            SetWindowLongPtrW(h, GWL_EXSTYLE, n as isize);
        }
    }
}

fn poner_estilo(ctx: &Context) {
    // Segoe UI: la letra del propio Windows, limpia y legible.
    if let Some(letra) = eframe::fuente(std::path::Path::new(r"C:\Windows\Fonts\segoeui.ttf")) {
        let mut f = egui::FontDefinitions::default();
        f.font_data.insert("segoe".into(), Arc::new(letra));
        if let Some(fam) = f.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "segoe".into());
        }
        ctx.set_fonts(f);
    }
    colores(ctx);
}

/// El color del kit, y al día si cambia el fondo de pantalla.
fn seguir_fondo(ctx: &Context) {
    let c = ctx.clone();
    tono::vigilar(move || {
        colores(&c);
        c.request_repaint();
    });
}

fn colores(ctx: &Context) {
    let mut v = egui::Visuals::dark();
    v.window_fill = tono::oscuro(CRISTAL);
    v.panel_fill = tono::oscuro(CRISTAL);
    v.window_stroke = Stroke::new(1.0f32, blanco(28));
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(12);
    v.override_text_color = Some(TEXTO);
    ctx.set_visuals(v);
}

/// Cómo estaba, de una a otra.
fn resto() -> String {
    std::env::args().nth(2).unwrap_or_default()
}

fn main() -> eframe::Result {
    match std::env::args().nth(1).unwrap_or_default().as_str() {
        // Al iniciar sesión, o si se cerró por un error: solo si está activado, y sin forzar.
        "--inicio" => {
            if karaoke::activo() {
                karaoke::dormir("");
            }
        }
        // Se pasan el relevo entre ellas: con ventana, o esperando sin ella.
        "--despertar" => return karaoke::despertar(&resto(), false),
        "--menu" => return karaoke::despertar(&resto(), true),
        "--dormido" => karaoke::dormir(&resto()),
        "--tono" => tono::mirar(),
        "--desactivar" => karaoke::desactivar(),
        "--cerrar" => karaoke::cerrar(),
        "--demo" => return karaoke::abrir_ventana(true, true),
        "--instalar" => {
            if let Err(e) = sistema::instalar() {
                let _ = std::fs::write(datos().join("error.txt"), e);
                sistema::reabrir();
                std::process::exit(1);
            }
        }
        "--desinstalar" => sistema::desinstalar(),
        _ => {
            if !sistema::ofrecer_instalar() {
                return Ok(());
            }
            karaoke::activar();
            if karaoke::abierto() {
                karaoke::sacar();
            } else {
                return karaoke::abrir_ventana(false, true);
            }
        }
    }
    Ok(())
}
