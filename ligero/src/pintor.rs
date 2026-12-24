//! Dibuja las mallas de egui con el procesador.
//!
//! La ventana se divide en cuadros. Primero se mira qué formas han cambiado y qué cuadros tocan; solo con esos se
//! sigue. De cada uno se resume todo lo que cae dentro; si el resumen es igual que el de la vez anterior, no se toca. Lo demás hace lo mismo que el sombreador de egui: color por vértice
//! multiplicado por la textura, mezclado con el alfa ya multiplicado.

use egui::epaint::{ClippedPrimitive, ClippedShape, ImageData, ImageDelta, Mesh, Primitive, Vertex};
use egui::{Rect, Shape, TextureFilter, TextureId, TexturesDelta};
use std::arch::x86_64::*;
use std::collections::HashMap;

/// Lado de cada cuadro, en píxeles.
const LADO: i32 = 32;
/// Partes en que se divide un píxel para situar los vértices.
const SUB: f32 = 256.0;

enum Puntos {
    /// Las letras: solo cuánto cubre cada punto.
    Letras(Vec<u8>),
    /// Imágenes, en el orden de Windows (azul, verde, rojo, alfa).
    Color(Vec<u32>),
}

struct Textura {
    ancho: usize,
    alto: usize,
    puntos: Puntos,
    suave: bool,
    opaca: bool,
    version: u32,
}

impl Textura {
    /// El punto más cercano, sin salirse.
    #[inline(always)]
    fn punto(&self, x: i32, y: i32) -> u32 {
        let x = x.clamp(0, self.ancho as i32 - 1) as usize;
        let y = y.clamp(0, self.alto as i32 - 1) as usize;
        // SAFETY: las dos coordenadas acaban de limitarse al tamaño, y `puntos` mide ancho × alto.
        unsafe {
            match &self.puntos {
                Puntos::Letras(p) => *p.get_unchecked(y * self.ancho + x) as u32 * 0x0101_0101,
                Puntos::Color(p) => *p.get_unchecked(y * self.ancho + x),
            }
        }
    }
}

#[derive(Default)]
pub struct Texturas {
    t: HashMap<TextureId, Textura>,
    version: u32,
}

fn bgra(c: egui::Color32) -> u32 {
    let [r, g, b, a] = c.to_array();
    u32::from_le_bytes([b, g, r, a])
}

impl Texturas {
    pub fn poner(&mut self, d: &TexturesDelta) {
        for (id, i) in &d.set {
            self.poner_una(*id, i);
        }
    }

    pub fn quitar(&mut self, d: &TexturesDelta) {
        for id in &d.free {
            self.t.remove(id);
        }
    }

    fn poner_una(&mut self, id: TextureId, d: &ImageDelta) {
        let [w, h] = d.image.size();
        let nuevos = match &d.image {
            ImageData::Color(i) => Puntos::Color(i.pixels.iter().map(|c| bgra(*c)).collect()),
            ImageData::Font(f) => Puntos::Letras(f.srgba_pixels(None).map(|c| c.a()).collect()),
        };
        let Some([x0, y0]) = d.pos else {
            self.version += 1;
            let suave = d.options.magnification == TextureFilter::Linear;
            self.t.insert(
                id,
                Textura {
                    ancho: w,
                    alto: h,
                    opaca: matches!(&nuevos, Puntos::Color(p) if p.iter().all(|c| c >> 24 == 255)),
                    puntos: nuevos,
                    suave,
                    version: self.version,
                },
            );
            return;
        };
        let Some(t) = self.t.get_mut(&id) else { return };
        if x0 + w > t.ancho || y0 + h > t.alto {
            return;
        }
        for y in 0..h {
            let (de, a) = (y * w..(y + 1) * w, (y0 + y) * t.ancho + x0);
            match (&nuevos, &mut t.puntos) {
                (Puntos::Letras(n), Puntos::Letras(v)) => v[a..a + w].copy_from_slice(&n[de]),
                (Puntos::Color(n), Puntos::Color(v)) => v[a..a + w].copy_from_slice(&n[de]),
                _ => return,
            }
        }
        // Las letras nuevas van a huecos libres: lo ya dibujado sigue valiendo.
        if matches!(t.puntos, Puntos::Color(_)) {
            self.version += 1;
            t.version = self.version;
            t.opaca = false;
        }
    }
}

/// Un rectángulo de píxeles; el final no entra.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Zona {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Zona {
    fn corta(self, o: Zona) -> Zona {
        Zona {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        }
    }

    pub fn vacia(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    fn une(self, o: Zona) -> Zona {
        if self.vacia() {
            return o;
        }
        Zona {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

/// Un triángulo listo para pintar: vértices en 1/256 de píxel, girando siempre hacia el mismo lado.
#[derive(Clone, Copy)]
struct Tri {
    malla: u32,
    v: [u32; 3],
    p: [(i32, i32); 3],
}

/// Redondeo y parte entera con una sola instrucción; los de Rust llaman a una función si no se exige SSE4.
#[inline(always)]
fn redondo(v: f32) -> i32 {
    // SAFETY: SSE2 está en todos los procesadores de 64 bits.
    unsafe { _mm_cvtss_si32(_mm_set_ss(v)) }
}

#[inline(always)]
fn suelo(v: f32) -> i32 {
    // SAFETY: igual que arriba.
    let i = unsafe { _mm_cvttss_si32(_mm_set_ss(v)) };
    i - (v < i as f32) as i32
}

fn cruz(a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> i64 {
    (b.0 - a.0) as i64 * (c.1 - a.1) as i64 - (b.1 - a.1) as i64 * (c.0 - a.0) as i64
}

#[inline(always)]
fn mezcla(h: u64, x: u64) -> u64 {
    (h.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95)
}

fn resumen_vertice(h: u64, v: &Vertex) -> u64 {
    let h = mezcla(h, v.pos.x.to_bits() as u64 | (v.pos.y.to_bits() as u64) << 32);
    let h = mezcla(h, v.uv.x.to_bits() as u64 | (v.uv.y.to_bits() as u64) << 32);
    mezcla(h, u32::from_le_bytes(v.color.to_array()) as u64)
}

/// Dónde puede verse una forma, con un poco de margen por el suavizado de los bordes.
fn caja(f: &ClippedShape) -> Rect {
    match &f.shape {
        // egui no tiene en cuenta el giro al medir un texto.
        Shape::Text(t) if t.angle != 0.0 => f.clip_rect,
        Shape::Vec(_) => f.clip_rect,
        s => s.visual_bounding_rect().expand(2.0).intersect(f.clip_rect),
    }
}

fn igual(a: &ClippedShape, b: &ClippedShape) -> bool {
    a.clip_rect == b.clip_rect
        && match (&a.shape, &b.shape) {
            // egui guarda los textos ya colocados: si es el mismo, no hace falta leerlo entero.
            (Shape::Text(a), Shape::Text(b)) => {
                std::sync::Arc::ptr_eq(&a.galley, &b.galley)
                    && (
                        a.pos,
                        a.underline,
                        a.fallback_color,
                        a.override_text_color,
                        a.opacity_factor,
                        a.angle,
                    ) == (
                        b.pos,
                        b.underline,
                        b.fallback_color,
                        b.override_text_color,
                        b.opacity_factor,
                        b.angle,
                    )
            }
            (a, b) => a == b,
        }
}

const NADA: Zona = Zona { x0: 0, y0: 0, x1: 0, y1: 0 };

/// Recuerda lo que hay pintado en una ventana.
#[derive(Default)]
pub struct Lienzo {
    /// Ancho, alto, escala, fondo y versión de las imágenes con que se pintó lo que hay.
    como: (i32, i32, u32, u32, u32),
    formas: Vec<ClippedShape>,
    /// Los cuadros que pueden haber cambiado, y la zona que ocupan.
    dudosos: Vec<bool>,
    zona: Zona,
    antes: Vec<u64>,
    ahora: Vec<u64>,
    cuadros: Vec<Vec<u32>>,
    tris: Vec<Tri>,
    /// Qué triángulo cae en qué cuadro.
    pares: Vec<(u32, u32)>,
}

impl Lienzo {
    /// Compara las formas con las de la vez anterior y devuelve las que hacen falta para rehacer lo que cambia.
    pub fn elegir(&mut self, formas: Vec<ClippedShape>, (w, h): (i32, i32), ppp: f32, fondo: u32, t: &Texturas) -> Vec<ClippedShape> {
        let (cw, ch) = ((w + LADO - 1) / LADO, (h + LADO - 1) / LADO);
        let n = (cw * ch) as usize;
        let como = (w, h, ppp.to_bits(), fondo, t.version);
        self.dudosos.clear();
        if self.como != como || self.antes.len() != n {
            self.como = como;
            self.antes = vec![0; n];
            self.cuadros.resize_with(n, Vec::new);
            self.dudosos.resize(n, true);
            self.zona = Zona { x0: 0, y0: 0, x1: w, y1: h };
            self.formas = formas.clone();
            return formas;
        }
        self.dudosos.resize(n, false);
        // Cuadros que ocupa una forma: de la columna x0 a la x1, de la fila y0 a la y1, sin incluir los finales.
        let sitio = |f: &ClippedShape| {
            let c = caja(f);
            if !c.is_positive() {
                return NADA;
            }
            let q = |v: f32, tope: i32| suelo((v * ppp / LADO as f32).clamp(-1.0, tope as f32)).clamp(0, tope);
            Zona {
                x0: q(c.min.x, cw),
                y0: q(c.min.y, ch),
                x1: q(c.max.x, cw - 1) + 1,
                y1: q(c.max.y, ch - 1) + 1,
            }
        };
        let mut zona = NADA;
        let mut duda = |f: &ClippedShape| {
            let z = sitio(f);
            if !z.vacia() {
                zona = zona.une(z);
                (z.y0..z.y1).for_each(|y| self.dudosos[(y * cw + z.x0) as usize..(y * cw + z.x1) as usize].fill(true));
            }
        };
        for i in 0..formas.len().max(self.formas.len()) {
            match (self.formas.get(i), formas.get(i)) {
                (Some(a), Some(b)) if igual(a, b) => {}
                (a, b) => a.into_iter().chain(b).for_each(&mut duda),
            }
        }
        self.zona = Zona {
            x0: zona.x0 * LADO,
            y0: zona.y0 * LADO,
            x1: (zona.x1 * LADO).min(w),
            y1: (zona.y1 * LADO).min(h),
        };
        let hacen_falta = formas.iter().filter(|f| {
            let z = sitio(f).corta(zona);
            !z.vacia() && (z.y0..z.y1).any(|y| self.dudosos[(y * cw + z.x0) as usize..(y * cw + z.x1) as usize].contains(&true))
        });
        let r = hacen_falta.cloned().collect();
        self.formas = formas;
        r
    }

    /// Pinta en `px` (ancho × alto) lo que haya cambiado y dice qué zona es. Las mallas salen de las formas que dio
    /// `elegir`, y `px` tiene que conservar lo de la vez anterior; si no, `olvidar` antes.
    pub fn pintar(&mut self, px: &mut [u32], m: &[ClippedPrimitive], t: &Texturas) -> Zona {
        let (w, h, ppp, fondo, _) = self.como;
        let ppp = f32::from_bits(ppp);
        assert_eq!(px.len(), (w * h) as usize);
        if self.zona.vacia() {
            return NADA;
        }
        let (cw, n) = ((w + LADO - 1) / LADO, self.antes.len());
        let base = mezcla(1, fondo as u64);
        self.ahora.clear();
        self.ahora
            .extend(self.dudosos.iter().zip(&self.antes).map(|(d, a)| if *d { base } else { *a }));
        self.cuadros.iter_mut().for_each(Vec::clear);
        self.tris.clear();
        self.pares.clear();
        for (i, c) in m.iter().enumerate() {
            let Primitive::Mesh(malla) = &c.primitive else { continue };
            let Some(tex) = t.t.get(&malla.texture_id) else { continue };
            self.repartir(i as u32, malla, recorte(c, ppp, w, h), ppp, tex, cw);
        }
        if self.ahora == self.antes {
            return NADA;
        }
        // Solo de los cuadros que han cambiado hace falta saber qué llevan.
        for &(q, k) in &self.pares {
            if self.ahora[q as usize] != self.antes[q as usize] {
                self.cuadros[q as usize].push(k);
            }
        }
        let mut sucia = NADA;
        for i in 0..n {
            if self.ahora[i] == self.antes[i] {
                continue;
            }
            let (cx, cy) = (i as i32 % cw * LADO, i as i32 / cw * LADO);
            let z = Zona { x0: cx, y0: cy, x1: (cx + LADO).min(w), y1: (cy + LADO).min(h) };
            sucia = sucia.une(z);
            for y in z.y0..z.y1 {
                px[(y * w + z.x0) as usize..(y * w + z.x1) as usize].fill(fondo);
            }
            // Lo que queda debajo de algo opaco que llena el cuadro no hace falta pintarlo.
            let desde = self.cuadros[i]
                .iter()
                .rposition(|k| tapa(&self.tris[*k as usize], z, m, ppp, (w, h), t))
                .unwrap_or(0);
            for &k in &self.cuadros[i][desde..] {
                let tri = &self.tris[k as usize];
                let c = &m[tri.malla as usize];
                let Primitive::Mesh(malla) = &c.primitive else { continue };
                triangulo(px, w, z.corta(recorte(c, ppp, w, h)), tri, malla, &t.t[&malla.texture_id]);
            }
        }
        std::mem::swap(&mut self.antes, &mut self.ahora);
        sucia
    }

    /// Reparte los triángulos de una malla por los cuadros que tocan y los suma a su resumen.
    fn repartir(&mut self, i: u32, malla: &Mesh, corte: Zona, ppp: f32, tex: &Textura, cw: i32) {
        if corte.vacia() {
            return;
        }
        let base = mezcla(ppp.to_bits() as u64, tex.version as u64);
        let junta = |z: Zona| (z.x0 as u16 as u64) | (z.y0 as u16 as u64) << 16 | (z.x1 as u16 as u64) << 32 | (z.y1 as u16 as u64) << 48;
        let fijo = |v: f32| redondo((v * ppp * SUB).clamp(-1e7, 1e7));
        for v in malla.indices.chunks_exact(3) {
            let mut v = [v[0], v[1], v[2]];
            let mut p = v.map(|k| {
                let q = malla.vertices[k as usize].pos;
                (fijo(q.x), fijo(q.y))
            });
            let area = cruz(p[0], p[1], p[2]);
            if area == 0 {
                continue;
            }
            if area < 0 {
                v.swap(1, 2);
                p.swap(1, 2);
            }
            // Solo cuentan los píxeles cuyo centro cae dentro.
            let (xs, ys) = (p.map(|q| q.0), p.map(|q| q.1));
            let min = |v: [i32; 3]| v[0].min(v[1]).min(v[2]);
            let max = |v: [i32; 3]| v[0].max(v[1]).max(v[2]);
            let z = Zona {
                x0: (min(xs) + 127) >> 8,
                y0: (min(ys) + 127) >> 8,
                x1: ((max(xs) - 128) >> 8) + 1,
                y1: ((max(ys) - 128) >> 8) + 1,
            }
            .corta(corte)
            .corta(self.zona);
            if z.vacia() {
                continue;
            }
            let h = v.iter().fold(base, |h, k| resumen_vertice(h, &malla.vertices[*k as usize]));
            let nr = self.tris.len() as u32;
            let mut sirve = false;
            por_cuadros(z, &p, |cx, cy| {
                let q = (cy * cw + cx) as usize;
                if !self.dudosos[q] {
                    return;
                }
                sirve = true;
                // Del recorte solo importa lo que quita en este cuadro: al ensancharse, los de dentro siguen igual.
                let todo = Zona { x0: cx * LADO, y0: cy * LADO, x1: (cx + 1) * LADO, y1: (cy + 1) * LADO };
                let queda = corte.corta(todo);
                let h = if queda == todo { h } else { mezcla(h, junta(queda)) };
                self.ahora[q] = mezcla(self.ahora[q], h);
                self.pares.push((q as u32, nr));
            });
            if sirve {
                self.tris.push(Tri { malla: i, v, p });
            }
        }
    }

    /// Lo pintado ya no vale: la próxima vez se hace entero.
    pub fn olvidar(&mut self) {
        self.antes.clear();
    }
}

/// Recorre los cuadros por los que pasa un triángulo que cabe en `z`.
fn por_cuadros(z: Zona, p: &[(i32, i32); 3], mut f: impl FnMut(i32, i32)) {
    let (c0, c1) = (z.x0 / LADO, (z.x1 - 1) / LADO);
    let (f0, f1) = (z.y0 / LADO, (z.y1 - 1) / LADO);
    for cy in f0..=f1 {
        let (mut a, mut b) = (c0, c1);
        if c0 != c1 || f0 != f1 {
            // De cada fila de cuadros, solo los que quedan del lado de dentro de las tres aristas.
            let (y0, y1) = ((cy * LADO * 256) as i64, ((cy + 1) * LADO * 256) as i64);
            let lado = (LADO * 256) as i64;
            for e in 0..3 {
                let (g, h) = (p[e], p[(e + 1) % 3]);
                let (dx, dy) = ((h.0 - g.0) as i64, (h.1 - g.1) as i64);
                let k = dx * (if dx > 0 { y1 } else { y0 } - g.1 as i64) + dy * g.0 as i64;
                // Dentro si k - dy·x >= 0 en el lado más favorable del cuadro.
                if dy > 0 {
                    b = b.min(k.div_euclid(dy * lado).clamp(-1, i32::MAX as i64) as i32);
                } else if dy < 0 {
                    a = a.max((-(k.div_euclid(-dy * lado)) - 1).clamp(0, i32::MAX as i64) as i32);
                } else if k < 0 {
                    b = a - 1;
                }
            }
        }
        (a..=b).for_each(|cx| f(cx, cy));
    }
}

fn tapa(tri: &Tri, z: Zona, m: &[ClippedPrimitive], ppp: f32, (w, h): (i32, i32), t: &Texturas) -> bool {
    // Hacia dentro, las cuatro esquinas del cuadro.
    let (x0, y0, x1, y1) = (z.x0 * 256, z.y0 * 256, z.x1 * 256, z.y1 * 256);
    let dentro = (0..3).all(|e| {
        let (a, b) = (tri.p[e], tri.p[(e + 1) % 3]);
        cruz(a, b, (if b.1 > a.1 { x1 } else { x0 }, if b.0 > a.0 { y0 } else { y1 })) > 0
    });
    if !dentro {
        return false;
    }
    let c = &m[tri.malla as usize];
    let Primitive::Mesh(malla) = &c.primitive else { return false };
    let v = tri.v.map(|k| &malla.vertices[k as usize]);
    let tex = &t.t[&malla.texture_id];
    let liso = v[0].uv == v[1].uv && v[0].uv == v[2].uv && tex.punto(v[0].uv.x as i32, v[0].uv.y as i32) >> 24 == 255;
    v.iter().all(|v| v.color.a() == 255) && (tex.opaca || liso) && z.corta(recorte(c, ppp, w, h)) == z
}

fn recorte(c: &ClippedPrimitive, ppp: f32, w: i32, h: i32) -> Zona {
    let r = c.clip_rect;
    let q = |v: f32| (v * ppp).round().clamp(-1e6, 1e6) as i32;
    Zona { x0: q(r.min.x), y0: q(r.min.y), x1: q(r.max.x), y1: q(r.max.y) }.corta(Zona { x0: 0, y0: 0, x1: w, y1: h })
}

/// Grano que rompe los escalones de los degradados, igual que hace egui.
fn grano() -> &'static [f32; 4096] {
    static G: std::sync::OnceLock<Box<[f32; 4096]>> = std::sync::OnceLock::new();
    G.get_or_init(|| {
        let mut g = Box::new([0.0; 4096]);
        for (i, v) in g.iter_mut().enumerate() {
            let (x, y) = ((i % 64) as f32 + 0.5, (i / 64) as f32 + 0.5);
            let f = (0.06711056 * x + 0.00583715 * y).fract();
            *v = ((52.982_918 * f).fract() - 0.5) * 0.95;
        }
        g
    })
}

/// `c` por `k`/255, canal a canal.
#[inline(always)]
fn por(c: u32, k: u32) -> u32 {
    let m = |v: u32| {
        let v = v * k + 0x0080_0080;
        ((v + ((v >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff
    };
    m(c & 0x00ff_00ff) | m((c >> 8) & 0x00ff_00ff) << 8
}

/// Suma sin pasarse de 255 en ningún canal.
#[inline(always)]
fn suma(a: u32, b: u32) -> u32 {
    // SAFETY: SSE2 está en todos los procesadores de 64 bits.
    unsafe { _mm_cvtsi128_si32(_mm_adds_epu8(_mm_cvtsi32_si128(a as i32), _mm_cvtsi32_si128(b as i32))) as u32 }
}

#[inline(always)]
fn sobre(d: &mut u32, c: u32) {
    *d = suma(c, por(*d, 255 - (c >> 24)));
}

/// El mismo color encima de toda una fila, de cuatro en cuatro píxeles.
fn liso_sobre(fila: &mut [u32], c: u32) {
    let mut cuatro = fila.chunks_exact_mut(4);
    // SAFETY: SSE2 está en todos los procesadores de 64 bits, y cada trozo mide justo 16 bytes.
    unsafe {
        let (z, medio) = (_mm_setzero_si128(), _mm_set1_epi16(128));
        let (color, resto) = (_mm_set1_epi32(c as i32), _mm_set1_epi16(255 - (c >> 24) as i16));
        let por = |v: __m128i| {
            let v = _mm_add_epi16(_mm_mullo_epi16(v, resto), medio);
            _mm_srli_epi16::<8>(_mm_add_epi16(v, _mm_srli_epi16::<8>(v)))
        };
        for t in &mut cuatro {
            let p = t.as_mut_ptr() as *mut __m128i;
            let d = _mm_loadu_si128(p);
            let d = _mm_packus_epi16(por(_mm_unpacklo_epi8(d, z)), por(_mm_unpackhi_epi8(d, z)));
            _mm_storeu_si128(p, _mm_adds_epu8(color, d));
        }
    }
    cuatro.into_remainder().iter_mut().for_each(|d| sobre(d, c));
}

#[inline(always)]
unsafe fn abre(c: u32) -> __m128 {
    let z = _mm_setzero_si128();
    _mm_cvtepi32_ps(_mm_unpacklo_epi16(_mm_unpacklo_epi8(_mm_cvtsi32_si128(c as i32), z), z))
}

#[inline(always)]
unsafe fn cierra(c: __m128) -> u32 {
    let i = _mm_cvtps_epi32(c);
    let i = _mm_packs_epi32(i, i);
    _mm_cvtsi128_si32(_mm_packus_epi16(i, i)) as u32
}

/// Color de la textura en un sitio cualquiera, mezclando los cuatro puntos vecinos.
#[inline(always)]
unsafe fn muestra(t: &Textura, u: f32, v: f32) -> __m128 {
    if !t.suave {
        return abre(t.punto(suelo(u + 0.5), suelo(v + 0.5)));
    }
    let (x, y) = (suelo(u), suelo(v));
    let (fx, fy) = (_mm_set1_ps(u - x as f32), _mm_set1_ps(v - y as f32));
    let entre = |a: __m128, b: __m128, f: __m128| _mm_add_ps(a, _mm_mul_ps(_mm_sub_ps(b, a), f));
    let arriba = entre(abre(t.punto(x, y)), abre(t.punto(x + 1, y)), fx);
    let abajo = entre(abre(t.punto(x, y + 1)), abre(t.punto(x + 1, y + 1)), fx);
    entre(arriba, abajo, fy)
}

/// Dos puntos de la misma columna, mezclados según la altura.
#[inline(always)]
unsafe fn vertical(t: &Textura, x: i32, v: f32) -> __m128 {
    let y = suelo(v);
    let (a, b) = (abre(t.punto(x, y)), abre(t.punto(x, y + 1)));
    _mm_add_ps(a, _mm_mul_ps(_mm_sub_ps(b, a), _mm_set1_ps(v - y as f32)))
}

fn triangulo(px: &mut [u32], w: i32, z: Zona, t: &Tri, malla: &Mesh, tex: &Textura) {
    if z.vacia() {
        return;
    }
    let aristas: [(i64, i64, i64); 3] = std::array::from_fn(|e| {
        let (a, b) = (t.p[e], t.p[(e + 1) % 3]);
        let (dx, dy) = ((b.0 - a.0) as i64, (b.1 - a.1) as i64);
        // Las aristas de arriba y de la izquierda se quedan el píxel justo en medio; así no se pinta dos veces.
        let mio = dy < 0 || (dy == 0 && dx > 0);
        (dx, dy, dy * a.0 as i64 - dx * a.1 as i64 - !mio as i64)
    });
    // Qué trozo de una fila cae dentro.
    let tramo = |y: i32| {
        let py = (y * 256 + 128) as i64;
        let (mut x0, mut x1) = (z.x0 as i64, z.x1 as i64);
        for (dx, dy, c) in aristas {
            // Dentro si k - dy·(x·256 + 128) >= 0.
            let k = c + dx * py - dy * 128;
            if dy > 0 {
                x1 = x1.min(k.div_euclid(dy * 256) + 1);
            } else if dy < 0 {
                x0 = x0.max(-(k.div_euclid(-dy * 256)));
            } else if k < 0 {
                x1 = x0;
            }
        }
        (x0, x1)
    };
    // Muchos triángulos son tan finos que no llegan a ningún píxel.
    let Some(primera) = (z.y0..z.y1).find(|y| {
        let (x0, x1) = tramo(*y);
        x0 < x1
    }) else {
        return;
    };
    let v = t.v.map(|k| &malla.vertices[k as usize]);
    let f = t.p.map(|(x, y)| (x as f32 / SUB, y as f32 / SUB));
    let inv = 1.0 / ((f[1].0 - f[0].0) * (f[2].1 - f[0].1) - (f[1].1 - f[0].1) * (f[2].0 - f[0].0));
    // Valor en el vértice 0 y cuánto cambia por píxel a lo ancho y a lo alto.
    let plano = |a: [f32; 3]| {
        let (d1, d2) = (a[1] - a[0], a[2] - a[0]);
        let dx = (d1 * (f[2].1 - f[0].1) - d2 * (f[1].1 - f[0].1)) * inv;
        let dy = (d2 * (f[1].0 - f[0].0) - d1 * (f[2].0 - f[0].0)) * inv;
        (a[0], dx, dy)
    };
    let liso = v[0].color == v[1].color && v[0].color == v[2].color;
    let sin_dibujo = v[0].uv == v[1].uv && v[0].uv == v[2].uv;
    let (tw, th) = (tex.ancho as f32, tex.alto as f32);
    let u = plano(v.map(|v| v.uv.x * tw));
    let q = plano(v.map(|v| v.uv.y * th));
    let color = bgra(v[0].color);
    // Letras y dibujos colocados justo sobre los píxeles: se copian sin interpolar.
    let en = |p: (f32, f32, f32), x: f32, y: f32| p.0 + (x - f[0].0) * p.1 + (y - f[0].1) * p.2;
    let (ox, oy) = (en(u, 0.0, 0.0), en(q, 0.0, 0.0));
    let entero = |v: f32| (v - v.round()).abs() < 0.02;
    let justo = (u.1 - 1.0).abs() < 1e-3 && u.2.abs() < 1e-3 && q.1.abs() < 1e-3 && (q.2 - 1.0).abs() < 1e-3 && entero(ox) && entero(oy);
    let modo = match (liso, sin_dibujo) {
        (true, true) => 0,
        (true, false) if justo => 1,
        (_, true) => 2,
        _ => 3,
    };
    let fijo = match modo {
        0 | 2 => tex.punto(v[0].uv.x as i32, v[0].uv.y as i32),
        _ => u32::MAX,
    };
    // Color plano ya multiplicado por su textura.
    let plano_c = if modo == 0 {
        let (a, b) = (color.to_le_bytes(), fijo.to_le_bytes());
        u32::from_le_bytes(std::array::from_fn(|i| ((a[i] as u32 * b[i] as u32 + 127) / 255) as u8))
    } else {
        0
    };
    if modo == 0 && plano_c == 0 {
        return;
    }
    let canales = v.map(|v| bgra(v.color).to_le_bytes());
    let cp: [_; 4] = std::array::from_fn(|i| plano([canales[0][i] as f32, canales[1][i] as f32, canales[2][i] as f32]));
    let grano = grano();
    for y in primera..z.y1 {
        let (x0, x1) = tramo(y);
        if x0 >= x1 {
            continue;
        }
        let fila = &mut px[(y as i64 * w as i64 + x0) as usize..(y as i64 * w as i64 + x1) as usize];
        let (fx, fy) = (x0 as f32 + 0.5, y as f32 + 0.5);
        match modo {
            0 if plano_c >> 24 == 255 => fila.fill(plano_c),
            0 => liso_sobre(fila, plano_c),
            1 => {
                let (tx, ty) = (x0 as i32 + ox.round() as i32, y + oy.round() as i32);
                let blanco = color == u32::MAX;
                for (i, d) in fila.iter_mut().enumerate() {
                    let c = tex.punto(tx + i as i32, ty);
                    if c == 0 {
                        continue;
                    }
                    let c = match &tex.puntos {
                        _ if blanco => c,
                        Puntos::Letras(_) => por(color, c & 255),
                        // Teñir de gris (casi siempre es una transparencia) también es un solo factor.
                        Puntos::Color(_) if color == (color & 255) * 0x0101_0101 => por(c, color & 255),
                        Puntos::Color(_) => {
                            let (a, b) = (color.to_le_bytes(), c.to_le_bytes());
                            u32::from_le_bytes(std::array::from_fn(|i| ((a[i] as u32 * b[i] as u32 + 127) / 255) as u8))
                        }
                    };
                    sobre(d, c);
                }
            }
            // SAFETY: solo usa SSE2, presente en todos los procesadores de 64 bits, y valores ya comprobados.
            _ => unsafe {
                let c0 = cp.map(|p| en(p, fx, fy));
                let mut c = _mm_loadu_ps(c0.as_ptr());
                let dc = _mm_loadu_ps(cp.map(|p| p.1).as_ptr());
                let k = _mm_set1_ps(1.0 / 255.0);
                let (cero, tope) = (_mm_setzero_ps(), _mm_set1_ps(255.0));
                let tf = _mm_mul_ps(abre(fijo), k);
                let (mut tu, mut tv) = (en(u, fx, fy) - 0.5, en(q, fx, fy) - 0.5);
                let fg = ((y & 63) * 64) as usize;
                let recto = tex.suave && q.1 == 0.0;
                let (mut columna, mut izq, mut der) = (i32::MIN, cero, cero);
                for (i, d) in fila.iter_mut().enumerate() {
                    let base = _mm_min_ps(_mm_max_ps(c, cero), tope);
                    c = _mm_add_ps(c, dc);
                    let mut s = if modo == 2 {
                        _mm_mul_ps(base, tf)
                    } else {
                        let m = if recto {
                            // En una imagen sin girar, los píxeles seguidos caen casi siempre entre los mismos puntos.
                            let x = suelo(tu);
                            if x != columna {
                                columna = x;
                                izq = vertical(tex, columna, tv);
                                der = vertical(tex, columna + 1, tv);
                            }
                            _mm_add_ps(izq, _mm_mul_ps(_mm_sub_ps(der, izq), _mm_set1_ps(tu - x as f32)))
                        } else {
                            muestra(tex, tu, tv)
                        };
                        tu += u.1;
                        tv += q.1;
                        _mm_mul_ps(base, _mm_mul_ps(m, k))
                    };
                    if _mm_movemask_ps(_mm_cmpgt_ps(s, _mm_set1_ps(0.002))) == 0 {
                        continue;
                    }
                    let a = _mm_shuffle_ps::<0b11_11_11_11>(s, s);
                    // El grano va solo al color, no al alfa.
                    let g = *grano.get_unchecked(fg + ((x0 as usize + i) & 63));
                    s = _mm_add_ps(s, _mm_set_ps(0.0, g, g, g));
                    let resto = _mm_sub_ps(_mm_set1_ps(1.0), _mm_mul_ps(a, k));
                    *d = cierra(_mm_add_ps(s, _mm_mul_ps(abre(*d), resto)));
                }
            },
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use egui::{pos2, vec2, Color32, Rect};

    fn escena(ctx: &egui::Context, t: f32) -> egui::FullOutput {
        let e = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 150.0))),
            ..Default::default()
        };
        ctx.run(e, |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            let r = Rect::from_min_size(pos2(8.0, 8.0), vec2(180.0, 130.0));
            p.rect_filled(r, 12.0, Color32::from_rgba_unmultiplied(40, 90, 160, 180));
            p.circle_filled(pos2(40.0 + t, 60.5), 14.3, Color32::from_rgb(250, 120, 10));
            p.text(
                pos2(20.0, 90.0),
                egui::Align2::LEFT_TOP,
                "Añil 123",
                egui::FontId::proportional(18.0),
                Color32::WHITE,
            );
        })
    }

    fn pinta(l: &mut Lienzo, px: &mut [u32], ctx: &egui::Context, tex: &mut Texturas, t: f32) -> Zona {
        let s = escena(ctx, t);
        tex.poner(&s.textures_delta);
        let f = l.elegir(s.shapes, (200, 150), 1.0, 0, tex);
        l.pintar(px, &ctx.tessellate(f, 1.0), tex)
    }

    #[test]
    fn a_trozos_sale_igual_que_entero() {
        let (ctx, mut tex, mut l, mut px) = (egui::Context::default(), Texturas::default(), Lienzo::default(), vec![0; 30000]);
        pinta(&mut l, &mut px, &ctx, &mut tex, 0.0);
        assert!(pinta(&mut l, &mut px, &ctx, &mut tex, 0.0).vacia(), "sin cambios no se toca nada");
        let z = pinta(&mut l, &mut px, &ctx, &mut tex, 7.3);
        assert!(!z.vacia() && z.y1 <= 96, "solo la zona del círculo: {z:?}");
        let mut entero = vec![0; 30000];
        pinta(&mut Lienzo::default(), &mut entero, &ctx, &mut tex, 7.3);
        assert!(px == entero);
        let claros = px.iter().filter(|c| c.to_le_bytes().iter().all(|v| *v > 200)).count();
        assert!(claros > 100, "se ven las letras: {claros}");
    }

    #[test]
    fn cada_pixel_se_pinta_una_sola_vez() {
        // Un abanico alrededor de un punto: si dos triángulos se pisaran o dejaran hueco, se notaría.
        let mut m = Mesh::default();
        let c = Color32::from_rgba_premultiplied(100, 100, 100, 100);
        m.colored_vertex(pos2(50.3, 50.7), c);
        for i in 0..24 {
            let a = i as f32 / 24.0 * std::f32::consts::TAU;
            m.colored_vertex(pos2(50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin()), c);
        }
        (0..24).for_each(|i| m.add_triangle(0, i + 1, (i + 1) % 24 + 1));
        let mut tex = Texturas::default();
        let img = egui::ColorImage::new([1, 1], Color32::WHITE);
        tex.poner_una(TextureId::default(), &ImageDelta::full(img, egui::TextureOptions::LINEAR));
        let mut px = vec![0u32; 10000];
        let clip = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let mut l = Lienzo::default();
        l.elegir(vec![], (100, 100), 1.0, 0, &tex);
        l.pintar(
            &mut px,
            &[ClippedPrimitive { clip_rect: clip, primitive: Primitive::Mesh(m) }],
            &tex,
        );
        for (i, v) in px.iter().enumerate() {
            let d = ((i % 100) as f32 + 0.5 - 50.0).hypot((i / 100) as f32 + 0.5 - 50.0);
            assert!(
                if d < 39.0 {
                    *v == 0x6464_6464
                } else if d > 41.0 {
                    *v == 0
                } else {
                    *v == 0 || *v == 0x6464_6464
                },
                "{i}: {v:x}"
            );
        }
    }

    /// Cuánto tarda un panel como los de verdad: `cargo test --release -p eframe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn velocidad() {
        let ctx = egui::Context::default();
        let (mut tex, mut l, mut px) = (Texturas::default(), Lienzo::default(), vec![0; 480 * 580]);
        let img = egui::ColorImage::new([96, 96], Color32::from_rgb(90, 60, 120));
        let foto = ctx.load_texture("f", img, egui::TextureOptions::LINEAR);
        let mut suma = [0.0f64; 2];
        let mut formas = (0, 0, 0);
        for n in 0..400 {
            let e = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(480.0, 580.0))),
                ..Default::default()
            };
            let s = ctx.run(e, |ctx| {
                let p = ctx.layer_painter(egui::LayerId::background());
                let r = Rect::from_min_size(pos2(16.0, 16.0), vec2(448.0, 548.0));
                let rad = egui::CornerRadius::same(18);
                p.add(
                    egui::Shadow {
                        offset: [0, 3],
                        blur: 14,
                        spread: 0,
                        color: Color32::from_black_alpha(120),
                    }
                    .as_shape(r, rad),
                );
                p.rect_filled(r, rad, Color32::from_rgb(20, 22, 28));
                p.add(
                    egui::epaint::RectShape::filled(r, rad, Color32::WHITE)
                        .with_texture(foto.id(), Rect::from_min_size(pos2(0.1, 0.1), vec2(0.8, 0.8))),
                );
                p.rect_filled(r, rad, Color32::from_black_alpha(132));
                for k in 0..7 {
                    p.text(
                        pos2(40.0, 120.0 + 36.0 * k as f32),
                        egui::Align2::LEFT_TOP,
                        "Una línea de texto cualquiera",
                        egui::FontId::proportional(24.0),
                        Color32::from_white_alpha(90),
                    );
                }
                p.with_clip_rect(Rect::from_min_size(pos2(40.0, 190.0), vec2(n as f32 * 0.8, 40.0)))
                    .rect_filled(
                        Rect::from_min_size(pos2(40.0, 190.0), vec2(320.0, 30.0)),
                        0.0,
                        Color32::from_white_alpha(60),
                    );
            });
            tex.poner(&s.textures_delta);
            let t = std::time::Instant::now();
            let f = l.elegir(s.shapes, (480, 580), 1.0, 0, &tex);
            let k = f.len();
            let m = ctx.tessellate(f, 1.0);
            let uno = t.elapsed();
            l.pintar(&mut px, &m, &tex);
            formas = (k, l.formas.len(), l.tris.len());
            if n >= 100 {
                suma[0] += uno.as_secs_f64() * 1e6 / 300.0;
                suma[1] += (t.elapsed() - uno).as_secs_f64() * 1e6 / 300.0;
            }
        }
        println!(
            "{:.0} us eligiendo y {:.0} us pintando; formas usadas, formas y triángulos: {formas:?}",
            suma[0], suma[1]
        );
    }
}
