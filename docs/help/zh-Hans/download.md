# 下载 CodeNomad

免费开源（MIT）。桌面应用内含 `codenomad-rs` 并连接到 OpenCode 服务；请先查看[要求](install.md#requirements)。

## 桌面及移动应用 {#desktop}

本指南适用于 CodeNomad 2.0。请打开 [2.0 预览版发布页](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5)，选择预览列中的文件。下表文件名中的 `<version>` 为 `2.0.0-dev-20261208-4aa2f2d5`。在桌面端，自动下载按钮和稳定版列指向最新的稳定版。在手机和平板电脑上，自动按钮会打开[移动访问指南](mobile.md)。

{{release}}

{{download-button}}

| 平台 | 2.0 预览版文件 | 稳定版 | 说明 |
| --- | --- | --- | --- |
| Windows 10 或更高版本 | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [安装程序，x64](release:rune-windows-x64) | 单用户安装程序（`setup.exe`）；内置预览使用 WebView2。 |
| macOS 14 或更高版本（按配置隔离预览） | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [归档包，Apple Silicon](release:rune-macos-arm64) · [归档包，Intel](release:rune-macos-x64) | 解压后得到 `CodeNomad Rune.app`；内置预览使用 WKWebView。 |
| Linux（glibc 2.35+ x64 / 2.39+ arm64） | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage，x64](release:rune-linux-x64) · [AppImage，arm64](release:rune-linux-arm64) | 内置预览需要 Vulkan/OpenGL 驱动和 WebKitGTK 4.1。 |
| Android 8.0（API 26）或更高版本 | `CodeNomad-Rune-android-arm64-<version>.apk` | [已签名 APK，arm64](release:rune-android-arm64) | 连接到运行中 CodeNomad 主机的远程客户端；参阅[移动访问](mobile.md#android-app)。 |
| iPhone 和 iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [稳定版](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | 参阅 [iPhone 和 iPad 安装](mobile.md#ios-app)。 |

桌面版本捆绑了原生应用、`codenomad-rs` 后端和 WebAssembly 浏览器包，支持应用内更新，无需安装 Node.js 或 npm。Windows、macOS 和 Linux 均支持代理原生浏览器自动化；macOS 和 Linux 使用 WebKit 预览，其像素密度和输入受引擎原生限制。在 Linux 上，嵌入式预览需要 X11 窗口；不支持原生 Wayland 窗口。[各平台详情](install.md#desktop-downloads)。

## 独立 Rust 服务器 {#standalone-server}

若要无界面安装 CodeNomad 2.0，请选择[同一预览版](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5)中对应的归档。每个归档都包含 `codenomad-rs`、网页界面和插件。

| 平台 | 2.0 预览版文件 | 稳定版 |
| --- | --- | --- |
| Windows 10 或更高版本 | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP，x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [归档包，Apple Silicon](release:server-macos-arm64) · [归档包，Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [归档包，x64](release:server-linux-x64) · [归档包，arm64](release:server-linux-arm64) |

使用一条命令安装时，请明确选择预览渠道。它会跟踪最新符合条件的发布；若要安装上面这个确切的 2.0 预览版，请使用归档。在 macOS 和 Linux 上，`PATH` 中须有 `python3`、`curl` 和 `tar`。安装脚本会校验 `latest-rune.json` 中提供的 SHA-256（若有）：

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## 软件包管理器与独立服务器 {#package-managers}

WinGet 以 `NeuralNomadsAI.CodeNomad` 提供 CodeNomad 1.x。在 Windows 上安装 CodeNomad 2.0 请使用上面的[预览版安装程序](#desktop)。

若要将 CodeNomad 作为独立服务器运行并在浏览器中使用，请在主机上配合其 `public/` WebAssembly 界面包启动 `codenomad-rs`：

```sh
codenomad-rs serve --generate-token
```

在 Windows 上使用一条命令安装后，请重新打开终端以加载用户 `PATH`。如有需要，在 PowerShell 中用 `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` 代替 `codenomad-rs`。在 macOS 和 Linux 上，默认符号链接为 `~/.local/bin/codenomad-rs`；若 `~/.local/bin` 不在 `PATH` 中，请使用该路径。macOS 和 Linux 上的安装脚本会保留原有 `PATH`。

[独立服务器](server.md#run)页面介绍首次登录、界面包位置、地址和认证；[要求](install.md#requirements)列出了 Git 和 OpenCode（服务器主机无需 Node.js 运行时）。

## 安装与首次启动 {#verify-and-install}

请仅从本页或[官方发行版本](https://github.com/NeuralNomadsAI/CodeNomad/releases)下载，切勿仅为绕过警告而运行不可信的压缩包。

- **Linux**：为 AppImage 添加可执行权限（如果 FUSE 不可用，请附带 `--appimage-extract-and-run` 运行）；参阅[在 Linux 上安装](install.md#linux-install)。
- **macOS**：解压 `CodeNomad Rune.app`；如果 macOS 阻止首次启动，请参阅 [macOS 隔离](troubleshooting.md#macos-quarantine)。
- **Android**：安装已签名 APK 并与主机配对；参阅[Android 应用](mobile.md#android-app)。
- **后端主机**：按[要求](install.md#requirements)安装 Git 和兼容的 OpenCode CLI。桌面用户可在[首次启动时选择 OpenCode](install.md#first-launch)。

## 支持开发 {#support-development}

[赞助 CodeNomad](sponsor.md)页面说明了赞助为何重要以及如何处理。

{{funding}}
