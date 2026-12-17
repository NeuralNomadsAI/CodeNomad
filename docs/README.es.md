# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · **Español** · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## El cliente nativo en Rust de OpenCode para desarrolladores

**CodeNomad 2.0** es un espacio de trabajo nativo en **Rust** para OpenCode en escritorio, navegador y móvil, combinando una interfaz GPU construida con [Rune](https://github.com/anomalyco/rune) y el servidor independiente `codenomad-rs`. Una sola base de código Rust abarca **Windows, macOS, Linux, navegadores WebAssembly, Android e iOS**, sin Electron, Chromium ni Node.js: inicio rápido, bajo consumo de memoria y fluidez en conversaciones largas y múltiples proyectos.

> OpenCode te da el motor. CodeNomad te da el espacio de trabajo.

![Recorrido rápido de CodeNomad 2.0: Missions recursivas, filtros de mensajes en vivo, diffs de Git divididos, vista previa web integrada y ajustes nativos](screenshots/codenomad-2.0-tour.gif)

*Interfaz de CodeNomad 2.0 (paleta Classic oscura) con datos de demostración.*

[Descargar CodeNomad](https://codenomad.neuralnomadsai.org/es/download.html) · [Ayuda de usuario (10 idiomas)](https://codenomad.neuralnomadsai.org/es/) · [Leer la guía en español en GitHub](help/es/index.md)

---

## Qué hace diferente a CodeNomad 2.0

- **⚡ Arquitectura nativa en Rust con Rune**: interfaz GPU nativa y backend Rust (`codenomad-rs`) compilados para escritorio, WebAssembly, Android e iOS. Inicio veloz, poca RAM y cero dependencia de Node.js o npm en ejecución.
- **🌐 Múltiples backends en una sola ventana**: abre proyectos locales junto a repositorios en cualquier servidor remoto emparejado en pestañas de la misma ventana. Empareja por HTTPS directo o activa **Remote Control** con [OpenTunnel](https://github.com/anomalyco/opentunnel) sin abrir puertos entrantes.
- **🧭 Missions recursivas (v3)**: delega trabajo largo o recurrente a un árbol de tareas con playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), programaciones, sub-missions paralelas e informes con evidencia.
- **🧠 Escala masiva, búsqueda completa y worktrees de Git**: gestiona cientos de proyectos y miles de sesiones en pestañas sin frenarse, busca en todo el historial entre worktrees, filtra mensajes en vivo y revisa diffs de Git.
- **💬 Conversaciones ricas y resiliencia de cuota**: Markdown, resaltado de código, diffs en línea y divididos, diagramas Mermaid, preguntas laterales `/btw` y reintento automático de cuotas.
- **🧩 Extensiones JS/TS en sandbox y SideCars**: instala paneles derechos, sepáralos en ventanas flotantes y abre herramientas web locales o remotas como SideCars.
- **🔎 Vistas previas de navegador controladas por agentes**: WebView nativa en Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 en X11/XWayland) y Android WebView.
- **🎙️ Dictado y voz en directo**: dicta prompts, escucha respuestas y mantén conversaciones de voz en local y remoto.
- **⌨️ Adaptable**: perfiles multiventana, paleta de comandos, atajos configurables, 17 paletas claras/oscuras y 10 idiomas de interfaz (incluido RTL).

---

## Primeros pasos

### 🖥️ Aplicaciones de escritorio y móvil

Descarga la última versión estable desde la [página de descarga](https://codenomad.neuralnomadsai.org/es/download.html) o [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).

| Plataforma | Paquete | Arquitecturas | Notas |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Instalador por usuario, Windows 10+, vistas previas WebView2 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extrae `CodeNomad.app`, vistas previas WKWebView (por perfil en macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), WebKitGTK 4.1 en X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; cliente remoto con actualizaciones integradas para `codenomad-rs` |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; paquete sin firmar para instalación manual |

### 💻 Servidor independiente (`codenomad-rs`)

Ejecuta `codenomad-rs` en cualquier equipo y conéctate desde escritorio, navegador WebAssembly o la app de Android/iOS.

**Instalación en un comando**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Remote Control sin interfaz** (sin contraseña ni puerto entrante):

```bash
codenomad-rs serve --remote-control
```

Consulta la [guía del servidor independiente](help/es/server.md) para ver todas las opciones de CLI y TLS.

---

## Requisitos

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: **2.4.2** mínimo, **2.5.1** recomendado.
- **[Git](https://git-scm.com/downloads)**: necesario en el `PATH` del backend para repositorios, diffs y worktrees (sin Git, funciona en modo solo carpeta).

---

## Compilar desde el código fuente

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

Consulta [BUILD.md](../BUILD.md) y [CONTRIBUTING.md](../CONTRIBUTING.md).

---

## Comunidad

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**Construido con ♥ por [Neural Nomads](https://neuralnomadsai.org)** · [Licencia MIT](../LICENSE) · [Política de privacidad](../PRIVACY.md) · [Política de firma de código](../CODE_SIGNING.md)
