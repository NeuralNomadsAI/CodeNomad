# Install CodeNomad

Install the native desktop app (`CodeNomad` with its bundled `codenomad-rs` backend), use a [mobile client](mobile.md) with a running host, or run the [standalone server](server.md) (`codenomad-rs`). OpenCode owns the shared native service and history.

## Desktop downloads {#desktop-downloads}

1. Open [the download page](download.md) or [GitHub releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).
2. Choose the package matching your operating system and processor.
3. Run the installer, extract the archive, or make the AppImage executable, then launch CodeNomad.

| Platform | Package | Architectures | Platform notes |
| --- | --- | --- | --- |
| Windows | Installer (`CodeNomad-windows-x64-<version>-setup.exe`) | x64 | Windows 10 or later; embedded previews use WebView2. |
| macOS | Archive (`CodeNomad-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | Extracts `CodeNomad.app`; embedded previews use WKWebView (per-profile stores on macOS 14+). |
| Linux | AppImage (`CodeNomad-linux-<arch>-<version>.AppImage`) | x64, arm64 | Built on Ubuntu 22.04 (`x64`, glibc 2.35+) and Ubuntu 24.04 (`arm64`, glibc 2.39+); requires Vulkan/OpenGL drivers and WebKitGTK 4.1 for embedded previews. |
| Android | Signed APK (`CodeNomad-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) or later; remote client connecting to a running CodeNomad host (see [Android app](mobile.md#android-app)). |
| iPhone, iPad | Unsigned app (`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 or later; installed with a sideloading tool that signs it with your Apple account; remote client (see [iPhone and iPad app](mobile.md#ios-app)). |

Desktop releases bundle the native desktop app, the native `codenomad-rs` backend and the WebAssembly browser bundle, so no Node.js or npm installation is required to run them. Git is not bundled. Native agent browser automation is supported on Windows, macOS and Linux desktop. macOS and Linux use WebKit previews with engine-specific density and input limits. On Linux, embedded previews require an X11 window; native Wayland windows are unsupported. See [browser previews](browser-sidecars.md#signins-automation).

For a verified download blocked at launch, see [platform troubleshooting](troubleshooting.md#desktop-launch). Never run an untrusted archive merely to bypass a warning.

## Install on Linux {#linux-install}

From the folder containing your downloaded AppImage, substitute its actual architecture (`x64` or `arm64`) and version:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

If FUSE is unavailable, use the AppImage's extraction-and-run mode:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

For Linux graphics driver or FUSE launch issues, see [Linux graphics and FUSE](troubleshooting.md#linux-graphics).

## Requirements {#requirements}

| Requirement | Where it must be available | Current requirement |
| --- | --- | --- |
| OpenCode CLI | Selected execution host, including the selected WSL distribution where applicable | Minimum **2.4.2**; **2.5.1** is the recommended/qualified target. Newer or custom versions undergo contract validation rather than an untested-version ban. |
| Git | CodeNomad backend account's `PATH` | Required for repository identity, Git operations and worktrees. Not bundled with CodeNomad. |
| Workspace folder | Backend-accessible disk | An explicitly opened physical folder, not a device-local folder inferred by a remote browser or phone. |
| Build toolchain *(source builds only)* | Build host | Rust `1.99.1`, Git, and OpenCode's embedded Bun pinned in `.opencode-bun` for bundling and help scripts; see [Build from source](support.md#build-from-source). Desktop releases, standalone `codenomad-rs` binaries and source builds do not require Node.js or npm. |

On Windows, install [Git for Windows](https://gitforwindows.org/) with command-line/third-party access enabled. A user-writable, per-user installation is sufficient. On macOS/Linux, use [Git's platform instructions](https://git-scm.com/downloads).

After changing `PATH`, fully quit and relaunch the desktop app, or restart the standalone backend under the intended account. Reloading a browser does not update the backend environment. Git available only inside WSL does not satisfy a Windows backend's Git requirement.

Without Git, you can still open a physical folder and use directory-only conversations, including asking the agent for installation help. Repository/worktree operations remain unavailable; session access stays limited to that exact folder. The agent's execution host can differ from the backend host, so install Git for the backend, not only for the agent's shell.

## Select OpenCode on first launch {#first-launch}

1. In setup, choose a compatible existing executable or use the offered OpenCode installation action.
2. Verify the runtime status before opening a project.
3. Revisit **Settings → OpenCode** to manage the executable, installation and shared service separately.

CodeNomad prefers compatible executables on `PATH` and supports an explicitly selected executable. If `PATH` starts an older OpenCode, setup offers to replace an npm-installed OpenCode 1.x after confirmation, or to install OpenCode 2 for CodeNomad beside an installation made another way, which it never modifies; see [OpenCode setup](opencode.md#select-cli). Installing/updating a CLI does not silently restart an already running shared service. See [OpenCode setup](opencode.md) for restart/reload consequences, WSL and session environment.

## Use a browser instead {#browser-install}

Install Git and OpenCode on the server host, then follow the [server launch procedures](server.md) for `codenomad-rs` and its `public/` WebAssembly UI bundle. On the host, use the printed loopback HTTP URL. On another device, use a tunnel or direct HTTPS pairing link. Keep the backend running while you use a mobile client or browser.

For ports, bindings and TLS, use [direct access](remote-access.md). To pair a device without opening inbound ports, use [Remote Control](remote-control.md). For development and packaging commands, see [source builds](support.md#build-from-source).

## Upgrading from CodeNomad 1.x {#upgrade-v1}

CodeNomad 2.0 imports your existing desktop tabs and configuration without deleting user data, migrates Missions to v3 automatically, and updates the bundled OpenCode plugins on connect. On Windows, the 2.0 installer replaces an existing 1.x installation and its shortcuts cleanly; delete any standalone portable 1.x archive manually once 2.0 is running.
