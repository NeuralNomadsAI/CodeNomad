# Descargar CodeNomad

Aplicación de escritorio gratuita y de código abierto (MIT) para Windows, macOS y Linux, además de una aplicación remota para Android. Se conecta a tu servicio OpenCode; comprueba primero los [requisitos](install.md#requirements).

## Aplicaciones de escritorio y Android {#desktop}

{{release}}

{{download-button}}

| Plataforma | Rune (nueva nativa) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 o posterior | [Instalador, x64](release:rune-windows-x64) | [Instalador, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS – Rune y Tauri 14+; Electron 13.5+ | [Archivo, Apple Silicon](release:rune-macos-arm64) · [Archivo, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (probado en Ubuntu 24.04) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Paquete Debian, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) o posterior | [APK firmado, arm64](release:rune-android-arm64) | — | — |

Las tres compilaciones de escritorio ofrecen el mismo espacio de trabajo y automatización nativa del navegador por agentes en Windows, macOS y Linux. Rune es la nueva aplicación nativa en Rust (incluye el backend `codenomad-rs` sin entorno Node.js, además de Linux arm64 y un APK remoto para Android); Rune y Tauri pueden instalar actualizaciones desde la propia aplicación, mientras que Electron se actualiza descargando una nueva versión. Rune y Tauri en macOS/Linux usan vistas previas nativas de WebKit con límites de densidad y entrada propios del motor. [Compara las compilaciones](install.md#desktop-downloads).

## Servidor Rust independiente {#standalone-server}

Ejecuta CodeNomad sin Node.js mediante el archivo nativo `codenomad-rs` (con la interfaz web y los complementos incluidos):

| Plataforma | Servidor Rust independiente (`codenomad-rs`) |
| --- | --- |
| Windows 10 o posterior | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archivo, Apple Silicon](release:server-macos-arm64) · [Archivo, Intel](release:server-macos-x64) |
| Linux | [Archivo, x64](release:server-linux-x64) · [Archivo, arm64](release:server-linux-arm64) |

Instala con un solo comando (verifica SHA-256 frente a `latest-rune.json`) y actualiza después en el sitio con `codenomad-rs --upgrade`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Gestores de paquetes {#package-managers}

En Windows, winget instala la compilación Rune o la compilación Tauri:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

Para ejecutar CodeNomad como servidor independiente y usarlo en un navegador, inícialo con npm en un equipo anfitrión con Node.js 24:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

La página del [servidor independiente](server.md#run) cubre el primer inicio de sesión, la instalación global, las direcciones y la autenticación; los [requisitos](install.md#requirements) enumeran Node.js, Git y OpenCode.

## Instalación y primer inicio {#verify-and-install}

Descarga solo desde esta página o desde las [versiones oficiales](https://github.com/NeuralNomadsAI/CodeNomad/releases), y nunca ejecutes un archivo de origen no fiable solo para eludir una advertencia.

- **Linux**: haz ejecutable la AppImage (Rune x64/arm64 o Tauri x64) o instala el paquete Debian de Electron; consulta [Instalar en Linux](install.md#linux-install).
- **macOS**: si macOS bloquea el primer inicio, consulta [Cuarentena de macOS](troubleshooting.md#macos-quarantine).
- **Android**: instala el APK firmado de Rune y emparéjalo con un anfitrión CodeNomad en ejecución; consulta [Móvil y PWA](mobile.md).
- **Todas las plataformas**: instala Git y una CLI de OpenCode compatible según se indica en los [requisitos](install.md#requirements) y, después, [selecciona OpenCode en el primer inicio](install.md#first-launch). Otros problemas de inicio se tratan en la [solución de problemas](troubleshooting.md#desktop-launch).

## Apoyar el desarrollo {#support-development}

La página [Apoyar a CodeNomad](sponsor.md) explica por qué importa el patrocinio y cómo se gestiona.

{{funding}}
