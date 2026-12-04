# CodeNomad

## The AI Coding Cockpit for OpenCode

CodeNomad is a **native desktop, WebAssembly browser, and Android workspace for OpenCode V2** — built for developers who work across projects, long conversations, and Git worktrees. The native Rune client (`codenomad-rune`) and Rust backend (`codenomad-rs`) connect to OpenCode's shared background service, keeping sessions accessible from CodeNomad and compatible terminal clients.

> OpenCode gives you the engine. CodeNomad gives you the cockpit.

![CodeNomad workspace with project tabs, nested sessions, a conversation timeline, and the Status panel](docs/screenshots/workspace-0.20.png)

*Workspace interface rendered with demonstration data. [Browse CodeNomad Rune releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) (stable `rune-v…` and alpha `v…-alpha-…` tags).*

▶️ [Watch the 90-second tour of CodeNomad](https://youtu.be/IGuOApJ6-Kc)

[User help](https://codenomad.neuralnomadsai.org/) · [Read the English guide on GitHub](docs/help/en/index.md) — multilingual help for CodeNomad and OpenCode V2.

---

## Features

- **🚀 Projects and desktop windows** — Keep multiple projects open across multi-window profiles, with per-window tabs, drafts, attachments, and view restoration.
- **🧭 Missions** — Delegate long-running work as a dependency-aware task map with one-time, scheduled, and event-driven runs, playbooks, and evidence readouts.
- **🧠 Sessions and full-history navigation** — Browse nested sessions, fork conversations, search beyond loaded messages, and jump through long histories with a timeline and previews.
- **🌳 Git worktrees** — Create and select worktrees, move a session with its subsessions, and review Git changes and commit history without leaving the workspace.
- **💬 Rich conversations** — Markdown, syntax-highlighted code, diffs, Mermaid diagrams, tool-result images, configurable reasoning/tool visibility, and `/btw` for a side question.
- **📎 Files and attachments** — Pick, paste, or drop device files; use `@` references for project files and browse or edit workspace files from the Files panel.
- **🌐 Remote access and mobile** — Connect to a `codenomad-rs` backend from desktop, a WebAssembly browser workspace, or the native Android app with password authentication and HTTPS pairing. Or turn on **Remote Control** to pair a phone or another computer through an [OpenTunnel](https://github.com/anomalyco/opentunnel) relay without opening inbound ports; TLS terminates on your machine.
- **🧩 Tools, SideCars, and panel extensions** — Monitor native background shells, manage MCP connections and Global/Project plugin activation, open trusted local web tools as SideCars, and run sandboxed JavaScript/TypeScript right-panel extensions in native builds.
- **🔎 Agent-driven browser previews** — Let your agent open and inspect a visible embedded preview on Windows (WebView2), macOS (WKWebView), and Linux (WebKitGTK 4.1).
- **🎙️ Voice input and speech** — Dictate prompts, listen to responses, and hold live voice conversations.
- **⌨️ A workspace you can adapt** — Command palette, notifications, customizable panels, built-in and custom light/dark palettes, configurable keyboard shortcuts, and ten interface languages.

---

## Getting Started

### 🖥️ Desktop and Android Apps

Download the package for your platform from a stable `rune-v…` or alpha `v…-alpha-…` release on [Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).

| Platform | Package | Architectures | Notes |
| --- | --- | --- | --- |
| Windows | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | x64 | Per-user installer, Windows 10 or later, WebView2 previews |
| macOS | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extracts `CodeNomad Rune.app`, WKWebView previews |
| Linux | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` | x64, arm64 | x64 built on Ubuntu 22.04 (glibc 2.35+), arm64 on Ubuntu 24.04 (glibc 2.39+), WebKitGTK 4.1 previews |
| Android | `CodeNomad-Rune-android-arm64-<version>.apk` | arm64 | Android 8.0 (API 26) or later; remote client connecting to a running `codenomad-rs` backend (alpha builds without release keystore secrets publish `-debug.apk`) |

Supported desktop installations built with the embedded signing public key update in place from signed `latest-rune.json` manifests (see [Desktop updates](dev-docs/TAURI_UPDATER.md#rune)).

On Linux, from the download folder:

```bash
chmod +x CodeNomad-Rune-linux-x64-<version>.AppImage
./CodeNomad-Rune-linux-x64-<version>.AppImage
```

Without FUSE (for example in a container), start the AppImage with `--appimage-extract-and-run`.

Desktop packages bundle `codenomad-rune`, `codenomad-rs`, the bundled OpenCode plugins, and the WebAssembly UI bundle (`public/`), and run without Node.js or npm. On first launch, select an existing compatible OpenCode executable or install OpenCode through setup. Manage the executable, updates, and shared service later in **Preferences → OpenCode**.

Open a project folder, connect your model provider, and start a session. Git must be available to the CodeNomad backend for repository and worktree features; see [Requirements](#requirements).

### 💻 Standalone Server (`codenomad-rs`)

Run `codenomad-rs` on your development machine and connect from a browser, the Android app, or another desktop client. Place the WebAssembly UI bundle in `public/` beside the binary or pass `--ui-dir <path>`.

```bash
codenomad-rs serve --generate-token
```

Startup prints the **Local Connection URL**, **Remote Connection URL**, and a one-use `CODENOMAD_BOOTSTRAP_TOKEN`. Open `/auth/token` at the printed **Local Connection URL** on the host to redeem the token and save a persistent server password; on subsequent starts, omit `--generate-token` or supply `CODENOMAD_SERVER_PASSWORD`.

The server binds to `127.0.0.1` by default (HTTPS prefers port `9898`; HTTP prefers port `9899`). For direct LAN HTTPS access, add `--host 0.0.0.0` (HTTP stays on `127.0.0.1` only). Remote devices on the HTTPS listener or over OpenTunnel authenticate with a one-time pairing link generated from **Preferences → Remote Access** or `/api/remote-control/pairings` (unpaired requests receive `pairingRequired`).

> **TLS certificates:** With HTTPS enabled (the default), the server generates a local self-signed CA that signs its server certificate. Binding `--host 0.0.0.0` does not add client-facing LAN hostnames or IPs automatically: pass them via `--tlsSANs` and trust the generated CA on each client device ([Use the generated local CA](https://codenomad.neuralnomadsai.org/en/remote-access.html#generated-certificates)), or supply a trusted certificate covering those names with `--tls-cert` and `--tls-key`. For loopback-only HTTP, pass `--https=false --http=true`.

See the [standalone server guide](docs/help/en/server.md) for CLI flags, environment variables, and TLS configuration, and [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md) for signed unattended user-service installations on Linux (`systemd --user`) and Windows.

---

## OpenCode V2

CodeNomad requires **OpenCode V2 2.4.2 or later** (**2.4.3** recommended). Newer or custom version labels undergo authenticated `/openapi.json` contract inspection. See [`packages/server-rs/src/opencode/admission.rs`](packages/server-rs/src/opencode/admission.rs), [`packages/server-rs/src/opencode/update.rs`](packages/server-rs/src/opencode/update.rs), and the [OpenCode setup guide](https://codenomad.neuralnomadsai.org/en/opencode.html).

- **One shared OpenCode service** owns sessions and messages. Closing a CodeNomad tab, window, or backend leaves that service running. Desktop tabs, drafts, and layout are restored per window.
- **Use an existing CLI or install from CodeNomad.** Compatible executables on `PATH` are preferred, and **Preferences → OpenCode** lets you select an explicit executable. To install, roll back, or check OpenCode directly without Node.js or npm, use desktop setup or run `codenomad-rs opencode install [<version>] | rollback | status`.
- **Updating the CLI and restarting its service are separate actions.** Use the service controls in **Preferences → OpenCode** when you want the running daemon to switch to an updated executable.

For a manual CLI installation, follow the [OpenCode V2 installation guide](https://opencode.ai/v2/docs/). The npm package is `@opencode/cli` and the command is `opencode`.

---

## SideCars

SideCars let you open trusted web tools running on the CodeNomad server host inside CodeNomad as tabs. Start the service separately, then add it in **Preferences → SideCars**.

A SideCar runs inside CodeNomad with the same access as the application, so only add services you trust, and avoid ones that display content you do not control.

Session web previews are also available from the conversation toolbar. Agent-driven native browser automation runs on Windows, macOS, and Linux desktop via `crates/codenomad-desktop-webview`; browsers use a sandboxed iframe preview. See [Browser Automation](dev-docs/BROWSER_AUTOMATION.md) for platform details.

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
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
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

Run with:

```bash
ttyd --writable zsh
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

- **[OpenCode V2](https://opencode.ai/v2/docs/)** — **2.4.2** minimum, **2.4.3** recommended. Install or select it through setup or provide a compatible CLI on the server host.
- **[Git](https://git-scm.com/downloads)** — required in the CodeNomad backend's `PATH` for repository identity, Git operations, and worktrees. Git is not bundled with CodeNomad.
- **Source build toolchain** *(source builds only)* — Rust `1.99.1`, Git, `nasm` (x86_64 desktop and Linux AVIF assembly), Linux graphics/WebKitGTK development libraries on Linux, and Node.js pinned in [`.node-version`](.node-version) for generator, bundling, plugin-build, and help scripts. Desktop releases and standalone `codenomad-rs` binaries require no Node.js installation at runtime.

On Windows, install [Git for Windows](https://gitforwindows.org/) with the option to use Git from the command line and third-party software. A per-user installation is sufficient and requires no administrator rights; install into a user-writable directory and make Git available in the user `PATH`. On macOS or Linux, follow the [platform installation instructions](https://git-scm.com/downloads). Fully quit and restart CodeNomad after installation so its backend inherits the updated `PATH`. For a remote server, install Git on the server host for the account running `codenomad-rs` and restart that server process. A Git installation available only inside WSL does not satisfy a Windows backend's requirement.

**Without Git, CodeNomad runs in a directory-only mode.** You can open a physical folder and run conversations without a blocking Git installation screen. Git operations and worktree management require Git, and session access stays restricted to the explicitly opened physical folder.

---

## Development

CodeNomad is built primarily in Rust with supporting Node.js tooling for generated design assets, bundled OpenCode plugins, and public help:

| Package / Crate | Description |
| --- | --- |
| **[packages/rune-app](packages/rune-app)** | Native desktop (`codenomad-rune`), WebAssembly browser, and Android application |
| **[packages/server-rs](packages/server-rs)** | Rust backend server (`codenomad-rs`) — workspaces, OpenCode proxy and installer, Git, Missions, auth, TLS, OpenTunnel Remote Control, speech |
| **[crates/codenomad-client](crates/codenomad-client)** | Typed asynchronous HTTP/SSE/WebSocket client shared by native and `wasm32-unknown-unknown` builds |
| **[crates/rune-theme-codenomad](crates/rune-theme-codenomad)** | Generated design tokens, palettes, shared UI controls, Markdown/code/diff renderers, and ten-locale catalogues |
| **[crates/codenomad-desktop-webview](crates/codenomad-desktop-webview)** | Native child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView) |
| **[crates/codenomad-panel-script](crates/codenomad-panel-script)** | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`, native builds) |
| **[crates/codenomad-desktop-updater](crates/codenomad-desktop-updater)** | Signed desktop and Android updater (`latest-rune.json` + minisign verification) |
| **[crates/codenomad-host-process](crates/codenomad-host-process)** | Confined child-process supervision, wake locks, and second-launch coordination |
| **[crates/codenomad-rune-setup](crates/codenomad-rune-setup)** | Windows per-user installer and `codenomad-windows-{install,notifications,webview}` helpers |
| **[crates/rune-style-policy](crates/rune-style-policy)** | AST style-policy checker enforcing theme-only styling outside `rune-theme-codenomad` |
| **[packages/ui](packages/ui)** & **[packages/server](packages/server)** | Source CSS design tokens, ten-locale message catalogues, and bundled OpenCode plugin sources |

### Quick Start

```bash
git clone --branch rust https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

The client and server compile into separate Cargo target directories (`target/debug/` and `packages/server-rs/target/debug/`), and `codenomad-rune` auto-launches only a sibling `codenomad-rs` binary. To run locally, either copy `codenomad-rs` beside `codenomad-rune` and launch `codenomad-rune`, or start `CODENOMAD_SERVER_PASSWORD="dev-password" codenomad-rs serve --https=false --http=true` in one terminal, launch `codenomad-rune` with `RUNE_BACKEND=http://127.0.0.1:<port>`, and sign in with that password.

Use Rust `1.99.1`, Git, a compatible OpenCode V2 CLI, and Node.js from [`.node-version`](.node-version) for bundling and generator scripts. See [BUILD.md](BUILD.md) for desktop, WebAssembly, and Android packaging and [CONTRIBUTING.md](CONTRIBUTING.md) for the test and PR workflow.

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
<summary><strong>Linux: AppImage without FUSE or WebKitGTK preview issues on Wayland + NVIDIA</strong></summary>

If FUSE is unavailable:

```bash
./CodeNomad-Rune-linux-x64-<version>.AppImage --appimage-extract-and-run
```

If an embedded WebKitGTK preview fails under Wayland + NVIDIA DMA-BUF/GBM:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-Rune-linux-x64-<version>.AppImage
```
</details>

---

## Community

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad/stargazers)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**Built with ♥ by [Neural Nomads](https://github.com/NeuralNomadsAI)** · [MIT License](LICENSE) · [Privacy policy](PRIVACY.md) · [Code signing policy](CODE_SIGNING.md)
