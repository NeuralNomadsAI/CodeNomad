# Descargar CodeNomad

Gratis y de código abierto (MIT). La aplicación de escritorio incluye `codenomad-rs` y se conecta a tu servicio OpenCode; consulta los [requisitos](install.md#requirements).

## Aplicaciones de escritorio y móviles {#desktop}

Esta guía cubre CodeNomad 2.0. Busca la versión preliminar 2.0 más reciente en la [página de versiones](https://github.com/NeuralNomadsAI/CodeNomad/releases) y elige el archivo indicado en la columna preliminar. En los nombres de archivo de abajo, `<version>` es la etiqueta seleccionada sin la `v` inicial. En escritorio, el botón automático y la columna Estable apuntan a la última versión estable. En teléfonos y tabletas, el botón automático abre la [guía de acceso móvil](mobile.md).

{{release}}

{{download-button}}

| Plataforma | Archivo de vista previa 2.0 | Estable | Notas |
| --- | --- | --- | --- |
| Windows 10 o posterior | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Instalador, x64](release:rune-windows-x64) | Instalador por usuario (`setup.exe`); las vistas previas integradas usan WebView2. |
| macOS 14 o posterior (vistas previas por perfil) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Archivo, Apple Silicon](release:rune-macos-arm64) · [Archivo, Intel](release:rune-macos-x64) | Extrae `CodeNomad Rune.app`; las vistas previas integradas usan WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requiere controladores Vulkan/OpenGL y WebKitGTK 4.1 para vistas previas integradas. |
| Android 8.0 (API 26) o posterior | `CodeNomad-Rune-android-arm64-<version>.apk` | [APK firmado, arm64](release:rune-android-arm64) | Cliente remoto para un anfitrión CodeNomad en ejecución; consulta [Acceso móvil](mobile.md#android-app). |
| iPhone y iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Estable](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Consulta [Instalar en iPhone y iPad](mobile.md#ios-app). |

Las versiones de escritorio incluyen la aplicación nativa, el backend `codenomad-rs` y el paquete de navegador WebAssembly, con actualizaciones integradas y sin requerir Node.js ni npm. La automatización nativa del navegador por agentes es compatible en Windows, macOS y Linux; macOS y Linux usan vistas previas WebKit con límites de densidad y entrada propios del motor. En Linux, las vistas previas integradas requieren una ventana X11; las ventanas nativas de Wayland no son compatibles. [Detalles por plataforma](install.md#desktop-downloads).

## Servidor Rust independiente {#standalone-server}

Para instalar CodeNomad 2.0 sin interfaz gráfica, busca la versión preliminar 2.0 más reciente en la [página de versiones](https://github.com/NeuralNomadsAI/CodeNomad/releases) y selecciona el archivo correspondiente. Cada archivo incluye `codenomad-rs`, su interfaz web y los plugins.

| Plataforma | Archivo de vista previa 2.0 | Estable |
| --- | --- | --- |
| Windows 10 o posterior | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Archivo, Apple Silicon](release:server-macos-arm64) · [Archivo, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Archivo, x64](release:server-linux-x64) · [Archivo, arm64](release:server-linux-arm64) |

Para instalar con un comando, selecciona explícitamente el canal preliminar. Sigue la versión apta más reciente; para una versión concreta, usa su archivo. En macOS y Linux, ten `python3`, `curl` y `tar` en el `PATH`. El instalador comprueba el SHA-256 del archivo si `latest-rune.json` lo incluye:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Gestores de paquetes y servidor independiente {#package-managers}

WinGet ofrece CodeNomad 1.x como `NeuralNomadsAI.CodeNomad`. Para CodeNomad 2.0 en Windows, usa el [instalador de vista previa](#desktop) indicado arriba.

Para ejecutar CodeNomad como servidor independiente y usarlo en un navegador, inicia `codenomad-rs` en el anfitrión con su paquete de interfaz WebAssembly `public/`:

```sh
codenomad-rs serve --generate-token
```

En Windows, tras instalar con un comando, vuelve a abrir el terminal para cargar el `PATH` de usuario. Si hace falta, usa `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` en PowerShell en lugar de `codenomad-rs`. En macOS y Linux, el enlace simbólico predeterminado es `~/.local/bin/codenomad-rs`; usa esa ruta si `~/.local/bin` no está en el `PATH`. En macOS y Linux, el instalador deja el `PATH` tal como está.

La página del [servidor independiente](server.md#run) cubre el primer inicio de sesión, la ubicación del paquete de interfaz, las direcciones y la autenticación; los [requisitos](install.md#requirements) enumeran Git y OpenCode (no se necesita entorno de ejecución Node.js en el servidor).

## Instalación y primer inicio {#verify-and-install}

Descarga solo desde esta página o desde las [versiones oficiales](https://github.com/NeuralNomadsAI/CodeNomad/releases), y nunca ejecutes un archivo de origen no fiable solo para eludir una advertencia.

- **Linux**: haz ejecutable la AppImage (o ejecútala con `--appimage-extract-and-run` si FUSE no está disponible); consulta [Instalar en Linux](install.md#linux-install).
- **macOS**: extrae `CodeNomad Rune.app`; si macOS bloquea el primer inicio, consulta [Cuarentena de macOS](troubleshooting.md#macos-quarantine).
- **Android**: instala el APK firmado y emparéjalo con tu anfitrión; consulta [Aplicación de Android](mobile.md#android-app).
- **Host del servidor**: Instala Git y una CLI de OpenCode compatible según los [requisitos](install.md#requirements). En escritorio, [selecciona OpenCode en el primer inicio](install.md#first-launch).

## Apoyar el desarrollo {#support-development}

La página [Apoyar a CodeNomad](sponsor.md) explica por qué importa el patrocinio y cómo se gestiona.

{{funding}}
