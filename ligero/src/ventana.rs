//! Ventanas, ratón, teclado y cuándo toca volver a dibujar.

use crate::pintor::{Lienzo, Texturas, Zona};
use crate::{App, AppCreator, CreationContext, Frame, NativeOptions, Result};
use egui::ahash::HashSet;
use egui::{ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, ViewportIdMap, ViewportIdPair, ViewportInfo, ViewportOutput};
use egui_winit::ActionRequested;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::platform::windows::{IconExtWindows, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

/// Entre un dibujo y el siguiente: como mucho, 60 por segundo.
const RITMO: Duration = Duration::from_millis(16);

enum Aviso {
    Dibujar { id: ViewportId, cuando: Instant, pase: u64 },
    Accesibilidad(egui_winit::accesskit_winit::Event),
}

impl From<egui_winit::accesskit_winit::Event> for Aviso {
    fn from(e: egui_winit::accesskit_winit::Event) -> Self {
        Aviso::Accesibilidad(e)
    }
}

/// Al arrancar se usa y se suelta mucha memoria; esto le pide a Windows que recoja la que ya sobra.
fn recoger() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: versión 1, sin opciones.
    let i = [1u32, 0];
    // SAFETY: solo lee esa estructura, y afecta a memoria libre.
    unsafe {
        let _ = HeapSetInformation(None, HeapOptimizeResources, Some(i.as_ptr() as *const _), size_of_val(&i));
    }
}

/// La memoria donde se pinta una ventana antes de pasarla a la pantalla.
struct Papel {
    hwnd: HWND,
    dc: HDC,
    mapa: HBITMAP,
    puntos: *mut u32,
    tam: (i32, i32),
    lienzo: Lienzo,
    visto: bool,
    /// Qué parte de la ventana se ve (la barra recorta la suya), y otra para comparar.
    recorte: (bool, HRGN),
    otro: HRGN,
    /// Cuándo se pasó entera por última vez.
    entera: Instant,
}

impl Papel {
    fn nuevo(w: &Window) -> Option<Self> {
        let RawWindowHandle::Win32(h) = w.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: crea un contexto de memoria propio; se suelta en `drop`.
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then(|| Self {
            hwnd: HWND(h.hwnd.get() as *mut _),
            dc,
            mapa: HBITMAP::default(),
            puntos: std::ptr::null_mut(),
            tam: (0, 0),
            lienzo: Lienzo::default(),
            visto: false,
            // SAFETY: dos zonas vacías propias; se sueltan en `drop`.
            recorte: (false, unsafe { CreateRectRgn(0, 0, 0, 0) }),
            otro: unsafe { CreateRectRgn(0, 0, 0, 0) },
            entera: Instant::now(),
        })
    }

    fn medida(&mut self, (w, h): (i32, i32)) -> bool {
        if self.tam == (w, h) {
            return !self.puntos.is_null();
        }
        let cab = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut p = std::ptr::null_mut();
        // SAFETY: el mapa nuevo sustituye al anterior en el contexto antes de borrarlo.
        unsafe {
            let Ok(m) = CreateDIBSection(
                None,
                &BITMAPINFO { bmiHeader: cab, ..Default::default() },
                DIB_RGB_COLORS,
                &mut p,
                None,
                0,
            ) else {
                return false;
            };
            SelectObject(self.dc, m.into());
            if !self.mapa.is_invalid() {
                let _ = DeleteObject(self.mapa.into());
            }
            self.mapa = m;
        }
        self.puntos = p as *mut u32;
        self.tam = (w, h);
        self.lienzo.olvidar();
        true
    }

    /// Si ha cambiado la parte de la ventana que se ve. Windows no guarda lo que se pinta fuera de ella: lo que se
    /// acaba de destapar enseña restos hasta que se le pasa de nuevo.
    fn destapada(&mut self) -> bool {
        // SAFETY: copia el recorte de la ventana propia en una zona propia.
        unsafe {
            let hay = GetWindowRgn(self.hwnd, self.otro) != RGN_ERROR;
            let igual = hay == self.recorte.0 && (!hay || EqualRgn(self.otro, self.recorte.1).as_bool());
            if !igual {
                std::mem::swap(&mut self.otro, &mut self.recorte.1);
                self.recorte.0 = hay;
            }
            !igual
        }
    }

    fn pintar(
        &mut self,
        tam: (i32, i32),
        ppp: f32,
        fondo: [f32; 4],
        ctx: &egui::Context,
        formas: Vec<egui::epaint::ClippedShape>,
        t: &Texturas,
    ) {
        if tam.0 <= 0 || tam.1 <= 0 {
            return;
        }
        let nuevo = self.tam != tam;
        if !self.medida(tam) {
            return;
        }
        let [r, g, b, a] = fondo.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        // SAFETY: `puntos` apunta al mapa de ancho × alto recién comprobado, que nadie más toca.
        let px = unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.puntos, (tam.0 * tam.1) as usize)
        };
        let formas = self.lienzo.elegir(formas, tam, ppp, u32::from_le_bytes([b, g, r, a]), t);
        let mallas = if formas.is_empty() { vec![] } else { ctx.tessellate(formas, ppp) };
        let mut z = self.lienzo.pintar(px, &mallas, t);
        // SAFETY: solo consultas y una copia a la ventana propia.
        unsafe {
            // Windows pudo tirar lo que había (al esconderla, por ejemplo): entonces se le da todo otra vez.
            let visto = IsWindowVisible(self.hwnd).as_bool();
            let pide = GetUpdateRect(self.hwnd, None, false).as_bool();
            let destapada = self.destapada();
            if nuevo || pide || destapada || visto != self.visto || self.entera.elapsed() > Duration::from_secs(1) {
                self.entera = Instant::now();
                z = Zona { x0: 0, y0: 0, x1: tam.0, y1: tam.1 };
            }
            self.visto = visto;
            if z.vacia() {
                return;
            }
            let dc = GetDC(Some(self.hwnd));
            let _ = BitBlt(dc, z.x0, z.y0, z.x1 - z.x0, z.y1 - z.y0, Some(self.dc), z.x0, z.y0, SRCCOPY);
            ReleaseDC(Some(self.hwnd), dc);
        }
    }
}

impl Drop for Papel {
    fn drop(&mut self) {
        // SAFETY: se sueltan solo los objetos creados aquí; el contexto primero, que es quien usa el mapa.
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.mapa.is_invalid() {
                let _ = DeleteObject(self.mapa.into());
            }
            let _ = DeleteObject(self.recorte.1.into());
            let _ = DeleteObject(self.otro.into());
        }
    }
}

struct Vista {
    ids: ViewportIdPair,
    clase: ViewportClass,
    builder: ViewportBuilder,
    pendientes: Vec<ViewportCommand>,
    info: ViewportInfo,
    acciones: HashSet<ActionRequested>,
    // El papel se suelta antes que su ventana.
    papel: Option<Papel>,
    entrada: Option<egui_winit::State>,
    ventana: Option<Rc<Window>>,
}

struct Ventanas {
    ctx: egui::Context,
    vistas: ViewportIdMap<Vista>,
    de: HashMap<WindowId, ViewportId>,
    texturas: Texturas,
    inicio: Instant,
}

impl Ventanas {
    fn apuntar(&mut self, ids: ViewportIdPair, clase: ViewportClass, mut builder: ViewportBuilder) {
        if builder.icon.is_none() {
            builder.icon = self.vistas.get(&ids.parent).and_then(|v| v.builder.icon.clone());
        }
        if let Some(v) = self.vistas.get_mut(&ids.this) {
            v.ids.parent = ids.parent;
            v.clase = clase;
            let (mut cambios, rehacer) = v.builder.patch(builder);
            if rehacer {
                (v.papel, v.entrada, v.ventana) = (None, None, None);
            }
            v.pendientes.append(&mut cambios);
            return;
        }
        self.vistas.insert(
            ids.this,
            Vista {
                ids,
                clase,
                builder,
                pendientes: vec![],
                info: Default::default(),
                acciones: Default::default(),
                papel: None,
                entrada: None,
                ventana: None,
            },
        );
    }

    fn crear(&mut self, id: ViewportId, el: &ActiveEventLoop) -> Result {
        let Some(v) = self.vistas.get_mut(&id) else { return Ok(()) };
        if v.ventana.is_some() {
            return Ok(());
        }
        let w = egui_winit::create_window(&self.ctx, el, &v.builder)?;
        egui_winit::update_viewport_info(&mut v.info, &self.ctx, &w, true);
        // Sin icono propio, el del programa.
        let icono = match v.builder.icon.as_deref() {
            Some(i) if !i.rgba.is_empty() => Icon::from_rgba(i.rgba.clone(), i.width, i.height).ok(),
            _ => Icon::from_resource(1, None).ok(),
        };
        if icono.is_some() {
            w.set_window_icon(icono.clone());
            w.set_taskbar_icon(icono);
        }
        v.papel = Some(Papel::nuevo(&w).ok_or("no se pudo preparar la ventana")?);
        let escala = Some(w.scale_factor() as f32);
        // Un tope de 2048 deja la hoja de letras en medio mega; con 8192 ocupaba ocho.
        v.entrada = Some(egui_winit::State::new(
            self.ctx.clone(),
            id,
            el,
            escala,
            el.system_theme(),
            Some(2048),
        ));
        self.de.insert(w.id(), id);
        v.ventana = Some(Rc::new(w));
        Ok(())
    }

    fn tomar_entrada(&mut self, id: ViewportId) -> Option<egui::RawInput> {
        let v = self.vistas.get_mut(&id)?;
        let (w, e) = (v.ventana.as_ref()?, v.entrada.as_mut()?);
        egui_winit::update_viewport_info(&mut v.info, &self.ctx, w, false);
        let mut r = e.take_egui_input(w);
        r.time = Some(self.inicio.elapsed().as_secs_f64());
        r.viewports = self.vistas.iter().map(|(id, v)| (*id, v.info.clone())).collect();
        Some(r)
    }

    /// Lo que egui devuelve, a la pantalla.
    fn sacar(&mut self, id: ViewportId, fondo: [f32; 4], s: egui::FullOutput, el: &ActiveEventLoop) {
        self.texturas.poner(&s.textures_delta);
        let mut primera = false;
        if let Some(v) = self.vistas.get_mut(&id) {
            v.info.events.clear();
            if let (Some(w), Some(e), Some(p)) = (&v.ventana, &mut v.entrada, &mut v.papel) {
                let t = w.inner_size();
                p.pintar(
                    (t.width as i32, t.height as i32),
                    s.pixels_per_point,
                    fondo,
                    &self.ctx,
                    s.shapes,
                    &self.texturas,
                );
                e.handle_platform_output(w, s.platform_output);
                for a in v.acciones.drain() {
                    let evento = match a {
                        ActionRequested::Cut => egui::Event::Cut,
                        ActionRequested::Copy => egui::Event::Copy,
                        ActionRequested::Paste => match e.clipboard_text() {
                            Some(t) if !t.is_empty() => egui::Event::Paste(t.replace("\r\n", "\n")),
                            _ => continue,
                        },
                        ActionRequested::Screenshot(_) => continue,
                    };
                    e.egui_input_mut().events.push(evento);
                }
                primera = id == ViewportId::ROOT;
            }
        }
        self.texturas.quitar(&s.textures_delta);
        if primera {
            PRIMERA.with(|p| {
                if !p.replace(true) {
                    if let Some(w) = self.vistas.get(&id).and_then(|v| v.ventana.as_ref()) {
                        w.set_visible(true);
                    }
                }
            });
        }
        self.ordenes(s.viewport_output, el);
    }

    fn ordenes(&mut self, salida: ViewportIdMap<ViewportOutput>, el: &ActiveEventLoop) {
        let vivas: HashSet<ViewportId> = salida.keys().copied().collect();
        for (id, mut o) in salida {
            self.apuntar(ViewportIdPair::from_self_and_parent(id, o.parent), o.class, o.builder);
            let ctx = self.ctx.clone();
            if let Some(v) = self.vistas.get_mut(&id) {
                v.pendientes.append(&mut o.commands);
                if let Some(w) = &v.ventana {
                    egui_winit::process_viewport_commands(&ctx, &mut v.info, std::mem::take(&mut v.pendientes), w, &mut v.acciones);
                }
            }
            let _ = self.crear(id, el);
        }
        self.vistas.retain(|id, _| vivas.contains(id));
        self.de.retain(|_, id| vivas.contains(id));
    }
}

thread_local! {
    static BUCLE: Cell<Option<*const ActiveEventLoop>> = const { Cell::new(None) };
    static PRIMERA: Cell<bool> = const { Cell::new(false) };
    static AVISOS: RefCell<Option<EventLoop<Aviso>>> = const { RefCell::new(None) };
}

/// Deja a mano el bucle de Windows mientras corre `f`: hace falta para abrir ventanas desde dentro de otra.
fn con_bucle<R>(el: &ActiveEventLoop, f: impl FnOnce() -> R) -> R {
    struct Suelta;
    impl Drop for Suelta {
        fn drop(&mut self) {
            BUCLE.set(None);
        }
    }
    BUCLE.set(Some(el));
    let _s = Suelta;
    f()
}

/// Dibuja una ventana secundaria en el momento en que la principal la pide.
fn secundaria(ctx: &egui::Context, vs: &RefCell<Ventanas>, v: egui::ImmediateViewport<'_>) {
    let egui::ImmediateViewport { ids, builder, mut viewport_ui_cb } = v;
    let Some(el) = BUCLE.get() else { return };
    // SAFETY: `con_bucle` lo pone y lo quita alrededor de un préstamo que sigue vivo.
    let el = unsafe { &*el };
    let entrada = {
        let mut vs = vs.borrow_mut();
        vs.apuntar(ids, ViewportClass::Immediate, builder);
        if vs.crear(ids.this, el).is_err() {
            return;
        }
        vs.tomar_entrada(ids.this)
    };
    let Some(entrada) = entrada else { return };
    // Aquí dentro puede abrirse otra más: no se puede tener nada prestado.
    let s = ctx.run(entrada, |ctx| viewport_ui_cb(ctx));
    vs.borrow_mut().sacar(ids.this, [0.0; 4], s, el);
}

struct Corredor<'a> {
    opciones: NativeOptions,
    crear: Option<AppCreator<'a>>,
    app: Option<Box<dyn 'a + App>>,
    vs: Option<Rc<RefCell<Ventanas>>>,
    avisos: winit::event_loop::EventLoopProxy<Aviso>,
    proximas: HashMap<WindowId, Instant>,
    pintado: Instant,
    recogida: Instant,
    fin: Result,
}

impl Corredor<'_> {
    fn arrancar(&mut self, el: &ActiveEventLoop) -> Result {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut b = std::mem::take(&mut self.opciones.viewport);
        if let (true, Some(m)) = (self.opciones.centered, el.primary_monitor()) {
            let (t, k) = (
                m.size().to_logical::<f32>(m.scale_factor()),
                b.inner_size.unwrap_or(egui::vec2(800.0, 600.0)),
            );
            b = b.with_position([(t.width - k.x) / 2.0, (t.height - k.y) / 2.0]);
        }
        let mut vs = Ventanas {
            ctx: ctx.clone(),
            vistas: Default::default(),
            de: Default::default(),
            texturas: Default::default(),
            inicio: Instant::now(),
        };
        // Se enseña después de pintarla la primera vez, para que no asome vacía.
        vs.apuntar(ViewportIdPair::ROOT, ViewportClass::Root, b.with_visible(false));
        vs.crear(ViewportId::ROOT, el)?;
        let raiz = vs.vistas.get_mut(&ViewportId::ROOT).ok_or("falta la ventana")?;
        if let (Some(w), Some(e)) = (&raiz.ventana, &mut raiz.entrada) {
            e.init_accesskit(w, self.avisos.clone());
        }
        let avisos = std::sync::Mutex::new(self.avisos.clone());
        ctx.set_request_repaint_callback(move |i| {
            let a = Aviso::Dibujar {
                id: i.viewport_id,
                cuando: Instant::now() + i.delay,
                pase: i.current_cumulative_pass_nr,
            };
            let _ = avisos.lock().unwrap_or_else(|e| e.into_inner()).send_event(a);
        });
        let crear = self.crear.take().ok_or("ya estaba en marcha")?;
        self.app = Some(crear(&CreationContext { egui_ctx: ctx })?);
        let vs = Rc::new(RefCell::new(vs));
        let debil = Rc::downgrade(&vs);
        egui::Context::set_immediate_viewport_renderer(move |ctx, v| {
            if let Some(vs) = debil.upgrade() {
                secundaria(ctx, &vs, v);
            }
        });
        self.vs = Some(vs);
        Ok(())
    }

    fn cuando(&mut self, w: WindowId, t: Instant) {
        self.proximas.entry(w).and_modify(|v| *v = (*v).min(t)).or_insert(t);
    }

    /// Dibuja una ventana. Dice si el programa tiene que cerrarse.
    fn dibujar(&mut self, el: &ActiveEventLoop, w: WindowId) -> bool {
        let (Some(vs), Some(app)) = (self.vs.clone(), self.app.as_mut()) else {
            return false;
        };
        let (ctx, entrada) = {
            let mut vs = vs.borrow_mut();
            let Some(&id) = vs.de.get(&w) else { return false };
            if id != ViewportId::ROOT {
                // Las secundarias las dibuja su ventana madre.
                let madre = vs.vistas.get(&id).map(|v| v.ids.parent);
                let madre = madre
                    .and_then(|m| vs.vistas.get(&m))
                    .and_then(|v| v.ventana.as_ref())
                    .map(|w| w.id());
                drop(vs);
                if let Some(m) = madre {
                    self.cuando(m, Instant::now());
                }
                return false;
            }
            let Some(e) = vs.tomar_entrada(id) else { return false };
            (vs.ctx.clone(), e)
        };
        self.pintado = Instant::now();
        let cerrar = entrada.viewport().close_requested();
        let fondo = app.clear_color(&ctx.style().visuals);
        let s = ctx.run(entrada, |ctx| app.update(ctx, &mut Frame(())));
        let cancela = s
            .viewport_output
            .get(&ViewportId::ROOT)
            .is_some_and(|o| o.commands.contains(&ViewportCommand::CancelClose));
        vs.borrow_mut().sacar(ViewportId::ROOT, fondo, s, el);
        if Instant::now() > self.recogida {
            self.recogida = Instant::now() + Duration::from_secs(300);
            recoger();
        }
        cerrar && !cancela
    }

    /// Hace los dibujos que ya tocan y duerme hasta el siguiente.
    fn programar(&mut self, el: &ActiveEventLoop) {
        let ya = Instant::now();
        let tocan: Vec<WindowId> = self.proximas.iter().filter(|(_, t)| **t <= ya).map(|(w, _)| *w).collect();
        for w in tocan {
            self.proximas.remove(&w);
            if self.dibujar(el, w) {
                el.exit();
            }
        }
        el.set_control_flow(match self.proximas.values().min() {
            Some(t) => ControlFlow::WaitUntil(*t),
            None => ControlFlow::Wait,
        });
    }

    fn evento(&mut self, el: &ActiveEventLoop, w: WindowId, e: WindowEvent) {
        if matches!(e, WindowEvent::RedrawRequested) {
            if self.dibujar(el, w) {
                el.exit();
            }
            return;
        }
        let Some(vs) = self.vs.clone() else { return };
        let mut vs = vs.borrow_mut();
        let Some(&id) = vs.de.get(&w) else { return };
        let ctx = vs.ctx.clone();
        let mut ahora = false;
        match &e {
            WindowEvent::Resized(t) => ahora = t.width > 0 && t.height > 0,
            WindowEvent::CloseRequested => {
                if let Some(v) = vs.vistas.get_mut(&id) {
                    v.info.events.push(egui::ViewportEvent::Close);
                    ctx.request_repaint_of(id);
                    ctx.request_repaint_of(v.ids.parent);
                }
            }
            WindowEvent::Destroyed => {
                if id == ViewportId::ROOT {
                    el.exit();
                }
                return;
            }
            _ => {}
        }
        let Some(v) = vs.vistas.get_mut(&id) else { return };
        let (Some(vent), Some(ent)) = (&v.ventana, &mut v.entrada) else {
            return;
        };
        let repinta = ent.on_window_event(vent, &e).repaint;
        drop(vs);
        if repinta && ahora && id == ViewportId::ROOT {
            // Al cambiar de tamaño se pinta en el acto; si no, parpadea.
            if self.dibujar(el, w) {
                el.exit();
            }
        } else if repinta {
            self.cuando(w, self.pintado + RITMO);
        }
    }
}

impl ApplicationHandler<Aviso> for Corredor<'_> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        // Sin esto winit pide las teclas y el ratón «en crudo», que aquí no hacen falta. Y con ellas pedidas, si una de
        // estas ventanas tiene el foco, Windows abre su menú Inicio aunque la barra haya parado la tecla.
        el.listen_device_events(winit::event_loop::DeviceEvents::Never);
        con_bucle(el, || {
            if self.vs.is_none() {
                if let Err(e) = self.arrancar(el) {
                    self.fin = Err(e);
                    return el.exit();
                }
            }
            // La ventana aún está escondida y Windows no la mandaría dibujar.
            let raiz = self
                .vs
                .as_ref()
                .and_then(|v| v.borrow().vistas.get(&ViewportId::ROOT)?.ventana.as_ref().map(|w| w.id()));
            if raiz.is_some_and(|w| self.dibujar(el, w)) {
                el.exit();
            }
            self.programar(el);
        });
    }

    fn new_events(&mut self, el: &ActiveEventLoop, _: StartCause) {
        con_bucle(el, || self.programar(el));
    }

    fn user_event(&mut self, el: &ActiveEventLoop, a: Aviso) {
        con_bucle(el, || {
            let Some(vs) = self.vs.clone() else { return };
            match a {
                Aviso::Dibujar { id, cuando, pase } => {
                    let vs = vs.borrow();
                    let va = vs.ctx.cumulative_pass_nr_for(id);
                    let w = vs.vistas.get(&id).and_then(|v| v.ventana.as_ref()).map(|w| w.id());
                    drop(vs);
                    if let (true, Some(w)) = (va == pase || va == pase + 1, w) {
                        self.cuando(w, cuando.max(self.pintado + RITMO));
                    }
                }
                Aviso::Accesibilidad(e) => {
                    use egui_winit::accesskit_winit::WindowEvent as A;
                    let mut vs = vs.borrow_mut();
                    let ctx = vs.ctx.clone();
                    let Some(&id) = vs.de.get(&e.window_id) else { return };
                    let Some(ent) = vs.vistas.get_mut(&id).and_then(|v| v.entrada.as_mut()) else {
                        return;
                    };
                    match e.window_event {
                        A::InitialTreeRequested => ctx.enable_accesskit(),
                        A::ActionRequested(r) => ent.on_accesskit_action_request(r),
                        A::AccessibilityDeactivated => return ctx.disable_accesskit(),
                    }
                    ctx.request_repaint_of(id);
                }
            }
            self.programar(el);
        });
    }

    fn window_event(&mut self, el: &ActiveEventLoop, w: WindowId, e: WindowEvent) {
        con_bucle(el, || {
            self.evento(el, w, e);
            self.programar(el);
        });
    }
}

pub fn correr(opciones: NativeOptions, crear: AppCreator<'_>) -> Result {
    AVISOS.with(|a| {
        // winit solo deja crear un bucle por programa: si se abre otra ventana después, se reaprovecha.
        let mut a = a.borrow_mut();
        let bucle = match &mut *a {
            Some(b) => b,
            n => n.insert(EventLoop::with_user_event().build()?),
        };
        PRIMERA.set(false);
        let mut c = Corredor {
            opciones,
            crear: Some(crear),
            app: None,
            vs: None,
            avisos: bucle.create_proxy(),
            proximas: HashMap::new(),
            pintado: Instant::now() - RITMO,
            recogida: Instant::now() + Duration::from_secs(8),
            fin: Ok(()),
        };
        bucle.run_app_on_demand(&mut c)?;
        c.fin
    })
}
