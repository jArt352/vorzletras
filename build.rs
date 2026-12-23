fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/vorzletras.ico"); // recurso 1: también es el icono junto al reloj
        r.set("FileDescription", "VorzLetras");
        r.set("ProductName", "VorzLetras");
        r.compile().expect("no se pudo incrustar el icono");
    }
}
