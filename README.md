# CodeNomad

## The AI Coding Cockpit for OpenCode

CodeNomad is a **desktop, browser, and mobile workspace for OpenCode V2** — built for developers who work across projects, long conversations, and Git worktrees. The Rune client (`codenomad-rune`) and Rust backend (`codenomad-rs`) connect to OpenCode's shared background service, keeping sessions accessible from CodeNomad and compatible terminal clients.

> OpenCode gives you the engine. CodeNomad gives you the cockpit.

![CodeNomad 1.x workspace with project tabs, nested sessions, a conversation timeline, and the Status panel](docs/screenshots/workspace-0.20.png)

*CodeNomad 1.x interface with demo data.*

▶️ [Watch the 90-second CodeNomad 1.x tour](https://youtu.be/IGuOApJ6-Kc)

[User help](https://codenomad.neuralnomadsai.org/) · [Read the English guide on GitHub](docs/help/en/index.md) — multilingual help for CodeNomad and OpenCode V2.

---

## Features

- **🚀 Projects and desktop windows** — Keep multiple projects open across multi-window profiles, with per-window tabs, drafts, attachments, and view restoration.
- **🧭 Missions** — Delegate long-running work as a dependency-aware task map with one-time, scheduled, and event-driven runs, playbooks, and evidence readouts.
- **🧠 Sessions and full-history navigation** — Browse nested sessions, fork conversations, search beyond loaded messages, and jump through long histories with a timeline and previews.
- **🌳 Git worktrees** — Create and select worktrees, move a session with its subsessions, and review Git changes and commit history without leaving the workspace.
- **💬 Rich conversations** — Markdown, syntax-highlighted code, diffs, Mermaid diagrams, tool-result images, configurable reasoning/tool visibility, and `/btw` for a side question.
- **📎 Files and attachments** — Pick, paste, or drop device files; use `@` references for project files and browse or edit workspace files from the Files panel.
- **🌐 Remote access and mobile** — Connect to a `codenomad-rs` backend from desktop, a WebAssembly browser workspace, or the native mobile client. Pair over direct HTTPS or turn on **Remote Control** to pair through an [OpenTunnel](https://github.com/anomalyco/opentunnel) relay without opening inbound ports; TLS terminates on your machine.
- **🧩 Tools, SideCars, and panel extensions** — Monitor native background shells, manage MCP connections and Global/Project plugin activation, open trusted local web tools as SideCars, and run sandboxed JavaScript/TypeScript right-panel extensions in native builds.
- **🔎 Agent-driven browser previews** — Let your agent open and inspect an embedded preview on Windows (WebView2), macOS (WKWebView), or Linux (WebKitGTK 4.1 with X11 or XWayland).
- **🎙️ Voice input and speech** — Dictate prompts, listen to responses, and hold live voice conversations.
- **⌨️ A workspace you can adapt** — Command palette, notifications, customizable panels, built-in and custom light/dark palettes, configurable keyboard shortcuts, and ten interface languages.

---

## Getting Started

### 🖥️ Desktop and mobile apps

For CodeNomad 2.0, choose a published `v2.0.0-dev-*` Preview from [Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases), or choose a 2.0 Stable tag (`v2.0.0` or `rune-v2.0.0`) once available. Check the release tag: CodeNomad 1.x also uses the package names below. Alpha builds use `vX.Y.Z-alpha-*` tags.

| Platform | Package | Architectures | Notes |
| --- | --- | --- | --- |
| Windows | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | x64 | Per-user installer, Windows 10 or later, WebView2 previews |
| macOS | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extracts `CodeNomad Rune.app`, WKWebView previews |
| Linux | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` | x64, arm64 | x64 built on Ubuntu 22.04 (glibc 2.35+), arm64 on Ubuntu 24.04 (glibc 2.39+), WebKitGTK 4.1 previews on X11/XWayland |
| Android | `CodeNomad-Rune-android-arm64-<version>.apk` | arm64 | Android 8.0 (API 26) or later; remote client connecting to a running `codenomad-rs` backend (Preview and Alpha builds publish `-debug.apk` when all Android signing secrets are unset) |
| iOS | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | arm64 | iOS 16 or later; unsigned package for sideloading, when included in the release |

Supported desktop installations update in place and verify update artifacts with an embedded public key (see [Desktop updates](dev-docs/TAURI_UPDATER.md#rune)).

On Linux, install your distribution's GTK 3 and WebKitGTK 4.1 runtime libraries before launching. The AppImage links to them at startup, even for sessions without a web preview. Use the filename you downloaded in place of the sample:

```bash
appimage=./CodeNomad-Rune-linux-x64-2.0.0.AppImage
chmod +x "$appimage"
"$appimage"
```

Without FUSE (for example in a container), start the AppImage with `--appimage-extract-and-run`.

Desktop packages bundle `codenomad-rune`, `codenomad-rs`, the bundled OpenCode plugins, and the WebAssembly UI bundle (`public/`), and run without Node.js or npm. CodeNomad looks for OpenCode automatically and offers setup when needed.

Open a project folder, connect your model provider, and start a session. Git must be available to the CodeNomad backend for repository and worktree features; see [Requirements](#requirements).

### 💻 Standalone Server (`codenomad-rs`)

Run `codenomad-rs` on your development machine and connect from a browser, mobile app, or another desktop client. Extract the complete server archive so `public/` (WebAssembly UI) and `plugins/` (bundled OpenCode plugins) stay beside the binary, or stage both directories when [building from source](BUILD.md#web--webassembly-bundle). Use `--ui-dir <path>` for a UI bundle in another directory. Start `serve` from the directory containing the projects you want to open, or pass `--workspace-root <path>`; by default, workspaces must be within that root.

In the examples, replace `/path/to/codenomad-rs` with the full path to your binary. On Windows PowerShell, use `& "C:\path\to\codenomad-rs.exe"` in its place.

**Headless Remote Control:** Use a server build that includes `serve --remote-control` and `pair`. For 2.0 Previews, choose [`v2.0.0-dev-20261207-3d6c77a8`](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261207-3d6c77a8) or later. Start the server without a password or an inbound port:

```bash
"/path/to/codenomad-rs" serve --remote-control
```

In a terminal, startup prints a one-use pairing link and QR code once the tunnel is ready. For another device, or if the server runs with redirected output, run `"/path/to/codenomad-rs" pair` in a terminal on the host as the server user with the same configuration. See [Headless server](docs/help/en/remote-control.md#headless-server-headless-server).

**Local sign-in or direct HTTPS:** On a fresh profile, start with a local bootstrap token:

```bash
"/path/to/codenomad-rs" serve --generate-token
```

On the host, use the printed **Local Connection URL** and one-use `CODENOMAD_BOOTSTRAP_TOKEN` to open `<Local Connection URL>/auth/token#<token>`, then save a persistent password in **Settings → Remote Access**. Omit `--generate-token` on subsequent starts with that password. Alternatively, supply `CODENOMAD_SERVER_PASSWORD` at startup. For local sign-in alongside passwordless Remote Control, request the token explicitly with `--generate-token`.

The server binds to `127.0.0.1` by default. HTTPS prefers port `9898`; the private HTTP listener uses an available port by default, or prefers `9899` with `--http=true`. For direct LAN HTTPS access, add `--host 0.0.0.0` and pair using an advertised LAN IP and port; HTTP stays on loopback. Generate a one-time pairing link from **Settings → Remote Access** or `/api/remote-control/pairings` for direct HTTPS or OpenTunnel.

> **TLS certificates:** With the generated certificate, include the advertised LAN IP in `--tlsSANs` and trust the [generated local CA](https://codenomad.neuralnomadsai.org/en/remote-access.html#generated-certificates) on the client. With `--tls-cert` and `--tls-key`, supply a trusted certificate covering that IP. Certificate SANs control TLS verification; the listener admits direct pairing origins from its advertised IP addresses. For loopback-only HTTP, pass `--https=false --http=true`.

See the [standalone server guide](docs/help/en/server.md) for CLI flags, environment variables, and TLS configuration, and [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md) for signed unattended user-service installations on Linux (`systemd --user`) and Windows.

---

## OpenCode V2

CodeNomad requires **OpenCode V2 2.4.2 or later** (**2.4.6** recommended). Newer or custom version labels undergo authenticated `/openapi.json` contract inspection. See [`packages/server-rs/src/opencode/admission.rs`](packages/server-rs/src/opencode/admission.rs), [`packages/server-rs/src/opencode/update.rs`](packages/server-rs/src/opencode/update.rs), and the [OpenCode setup guide](docs/help/en/opencode.md).

- **One shared OpenCode service** owns sessions and messages. Closing a CodeNomad tab, window, or backend leaves that service running. Desktop tabs, drafts, and layout are restored per window.
- **OpenCode selection.** Automatic discovery normally picks the first `opencode2` or `opencode` on `PATH`, then checks compatibility. If an incompatible executable shadows a compatible one, select the compatible executable in **Preferences → OpenCode**.
- **Install or roll back.** Install through desktop setup or use `codenomad-rs opencode install [<version>]` on the backend host. `codenomad-rs opencode status` reports automatic discovery. Check **Preferences → OpenCode** or `server.opencodeBinary` for the profile's executable override. Use `codenomad-rs opencode rollback` to restore a previous managed installation when available.
- **Updating the CLI and restarting its service are separate actions.** Use the service controls in **Preferences → OpenCode** when you want the running daemon to switch to an updated executable.

For a manual CLI installation, follow the [OpenCode V2 installation guide](https://opencode.ai/v2/docs/). The npm package is `@opencode/cli` and the command is `opencode`.

---

## SideCars

SideCars let you open trusted web tools running on the CodeNomad server host inside CodeNomad as tabs. Start the service separately, then add it in **Preferences → SideCars**.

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

- **[OpenCode V2](https://opencode.ai/v2/docs/)** — **2.4.2** minimum, **2.4.6** recommended. Install or select it through setup or provide a compatible CLI on the server host.
- **[Git](https://git-scm.com/downloads)** — required in the CodeNomad backend's `PATH` for repository identity, Git operations, and worktrees. Git is not bundled with CodeNomad.
- **Source build toolchain** *(source builds only)* — Rust `1.99.1`, Git, `nasm` (x86_64 desktop and Linux AVIF assembly), Linux graphics/WebKitGTK development libraries on Linux, and the OpenCode embedded Bun pinned in [`.opencode-bun`](.opencode-bun) (`scripts/setup-opencode-bun.{sh,ps1}`) for generator, bundling, plugin-build, and help scripts. Desktop releases, standalone `codenomad-rs` binaries, and source builds require no Node.js installation.

On Windows, install [Git for Windows](https://gitforwindows.org/) with the option to use Git from the command line and third-party software. A per-user installation is sufficient and requires no administrator rights; install into a user-writable directory and make Git available in the user `PATH`. On macOS or Linux, follow the [platform installation instructions](https://git-scm.com/downloads). Fully quit and restart CodeNomad after installation so its backend inherits the updated `PATH`. For a remote server, install Git on the server host for the account running `codenomad-rs` and restart that server process. A Git installation available only inside WSL does not satisfy a Windows backend's requirement.

**Without Git, CodeNomad runs in a directory-only mode.** You can open a physical folder and run conversations without a blocking Git installation screen. Git operations and worktree management require Git, and session access stays restricted to the explicitly opened physical folder.

---

## Development

CodeNomad is built primarily in Rust with supporting tooling on OpenCode's embedded Bun for web bundling, bundled OpenCode plugins, and public help:

| Package / Crate | Description |
| --- | --- |
| **[packages/rune-app](packages/rune-app)** | Rune client for desktop, WebAssembly browsers, Android and iOS |
| **[packages/server-rs](packages/server-rs)** | Rust backend server (`codenomad-rs`) — workspaces, OpenCode proxy and installer, Git, Missions, auth, TLS, OpenTunnel Remote Control, speech |
| **[crates/codenomad-client](crates/codenomad-client)** | Typed asynchronous HTTP/SSE/WebSocket client shared by native and `wasm32-unknown-unknown` builds |
| **[crates/rune-theme-codenomad](crates/rune-theme-codenomad)** | Design tokens, palettes, shared UI controls, Markdown/code/diff renderers, and ten-locale catalogues |
| **[crates/codenomad-desktop-webview](crates/codenomad-desktop-webview)** | Native child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView) |
| **[crates/codenomad-panel-script](crates/codenomad-panel-script)** | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`, native builds) |
| **[crates/codenomad-desktop-updater](crates/codenomad-desktop-updater)** | Signed desktop and Android updater (`latest-rune.json` + minisign verification) |
| **[crates/codenomad-host-process](crates/codenomad-host-process)** | Confined child-process supervision, wake locks, and second-launch coordination |
| **[crates/codenomad-rune-setup](crates/codenomad-rune-setup)** | Windows per-user installer and `codenomad-windows-{install,notifications,webview}` helpers |
| **[crates/rune-style-policy](crates/rune-style-policy)** | AST checker for style literals in `packages/rune-app/src/` |
| **[packages/opencode-plugins](packages/opencode-plugins)** | Bundled OpenCode plugin sources and Rune's page automation scripts |

### Quick Start

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

By default the binaries are in `target/debug/` and `packages/server-rs/target/debug/`. For desktop autolaunch, copy `codenomad-rs` beside `codenomad-rune` and set `CLI_CONFIG` to the absolute path of a separate directory such as `target/codenomad-dev-desktop` before starting Rune. For a separately launched server, set `RUNE_BACKEND` to its printed **Local Connection URL**. See [Contributing](CONTRIBUTING.md#quick-start) for the plugin assets and local sign-in.

Use Rust `1.99.1`, Git, a compatible OpenCode V2 CLI, and OpenCode's embedded Bun pinned in [`.opencode-bun`](.opencode-bun) for bundling and generator scripts. See [BUILD.md](BUILD.md) for desktop, WebAssembly and mobile packaging and [CONTRIBUTING.md](CONTRIBUTING.md) for the test and PR workflow.

---

## Troubleshooting

<details>
<summary><strong>macOS: "CodeNomad Rune.app is damaged and can't be opened"</strong></summary>

Gatekeeper flag for an unnotarized archive. Clear the quarantine attribute after verifying the download source:

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad Rune.app"
```

On Intel Macs, also check **System Settings → Privacy & Security** on first launch.
</details>

<details>
<summary><strong>Linux: AppImage without FUSE or WebKitGTK preview issues</strong></summary>

Use your downloaded AppImage filename in the examples below. If FUSE is unavailable:

```bash
./CodeNomad-Rune-linux-x64-2.0.0.AppImage --appimage-extract-and-run
```

Run CodeNomad in an X11 session or through XWayland for embedded WebKitGTK previews. For an NVIDIA DMA-BUF/GBM rendering issue in that configuration, try:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-Rune-linux-x64-2.0.0.AppImage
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

**Built with ♥ by [Neural Nomads](https://github.com/NeuralNomadsAI)** · [MIT License](LICENSE) · [Privacy policy](PRIVACY.md) · [Code signing policy](CODE_SIGNING.md)
