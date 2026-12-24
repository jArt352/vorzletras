# VorzLetras

Un reproductor flotante para Windows con la letra en modo karaoke, compatible con Spotify.

- La letra avanza con la canción. Haz clic en una línea para saltar a ella.
- Se arrastra, se agranda desde los bordes y se queda pegado a los de la pantalla.
- Se esconde mientras usas Spotify o hay algo a pantalla completa, y vuelve solo.
- Si la letra es de otra versión de la canción, no la muestra.
- Tiene un icono junto al reloj para mostrarlo, esconderlo o cambiar sus opciones.

<img src="docs/img/reproductor.png" alt="Reproductor flotante con la letra en modo karaoke" width="380">

En pequeño:

<img src="docs/img/compacto.png" alt="Reproductor en formato compacto, con la línea que suena" width="440">

La canción de las capturas es inventada.

## Instalar

1. Descarga **[VorzLetras.exe](https://github.com/jArt352/vorzletras/releases/latest/download/VorzLetras.exe)** y ábrelo.
2. Si Windows avisa de que no conoce el programa (no está firmado): **Más información → Ejecutar de todas formas**.
3. Elige si quieres instalarlo o solo abrirlo. No necesita permisos de administrador.
4. Pon música en Spotify y acepta buscar la letra.

- **Que no se abra con Windows:** clic derecho → **Abrir al iniciar Windows**.
- **Desinstalar:** Configuración de Windows → **Aplicaciones instaladas**.

Para Windows 10 y 11. De momento solo está probado en Windows 11 con una pantalla.

### Desde el código

Con [Rust](https://rustup.rs) instalado:

```powershell
cargo build --release
.\target\release\vorzletras.exe --instalar
```

## Privacidad

Las letras vienen de [lrclib.net](https://lrclib.net), un servicio abierto. Se le envían el título, el artista y el
disco de la canción, nada más, y solo si das permiso. Las letras ya vistas se guardan en
`%LOCALAPPDATA%\VorzLetras\letras`.

## Manejarlo desde otro programa

| Qué | Cómo |
|---|---|
| Saber si está instalado y activado | `%LOCALAPPDATA%\VorzLetras\ajustes.json`: `exe` y `activo` |
| Abrirlo o sacarlo | ejecutar `exe` sin argumentos |
| Abrirlo solo si está activado | `--inicio` |
| Desactivarlo / cerrarlo | `--desactivar` / `--cerrar` |
| Mostrarlo o esconderlo | señalar el evento `Local\VorzLetrasAlternar` |

La [Barra Personalizador](https://github.com/jArt352/barra-personalizador) lo usa para su botón ♪.

`--demo` lo abre con una canción inventada y sin usar internet.

## Licencia

MIT. Proyecto independiente: no está afiliado a Spotify ni respaldado por Spotify.
