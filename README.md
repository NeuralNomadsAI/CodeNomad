# CodeNomad

**English** · [Français](docs/README.fr.md) · [Deutsch](docs/README.de.md) · [Español](docs/README.es.md) · [Русский](docs/README.ru.md) · [日本語](docs/README.ja.md) · [简体中文](docs/README.zh-CN.md) · [한국어](docs/README.ko.md) · [עברית](docs/README.he.md) · [Türkçe](docs/README.tr.md) · [नेपाली](docs/README.ne.md)

## The Native Rust OpenCode Client for Developers

**CodeNomad 2.0** is a native **Rust** desktop, web, and mobile workspace for OpenCode, combining a GPU-accelerated interface built on the [Rune](https://github.com/anomalyco/rune) UI framework with the standalone `codenomad-rs` server. One Rust codebase targets **Windows, macOS, Linux, WebAssembly browsers, Android, and iOS**, with no Electron, Chromium shell, or Node.js runtime overhead: fast startup, low memory footprint, and fluid rendering across large transcripts and multi-project workspaces.

> OpenCode gives you the engine. CodeNomad gives you the workspace.

![CodeNomad 2.0 quick tour showing live recursive Missions, real-time message content filters, split Git diffs, built-in Web Preview, and native Desktop Settings](docs/screenshots/codenomad-2.0-tour.gif)

*CodeNomad 2.0 interface (Classic dark palette) with demo data.*

[Download CodeNomad](https://codenomad.neuralnomadsai.org/en/download.html) · [User help (10 languages)](https://codenomad.neuralnomadsai.org/) · [Read the English guide on GitHub](docs/help/en/index.md)

**Install `v2.1.2`:** Windows `winget install NeuralNomadsAI.CodeNomad` (`2.1.2`) or setup `.exe` · macOS `arm64` & Intel `x64` `.app.tar.gz` · Linux `x64`/`arm64` AppImage (AUR: [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin)) · Android `arm64` APK · iOS unsigned IPA · [Latest release (`v2.1.2`)](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)

---

## What Makes CodeNomad 2.0 Different

- **⚡ Native Rust architecture with Rune**: GPU-accelerated native UI and Rust backend (`codenomad-rs`) compiled for desktop, WebAssembly, Android, and iOS. Fast startup, low RAM usage, and zero Node.js or npm requirement at runtime.
- **🌐 True multi-backend workspaces in one window**: open local projects alongside repositories hosted on any number of paired remote servers directly in the same window's tabs. Pair over direct HTTPS or turn on **Remote Control** through an [OpenTunnel](https://github.com/anomalyco/opentunnel) relay without opening inbound ports or SSH tunnels; administer paired standalone servers straight from **Settings**, and use embedded previews, SideCars, panel extensions, and live voice across local and remote backends.
- **🧭 Recursive Missions (v3)**: delegate long-running work to a headless, dependency-aware task tree where coordinators and sub-missions delegate bounded tasks to native OpenCode sessions, driven by playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), recurring schedules, event-driven runs, session attachment, reparenting, and structured evidence readouts.
- **🧠 Sessions, full-history search, and Git worktrees**: browse nested session families, fork conversations, search full stored history across projects and worktrees, jump through long transcripts with a timeline and previews, create/select Git worktrees, move session families across checkouts, and review diffs without leaving the workspace.
- **💬 Rich conversations and quota resilience**: Markdown, syntax-highlighted code, inline and split diffs, Code Mode file diffs and nested outputs, Mermaid diagrams, zoomable image previews, `/btw` side questions, universal provider quota-reset retry and account rotation.
- **🧩 Sandboxed JS/TS panel extensions and SideCars**: install right-panel extensions (including **Design**) from the `CodeNomad-Panels` catalogue or a local dev folder across both native desktop and browser clients, detach panels into floating windows, expose third-party OpenCode plugin UIs via `panelBundle` and `plugin.data`/`plugin.actions`, stream binary 3D viewports, and open trusted local or remote web tools as SideCars.
- **🔎 Agent-driven browser previews**: let agents open, inspect, script, and upload files to an embedded native WebView on Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 on X11/XWayland), and Android WebView, including pinned HTTPS servers.
- **🎙️ Voice input and live speech**: dictate prompts, listen to responses, and hold live voice conversations on local and saved remote servers.
- **⌨️ Built to adapt**: multi-window profiles with per-window tabs and drafts, command palette, configurable shortcuts, built-in and custom light/dark palettes, optional conversation status on the app icon, and eleven interface languages.

---

## Getting Started

### 🖥️ Desktop and mobile apps

Download the latest stable release from the [download page](https://codenomad.neuralnomadsai.org/en/download.html) or [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases). Preview (`vX.Y.Z-dev-*`) and Alpha (`vX.Y.Z-alpha-*`) builds are published on the same Releases page.

| Platform | Package | Architectures | Notes |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Per-user installer, Windows 10 or later, WebView2 previews |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extracts `CodeNomad.app`, WKWebView previews (per-profile on macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | x64 built on Ubuntu 22.04 (glibc 2.35+), arm64 on Ubuntu 24.04 (glibc 2.39+), WebKitGTK 4.1 previews on X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0 (API 26) or later; remote client with in-app updates connecting to a running `codenomad-rs` backend |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 or later; unsigned package for sideloading |

Supported desktop and Android installations update in place and verify update artifacts with an embedded public key (see [Desktop updates](dev-docs/TAURI_UPDATER.md#rune)).

On Linux, install your distribution's GTK 3 and WebKitGTK 4.1 runtime libraries before launching. The AppImage links to them at startup, even for sessions without a web preview. Use the filename you downloaded in place of the sample:

```bash
appimage=./CodeNomad-linux-x64-2.0.0.AppImage
chmod +x "$appimage"
"$appimage"
```

Without FUSE (for example in a container), start the AppImage with `--appimage-extract-and-run`.

The Linux video player uses your system’s GStreamer 1.0 codecs. See [video playback](docs/help/en/files.md#preview-limits) for the Ubuntu packages.

On Arch Linux, you can also install the community-maintained [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin) package from the AUR (x86_64).

Desktop packages bundle `CodeNomad`, `codenomad-rs`, and the WebAssembly UI bundle (`public/`), and run without Node.js or npm. CodeNomad looks for OpenCode automatically and offers setup when needed.

**Upgrading from CodeNomad 1.x:** CodeNomad 2.0 imports your existing desktop tabs and configuration without deleting user data, and migrates Missions automatically to v3. On Windows, the 2.0 installer cleanly replaces an existing 1.x Tauri or CodeNomad Rune installation and its shortcuts; delete any standalone portable 1.x archive manually once 2.0 is running.

Open a project folder, connect your model provider, and start a session. Git must be available to the CodeNomad backend for repository and worktree features; see [Requirements](#requirements).

### 💻 Standalone Server (`codenomad-rs`)

Run `codenomad-rs` on any host and connect from a desktop client (side by side in tabs with your local projects), a WebAssembly browser workspace, or the Android/iOS mobile app.

**One-command install** (installs the latest stable `codenomad-rs` and WebAssembly `public/` bundle; for previews, set `CODENOMAD_UPDATE_FEED=preview`, or pipe to `sh -s -- --channel preview` on macOS and Linux):

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

Or extract the complete `CodeNomad-Server-*` archive so `public/` stays beside `codenomad-rs`. Upgrade an installed standalone server in place with `codenomad-rs --upgrade`. Start `serve` from the directory containing the projects you want to open, or pass `--workspace-root <path>`.

**Headless Remote Control:** start the server without a password or an inbound port:

```bash
codenomad-rs serve --remote-control
```

In a terminal, startup prints a one-use pairing link and QR code once the tunnel is ready. Pair additional devices with `codenomad-rs pair`, create multi-day welcome invitations with `codenomad-rs pair --invite --name <label>`, or approve a new device from an already paired one. See [Headless server](https://codenomad.neuralnomadsai.org/en/remote-control.html#headless-server).

**Local sign-in or direct HTTPS:** on a fresh profile, start with a local bootstrap token:

```bash
codenomad-rs serve --generate-token
```

On the host, use the printed **Local Connection URL** and one-use `CODENOMAD_BOOTSTRAP_TOKEN` to open `<Local Connection URL>/auth/token#<token>`, then save a persistent password in **Settings → Remote Access**. Omit `--generate-token` on subsequent starts with that password, or supply `CODENOMAD_SERVER_PASSWORD` at startup.

The server binds to `127.0.0.1` by default. HTTPS prefers port `9898`; the private HTTP listener uses an available port by default, or prefers `9899` with `--http=true`. For direct LAN HTTPS access, add `--host 0.0.0.0` and pair using an advertised LAN IP and port; HTTP stays on loopback. Generate a one-time pairing link from a terminal with `codenomad-rs pair` (pass `--address <address>` to choose an address), from **Settings → Remote Access**, or via `/api/remote-control/pairings` for direct HTTPS or OpenTunnel.

> **TLS certificates:** With the generated certificate, include the advertised LAN IP in `--tlsSANs` and trust the [generated local CA](https://codenomad.neuralnomadsai.org/en/remote-access.html#generated-certificates) on the client. With `--tls-cert` and `--tls-key`, supply a trusted certificate covering that IP. Certificate SANs control TLS verification; the listener admits direct pairing origins from its advertised IP addresses. For loopback-only HTTP, pass `--https=false --http=true`.

See the [standalone server guide](docs/help/en/server.md) for CLI flags, environment variables, and TLS configuration, and [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md) for signed unattended user-service installations on Linux (`systemd --user`) and Windows.

---

## OpenCode V2

CodeNomad requires **OpenCode V2 2.6.7 or later**. Newer or custom version labels undergo authenticated `/openapi.json` contract inspection. See [`packages/server-rs/src/opencode/admission.rs`](packages/server-rs/src/opencode/admission.rs), [`packages/server-rs/src/opencode/update.rs`](packages/server-rs/src/opencode/update.rs), and the [OpenCode setup guide](docs/help/en/opencode.md).

- **One shared OpenCode service** owns sessions and messages. Closing a CodeNomad tab, window, or backend leaves that service running. Desktop tabs, drafts, and layout are restored per window.
- **OpenCode selection.** Automatic discovery normally picks the first `opencode2` or `opencode` on `PATH`, then checks compatibility. If an incompatible executable shadows a compatible one, select the compatible executable in **Settings → OpenCode**.
- **Install or roll back.** Install through desktop setup or use `codenomad-rs opencode install [<version>]` on the backend host. `codenomad-rs opencode status` reports automatic discovery. Check **Settings → OpenCode** or `server.opencodeBinary` for the profile's executable override. Use `codenomad-rs opencode rollback` to restore a previous managed installation when available.
- **Updating the CLI and restarting its service are separate actions.** Use the service controls in **Settings → OpenCode** when you want the running daemon to switch to an updated executable.

For a manual CLI installation, follow the [OpenCode V2 installation guide](https://opencode.ai/v2/docs/). The npm package is `@opencode/cli` and the command is `opencode`.

---

## SideCars

SideCars let you open trusted web tools running on the CodeNomad server host inside CodeNomad as tabs. Start the service separately, then add it in **Settings → SideCars**.

Local SideCars run with the application's access. Add only services and content you trust. SideCars from saved servers open as isolated previews.

Open a session web preview from the conversation toolbar. Desktop agent automation uses the embedded preview, which requires X11 or XWayland on Linux. Browser clients use a sandboxed iframe. See [Browser Automation](dev-docs/BROWSER_AUTOMATION.md).

<details>
<summary><strong>Configuration</strong></summary>

- **Name**: Display name used in CodeNomad
- **Port**: Numeric port of the service on the server host, at `127.0.0.1:<port>`
- **Protocol**: Select HTTP or HTTPS to match the service
- **Base path**: Derived from the name and displayed as `/sidecars/:id`
- **Prefix mode**:
  - **Preserve prefix** forwards the full `/sidecars/:id/...` path upstream
  - **Strip prefix** removes `/sidecars/:id` before forwarding the request upstream

</details>

<details>
<summary><strong>VSCode (OpenVSCode Server)</strong></summary>

Run with Docker:

```bash
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e "HOME=${HOME}" gitpod/openvscode-server --server-base-path /sidecars/vscode
```

Add SideCar as:

- **Name**: `VSCode`
- **Port**: `8000`
- **Protocol**: `HTTP`
- **Base path**: `/sidecars/vscode`
- **Prefix mode**: `Preserve prefix`

</details>

<details>
<summary><strong>Terminal (ttyd)</strong></summary>

Start a writable terminal on the backend host, bound to loopback:

```bash
ttyd --interface 127.0.0.1 --writable zsh
```

Add SideCar as:

- **Name**: `Terminal`
- **Port**: `7681`
- **Protocol**: `HTTP`
- **Base path**: `/sidecars/terminal`
- **Prefix mode**: `Strip prefix`

</details>

---

## Requirements

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: **2.6.7** or later. Install or select it through setup or provide a compatible CLI on the server host.
- **[Git](https://git-scm.com/downloads)**: required in the CodeNomad backend's `PATH` for repository identity, Git operations, and worktrees. Git is not bundled with CodeNomad.
- **Source build toolchain** *(source builds only)*: Rust `1.99.1`, Git, `nasm` on Windows x64 (for `codenomad-rs` / `aws-lc-sys`), Linux graphics/WebKitGTK development libraries on Linux, and the OpenCode embedded Bun pinned in [`.opencode-bun`](.opencode-bun) (`scripts/setup-opencode-bun.{sh,ps1}`) for generator, bundling, and help scripts. Desktop releases, standalone `codenomad-rs` binaries, and source builds require no Node.js installation.

On Windows, install [Git for Windows](https://gitforwindows.org/) with the option to use Git from the command line and third-party software. A per-user installation is sufficient and requires no administrator rights; install into a user-writable directory and make Git available in the user `PATH`. On macOS or Linux, follow the [platform installation instructions](https://git-scm.com/downloads). Fully quit and restart CodeNomad after installation so its backend inherits the updated `PATH`. For a remote server, install Git on the server host for the account running `codenomad-rs` and restart that server process. A Git installation available only inside WSL does not satisfy a Windows backend's requirement.

**Without Git, CodeNomad runs in a directory-only mode.** You can open a physical folder and run conversations without a blocking Git installation screen. Git operations and worktree management require Git, and session access stays restricted to the explicitly opened physical folder.

---

## Development

CodeNomad is built primarily in Rust with supporting tooling on OpenCode's embedded Bun for web bundling, page automation scripts, and public help:

| Package / Crate | Description |
| --- | --- |
| **[packages/rune-app](packages/rune-app)** | Native UI client built on Rune for desktop, WebAssembly browsers, Android, and iOS |
| **[packages/server-rs](packages/server-rs)** | Rust backend server (`codenomad-rs`): workspaces, OpenCode proxy and installer, Git, Missions, auth, TLS, OpenTunnel Remote Control, speech |
| **[crates/codenomad-client](crates/codenomad-client)** | Typed asynchronous HTTP/SSE/WebSocket client shared by native and `wasm32-unknown-unknown` builds |
| **[crates/rune-theme-codenomad](crates/rune-theme-codenomad)** | Design tokens, palettes, shared UI controls, Markdown/code/diff renderers, and message catalogues |
| **[crates/codenomad-desktop-webview](crates/codenomad-desktop-webview)** | Native child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView) |
| **[crates/codenomad-panel-script](crates/codenomad-panel-script)** | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`) |
| **[crates/codenomad-desktop-updater](crates/codenomad-desktop-updater)** | Signed desktop and Android updater (`latest-rune.json` + minisign verification) |
| **[crates/codenomad-host-process](crates/codenomad-host-process)** | Confined child-process supervision and second-launch coordination |
| **[crates/codenomad-rune-setup](crates/codenomad-rune-setup)** | Windows per-user installer and `codenomad-windows-{install,notifications,webview}` helpers |
| **[crates/rune-style-policy](crates/rune-style-policy)** | AST checker for style literals in `packages/rune-app/src/` |
| **[crates/codenomad-missions](crates/codenomad-missions)** | Missions engine and playbooks |

### Quick Start

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

By default the binaries are in `target/debug/` and `packages/server-rs/target/debug/`. For desktop autolaunch, copy `codenomad-rs` beside `codenomad-rune` and set `CLI_CONFIG` to the absolute path of a separate directory such as `target/codenomad-dev-desktop` before starting the desktop app. For a separately launched server, set `RUNE_BACKEND` to its printed **Local Connection URL**. See [Contributing](CONTRIBUTING.md#quick-start) for local sign-in.

Use Rust `1.99.1`, Git, a compatible OpenCode V2 CLI, and OpenCode's embedded Bun pinned in [`.opencode-bun`](.opencode-bun) for bundling and generator scripts. See [BUILD.md](BUILD.md) for desktop, WebAssembly and mobile packaging and [CONTRIBUTING.md](CONTRIBUTING.md) for the test and PR workflow.

---

## Troubleshooting

<details>
<summary><strong>macOS: "CodeNomad.app is damaged and can't be opened"</strong></summary>

Gatekeeper flag for an unnotarized archive. Clear the quarantine attribute after verifying the download source:

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

On Intel Macs, also check **System Settings → Privacy & Security** on first launch.
</details>

<details>
<summary><strong>Linux: AppImage without FUSE or WebKitGTK preview issues</strong></summary>

Use your downloaded AppImage filename in the examples below. If FUSE is unavailable:

```bash
./CodeNomad-linux-x64-2.0.0.AppImage --appimage-extract-and-run
```

Run CodeNomad in an X11 session or through XWayland for embedded WebKitGTK previews. For an NVIDIA DMA-BUF/GBM rendering issue in that configuration, try:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-linux-x64-2.0.0.AppImage
```
</details>

---

## Community

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**Built with ♥ by [Neural Nomads](https://neuralnomadsai.org)** · [MIT License](LICENSE) · [Privacy policy](PRIVACY.md) · [Code signing policy](CODE_SIGNING.md)
