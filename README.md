# VorzLetras

Un reproductor flotante para Windows con la letra en modo karaoke, compatible con Spotify.

- La letra avanza con la canción. Haz clic en una línea para saltar a ella.
- Se arrastra, se agranda desde los bordes y se queda pegado a los de la pantalla.
- Se esconde mientras usas Spotify o hay algo a pantalla completa, y vuelve solo.
- Si la letra es de otra versión de la canción, no la muestra.
- Tiene un icono junto al reloj para mostrarlo, esconderlo o cambiar sus opciones.

## Instalar

Necesita [Rust](https://rustup.rs) y Windows 10 u 11. Probado en Windows 11 con una pantalla.

```powershell
cargo build --release
.\target\release\vorzletras.exe --instalar
```

Queda en el menú Inicio y se abre al iniciar sesión (se cambia con clic derecho → **Abrir al iniciar Windows**).
Se desinstala desde **Configuración → Aplicaciones instaladas**.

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
