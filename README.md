# VorzLetras

Un reproductor flotante para Windows con la letra en modo karaoke, compatible con Spotify.

- La letra avanza con la canción. Haz clic en una línea para saltar a ella.
- Se arrastra, se agranda desde los bordes y se queda pegado a los de la pantalla.
- Se esconde mientras usas Spotify o hay algo a pantalla completa, y vuelve solo.
- Si la letra es de otra versión de la canción, no la muestra.
- Toma el color de tu fondo de pantalla, el mismo que la [Barra](https://github.com/jArt352/barra-personalizador) y [VorzTokens](https://github.com/jArt352/vorztokens). Se apaga en el menú.
- Ligero: unos 9 MB de memoria a la vista, y unos 3 escondido o con Spotify cerrado.
- Se actualiza solo cuando sale una versión nueva y te cuenta lo que trae. Se puede apagar en el menú.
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
- **Actualizar:** se hace solo. Mira si hay versión nueva al abrirse y cada 6 horas, y la instala cuando no lo estás
  tocando. Para apagarlo: clic derecho → **Actualizar el programa solo**. De la 0.1.0 hay que pasar a mano una vez.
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

Para actualizarse consulta la página de este repositorio en GitHub y descarga de ahí el programa. Antes de instalarlo
comprueba que el archivo coincide con la huella SHA-256 que publica GitHub. Si apagas la opción, no se conecta para eso.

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

MIT. La carpeta `ligero` incluye código derivado de [eframe](https://github.com/emilk/egui), de Emil Ernerfeldt (MIT o Apache-2.0).

Proyecto independiente: no está afiliado a Spotify ni respaldado por Spotify.

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/vorz-oscuro.svg">
  <img src="docs/img/vorz-claro.svg" alt="Vorz" width="150">
</picture>

VorzLetras es un programa de **Vorz**.
