//! El color del kit: sale del fondo de pantalla y es el mismo en la Barra, VorzLetras y VorzTokens.
//!
//! El primero que nota un cambio de fondo lo mira y lo apunta en el registro (`Software\Vorz`); los demás lo leen de
//! ahí. Mirar la imagen lo hace otro proceso que dura un instante, para que su memoria no se quede en el programa.
//! Mientras el fondo no cambia, esto solo es un hilo dormido.

use eframe::egui::Color32;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{HANDLE, SIZE};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PostThreadMessageW, MSG, WM_NULL};
use winreg::enums::{HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ};
use winreg::RegKey;

#[link(name = "advapi32")]
extern "system" {
    /// A mano: con la pieza del registro de `windows`, compilar tarda el doble.
    fn RegNotifyChangeKeyValue(clave: isize, debajo: i32, que: u32, suceso: isize, aparte: i32) -> i32;
}
/// Que cambie un valor, y que siga valiendo aunque acabe el hilo que lo pidió.
const VALORES: u32 = 0x4 | 0x1000_0000;

const CLAVE: &str = r"Software\Vorz";
const ESCRITORIO: &str = r"Control Panel\Desktop";
const COLORES: &str = r"Control Panel\Colors";
/// El de siempre, sin fondo del que sacarlo.
const PROPIO: Color32 = Color32::from_rgb(130, 177, 255);

/// 0: el de siempre. Si no, 0x01RRGGBB.
static TONO: AtomicU32 = AtomicU32::new(0);

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Color de lo encendido, lo elegido y lo que avanza. Claro: encima va texto oscuro.
pub fn acento() -> Color32 {
    match TONO.load(Ordering::Relaxed) {
        0 => PROPIO,
        v => rgb(v),
    }
}

/// El mismo, más hondo: encima va texto blanco.
#[allow(dead_code)]
pub fn acento_hondo() -> Color32 {
    let (_, c, h) = a_lch(acento());
    de_lch(0.60, c * 1.15, h)
}

/// Un gris oscuro de los paneles, con una pizca del color del fondo e igual de oscuro.
pub fn oscuro(base: Color32) -> Color32 {
    let v = TONO.load(Ordering::Relaxed);
    if v == 0 {
        return base;
    }
    let ((l, c, _), (_, ca, h)) = (a_lch(base), a_lch(rgb(v)));
    let t = de_lch(l, c.max(0.022).min(ca * 0.4), h);
    Color32::from_rgba_premultiplied(t.r(), t.g(), t.b(), base.a())
}

// ---------------------------------------------------------------- color (OKLCH: claridad, viveza y matiz)

fn a_lch(c: Color32) -> (f32, f32, f32) {
    let l = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (l(c.r()), l(c.g()), l(c.b()));
    let x = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let y = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let z = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let ll = 0.210_454_26 * x + 0.793_617_8 * y - 0.004_072_047 * z;
    let a = 1.977_998_5 * x - 2.428_592_2 * y + 0.450_593_7 * z;
    let bb = 0.025_904_037 * x + 0.782_771_77 * y - 0.808_675_77 * z;
    (ll, a.hypot(bb), bb.atan2(a))
}

/// Si ese color no cabe en la pantalla, el más vivo que quepa con el mismo matiz y la misma claridad.
fn de_lch(l: f32, c: f32, h: f32) -> Color32 {
    let mut c = c;
    loop {
        let (a, b) = (c * h.cos(), c * h.sin());
        let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let v = [
            4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
            -1.268_438 * x + 2.609_757_4 * y - 0.341_319_38 * z,
            -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
        ];
        if c < 0.004 || v.iter().all(|v| (-0.001..=1.001).contains(v)) {
            let s = |v: f32| {
                let v = v.clamp(0.0, 1.0);
                let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                (v * 255.0).round() as u8
            };
            return Color32::from_rgb(s(v[0]), s(v[1]), s(v[2]));
        }
        c *= 0.94;
    }
}

/// El color que manda en una imagen, llevado a la claridad de un acento.
fn de_imagen(px: &[Color32]) -> Color32 {
    const N: usize = 36;
    let vuelta = std::f32::consts::TAU;
    let mut v: Vec<(f32, f32, f32)> = vec![];
    let mut cubos = [0.0f32; N];
    for p in px {
        let (l, c, h) = a_lch(*p);
        // Lo casi negro, lo casi blanco y lo gris no tienen un matiz que valga.
        if c < 0.025 || !(0.16..0.97).contains(&l) {
            continue;
        }
        let peso = c * (1.0 - (l - 0.62).abs());
        let h = h.rem_euclid(vuelta);
        cubos[((h / vuelta * N as f32) as usize).min(N - 1)] += peso;
        v.push((peso, c, h));
    }
    let total: f32 = cubos.iter().sum();
    if total / (px.len().max(1) as f32) < 0.004 {
        // Fondo en blanco y negro: plata.
        return de_lch(0.80, 0.018, 4.6);
    }
    let cerca = |i: usize| (-2i32..=2).map(|d| cubos[(i as i32 + d).rem_euclid(N as i32) as usize] / (1 + d.abs()) as f32).sum::<f32>();
    let i = (0..N).max_by(|a, b| cerca(*a).total_cmp(&cerca(*b))).unwrap_or(0);
    let centro = (i as f32 + 0.5) / N as f32 * vuelta;
    let (mut x, mut y, mut c, mut n) = (0.0, 0.0, 0.0, 0.0);
    for (peso, ci, h) in v {
        let lejos = (h - centro + vuelta * 1.5).rem_euclid(vuelta) - vuelta / 2.0;
        if lejos.abs() < 0.45 {
            (x, y, c, n) = (x + peso * h.cos(), y + peso * h.sin(), c + peso * ci, n + peso);
        }
    }
    de_lch(0.78, (c / n * 1.15).clamp(0.075, 0.13), y.atan2(x))
}

// ---------------------------------------------------------------- mirar el fondo (en el otro proceso)

/// En miniatura y como la ve Windows, así que vale cualquier formato que admita de fondo.
fn leer_imagen(ruta: &str) -> windows::core::Result<Vec<Color32>> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(ruta), None)?;
        let b = f.GetImage(SIZE { cx: 96, cy: 96 }, SIIGBF_THUMBNAILONLY)?;
        let mut m = BITMAP::default();
        GetObjectW(b.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut m as *mut _ as *mut _));
        let (w, h) = (m.bmWidth, m.bmHeight.abs());
        let mut px = vec![0u8; (w * h * 4) as usize];
        let mut i = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let d = GetDC(None);
        let filas = GetDIBits(d, b, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut i, DIB_RGB_COLORS);
        ReleaseDC(None, d);
        let _ = DeleteObject(b.into());
        if filas == 0 || px.is_empty() {
            return Err(windows::core::Error::from_win32());
        }
        Ok(px.chunks_exact(4).map(|p| Color32::from_rgb(p[2], p[1], p[0])).collect())
    }
}

/// La copia que guarda Windows no tiene extensión, y sin ella no hay miniatura.
fn leer_copia() -> Option<Vec<Color32>> {
    let t = std::env::temp_dir().join(format!("vorz-fondo-{}.jpg", std::process::id()));
    std::fs::copy(copia()?, &t).ok()?;
    let px = leer_imagen(&t.display().to_string()).ok();
    let _ = std::fs::remove_file(&t);
    px
}

/// La imagen que se está viendo, también con un pase de fotos. Vacío: un color liso.
fn imagen_puesta() -> Option<String> {
    unsafe {
        let texto = |p: PWSTR| {
            let t = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            t
        };
        let d: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).ok()?;
        let m = texto(d.GetMonitorDevicePathAt(0).ok()?)?;
        texto(d.GetWallpaper(&HSTRING::from(m)).ok()?)
    }
}

fn liso() -> Option<Color32> {
    let t: String = RegKey::predef(HKEY_CURRENT_USER).open_subkey(COLORES).ok()?.get_value("Background").ok()?;
    let v: Vec<u8> = t.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    (v.len() == 3).then(|| Color32::from_rgb(v[0], v[1], v[2]))
}

/// Con `--tono`: escribe el color del fondo y termina.
pub fn mirar() {
    sin_espera();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let apuntada = RegKey::predef(HKEY_CURRENT_USER).open_subkey(ESCRITORIO).and_then(|k| k.get_value::<String, _>("WallPaper")).ok();
    let rutas = [imagen_puesta(), apuntada];
    let px = if rutas[0].as_deref() == Some("") {
        None
    } else {
        rutas.iter().flatten().filter(|r| !r.is_empty()).find_map(|r| leer_imagen(r).ok()).or_else(leer_copia)
    };
    if let Some(px) = px.or_else(|| liso().map(|c| vec![c])) {
        let c = de_imagen(&px);
        let _ = writeln!(std::io::stdout(), "{}", 1 << 24 | (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32);
    }
}

/// Windows pone el cursor de «trabajando» al abrir un programa hasta que este atiende su primer mensaje.
pub fn sin_espera() {
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, Default::default(), Default::default());
        let _ = GetMessageW(&mut MSG::default(), None, 0, 0);
    }
}

// ---------------------------------------------------------------- estar al tanto

/// Copia del fondo que guarda Windows. Cambia con cada foto del pase.
fn copia() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"))
}

/// Cambia cuando cambia el fondo.
fn huella() -> String {
    let fecha = |r: &std::path::Path| {
        let t = std::fs::metadata(r).and_then(|m| m.modified()).ok();
        t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis())
    };
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(ESCRITORIO).ok();
    let ruta: String = k.as_ref().and_then(|k| k.get_value("WallPaper").ok()).unwrap_or_default();
    let pase = k.and_then(|k| k.get_raw_value("TranscodedImageCache").ok()).map_or(0, |v| {
        v.bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3))
    });
    let color = RegKey::predef(HKEY_CURRENT_USER).open_subkey(COLORES).and_then(|k| k.get_value::<String, _>("Background")).unwrap_or_default();
    format!("1|{ruta}|{}|{}|{pase:x}|{color}", fecha(std::path::Path::new(&ruta)), copia().map_or(0, |c| fecha(&c)))
}

/// Vale para todo el kit.
pub fn activo() -> bool {
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(CLAVE);
    k.and_then(|k| k.get_value::<u32, _>("ColoresDelFondo")).map_or(true, |v| v != 0)
}

pub fn poner(si: bool) {
    if let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(CLAVE) {
        let _ = k.set_value("ColoresDelFondo", &(si as u32));
    }
}

/// Al desinstalar: si no queda ningún otro programa del kit, tampoco queda lo apuntado.
pub fn olvidar() {
    let raiz = RegKey::predef(HKEY_CURRENT_USER);
    let puesto = |n: &str| raiz.open_subkey(format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{n}")).is_ok();
    if !["BarraPersonalizador", "VorzLetras", "VorzTokens"].into_iter().any(puesto) {
        for v in ["ColoresDelFondo", "Tono", "Fondo"] {
            let _ = raiz.open_subkey_with_flags(CLAVE, winreg::enums::KEY_SET_VALUE).and_then(|k| k.delete_value(v));
        }
        // Solo si se queda vacía.
        let _ = raiz.delete_subkey(CLAVE);
    }
}

/// Lo apuntado, si es de este fondo.
fn apuntado(huella: &str) -> Option<u32> {
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(CLAVE).ok()?;
    let s: String = k.get_value("Fondo").ok()?;
    let t: u32 = k.get_value("Tono").ok()?;
    (s == huella && t >> 24 == 1).then_some(t)
}

fn calcular() -> Option<u32> {
    let s = std::process::Command::new(std::env::current_exe().ok()?)
        .arg("--tono")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(s.stdout).ok()?.trim().parse().ok().filter(|t: &u32| t >> 24 == 1)
}

/// Pone el color y lo mantiene al día. `avisar` pide volver a dibujar.
pub fn vigilar(avisar: impl Fn() + Send + 'static) {
    let poner = |t: u32| TONO.swap(t, Ordering::Relaxed) != t;
    if activo() {
        // Lo último que se supo, aunque sea de otro fondo: así no arranca con un color y cambia al instante.
        let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(CLAVE);
        poner(k.and_then(|k| k.get_value::<u32, _>("Tono")).unwrap_or(0));
    }
    std::thread::spawn(move || unsafe {
        // Que exista, para poder escucharla.
        let _ = RegKey::predef(HKEY_CURRENT_USER).create_subkey(CLAVE);
        let mut claves = vec![];
        for c in [CLAVE, ESCRITORIO, COLORES] {
            let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(c, KEY_NOTIFY | KEY_READ);
            if let (Ok(k), Ok(e)) = (k, CreateEventW(None, false, false, None)) {
                claves.push((k, e));
            }
        }
        let sucesos: Vec<HANDLE> = claves.iter().map(|c| c.1).collect();
        let escuchar = |i: usize| {
            let (k, e) = &claves[i];
            RegNotifyChangeKeyValue(k.raw_handle() as isize, 0, VALORES, e.0 as isize, 1) == 0
        };
        // Se escucha antes de mirar: lo que cambie entre medias no se pierde.
        if claves.is_empty() || !(0..claves.len()).all(escuchar) {
            return;
        }
        let mut fallida = String::new();
        loop {
            let nuevo = if activo() {
                let s = huella();
                match apuntado(&s) {
                    Some(t) => Some(t),
                    None if s == fallida => None,
                    None => {
                        let t = calcular();
                        match (t, RegKey::predef(HKEY_CURRENT_USER).create_subkey(CLAVE)) {
                            (Some(t), Ok((k, _))) => {
                                let _ = k.set_value("Tono", &t);
                                let _ = k.set_value("Fondo", &s);
                            }
                            _ => fallida = s,
                        }
                        t
                    }
                }
            } else {
                Some(0)
            };
            if nuevo.is_some_and(poner) {
                avisar();
            }
            let i = WaitForMultipleObjects(&sucesos, false, INFINITE).0 as usize;
            if i >= claves.len() || !escuchar(i) {
                return;
            }
            if i != 0 {
                // Windows apunta varias cosas al cambiar el fondo. Cada programa espera un poco distinto: el primero
                // hace el trabajo y los demás lo encuentran hecho.
                std::thread::sleep(Duration::from_millis(600 + (std::process::id() / 4 % 4) as u64 * 350));
            }
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn matiz(c: Color32) -> f32 {
        a_lch(c).2.to_degrees().rem_euclid(360.0)
    }

    #[test]
    fn ida_y_vuelta() {
        for c in [[130, 177, 255], [20, 22, 28], [255, 120, 0], [0, 0, 0], [255, 255, 255], [12, 200, 90]] {
            let c = Color32::from_rgb(c[0], c[1], c[2]);
            let (l, v, h) = a_lch(c);
            let d = de_lch(l, v, h);
            for (a, b) in [(c.r(), d.r()), (c.g(), d.g()), (c.b(), d.b())] {
                assert!(a.abs_diff(b) <= 2, "{c:?} {d:?}");
            }
        }
    }

    #[test]
    fn manda_el_color_que_mas_se_ve() {
        let (azul, naranja, gris) = (Color32::from_rgb(40, 90, 190), Color32::from_rgb(240, 130, 30), Color32::from_rgb(90, 90, 92));
        let mezcla = |a: usize, n: usize, g: usize| {
            let v = [vec![azul; a], vec![naranja; n], vec![gris; g]].concat();
            matiz(de_imagen(&v))
        };
        let cerca = |a: f32, b: Color32| ((a - matiz(b) + 540.0).rem_euclid(360.0) - 180.0).abs() < 8.0;
        assert!(cerca(mezcla(700, 100, 200), azul));
        assert!(cerca(mezcla(100, 700, 200), naranja));
        // Un fondo casi gris con algo de color: ese color.
        assert!(cerca(mezcla(0, 80, 900), naranja));
    }

    #[test]
    fn siempre_se_lee() {
        // Cualquier matiz, vivo o apagado: claro para el acento, oscuro para los paneles.
        for h in (0..360).step_by(5) {
            for (l, c) in [(0.3, 0.05), (0.5, 0.2), (0.8, 0.1), (0.65, 0.3)] {
                let a = de_imagen(&[de_lch(l, c, (h as f32).to_radians()); 50]);
                assert!((a_lch(a).0 - 0.78).abs() < 0.02, "{h} {a:?}");
            }
        }
        for g in [0, 30, 128, 255] {
            let (l, c, _) = a_lch(de_imagen(&[Color32::from_gray(g); 20]));
            assert!(l > 0.75 && c < 0.03);
        }
        assert!(a_lch(de_imagen(&[])).0 > 0.75);
    }

    #[test]
    fn los_paneles_siguen_igual_de_oscuros() {
        let base = Color32::from_rgb(20, 22, 28);
        assert_eq!(oscuro(base), base);
        for t in [0x01FF9040u32, 0x0140E090, 0x01C0C4D0] {
            TONO.store(t, Ordering::Relaxed);
            let (a, b) = (a_lch(oscuro(base)), a_lch(base));
            assert!((a.0 - b.0).abs() < 0.015 && a.1 < 0.035, "{t:x} {a:?}");
            assert!((a_lch(acento_hondo()).0 - 0.60).abs() < 0.02);
        }
        TONO.store(0, Ordering::Relaxed);
    }

    /// Con los fondos que trae Windows: `cargo test muestrario -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn muestrario() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut carpetas = vec![std::path::PathBuf::from(r"C:\Windows\Web")];
        while let Some(c) = carpetas.pop() {
            for e in std::fs::read_dir(c).into_iter().flatten().flatten() {
                let r = e.path();
                if r.is_dir() {
                    carpetas.push(r);
                } else if let Ok(px) = leer_imagen(&r.display().to_string()) {
                    let c = de_imagen(&px);
                    println!("{}|{},{},{}", r.display(), c.r(), c.g(), c.b());
                }
            }
        }
        assert!(leer_copia().is_some());
    }
}
