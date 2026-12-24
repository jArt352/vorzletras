//! Sustituto ligero de `eframe` para Windows.
//!
//! El `eframe` original dibuja con OpenGL, y solo cargar el controlador de la gráfica ocupa de 50 a 90 MB por
//! programa. Este dibuja con el procesador y repinta únicamente los trozos que cambian. Mantiene los mismos
//! nombres, así que el resto del programa no se entera.
//!
//! El manejo de las ventanas sigue el de eframe 0.31 (Emil Ernerfeldt, MIT o Apache-2.0).

mod pintor;
mod ventana;

pub use egui;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

/// Lo que se pasa a [`App::update`]. No lleva nada: existe para mantener la firma.
pub struct Frame(());

pub struct CreationContext {
    pub egui_ctx: egui::Context,
}

pub type AppCreator<'a> = Box<dyn 'a + FnOnce(&CreationContext) -> Result<Box<dyn 'a + App>>>;

pub trait App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut Frame);

    /// Color de fondo de la ventana, con el alfa ya multiplicado.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.window_fill().to_normalized_gamma_f32()
    }
}

#[derive(Default)]
pub struct NativeOptions {
    pub viewport: egui::ViewportBuilder,
    pub centered: bool,
}

pub fn run_native(_nombre: &str, opciones: NativeOptions, crear: AppCreator<'_>) -> Result {
    ventana::correr(opciones, crear)
}

/// Abre una fuente sin copiarla: Windows lee del disco solo los trozos que se usan, y no cuentan como memoria propia.
pub fn fuente(ruta: &std::path::Path) -> Option<egui::FontData> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};
    let f = std::fs::File::open(ruta).ok()?;
    let n = f.metadata().ok()?.len() as usize;
    if n == 0 {
        return None;
    }
    // SAFETY: la vista no se cierra nunca, así que sigue siendo válida toda la vida del programa.
    let datos: &'static [u8] = unsafe {
        let m = CreateFileMappingW(HANDLE(f.as_raw_handle()), None, PAGE_READONLY, 0, 0, None).ok()?;
        let v = MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
        let _ = CloseHandle(m);
        if v.Value.is_null() {
            return None;
        }
        std::slice::from_raw_parts(v.Value as *const u8, n)
    };
    Some(egui::FontData::from_static(datos))
}
