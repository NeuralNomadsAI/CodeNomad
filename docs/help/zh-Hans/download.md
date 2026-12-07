# 下载 CodeNomad

免费开源（MIT）。桌面应用内含 `codenomad-rs` 并连接到 OpenCode 服务；请先查看[要求](install.md#requirements)。

## 桌面及移动应用 {#desktop}

{{release}}

{{download-button}}

| 平台 | 下载 | 说明 |
| --- | --- | --- |
| Windows 10 或更高版本 | [安装程序，x64](release:rune-windows-x64) | 单用户安装程序（`setup.exe`）；内置预览使用 WebView2。 |
| macOS 14 或更高版本（按配置隔离预览） | [归档包，Apple Silicon](release:rune-macos-arm64) · [归档包，Intel](release:rune-macos-x64) | 解压后得到 `CodeNomad Rune.app`；内置预览使用 WKWebView。 |
| Linux（glibc 2.35+ x64 / 2.39+ arm64） | [AppImage，x64](release:rune-linux-x64) · [AppImage，arm64](release:rune-linux-arm64) | 内置预览需要 Vulkan/OpenGL 驱动和 WebKitGTK 4.1。 |
| Android 8.0（API 26）或更高版本 | [已签名 APK，arm64](release:rune-android-arm64) | 连接到运行中 CodeNomad 主机的远程客户端；参阅[移动访问](mobile.md#android-app)。 |
| iPhone 和 iPad | [未签名 IPA](https://github.com/NeuralNomadsAI/CodeNomad/releases) | 参阅 [iPhone 和 iPad 安装](mobile.md#ios-app)。 |

桌面版本捆绑了原生应用、`codenomad-rs` 后端和 WebAssembly 浏览器包，支持应用内更新，无需安装 Node.js 或 npm。Windows、macOS 和 Linux 均支持代理原生浏览器自动化；macOS 和 Linux 使用 WebKit 预览，其像素密度和输入受引擎原生限制。[各平台详情](install.md#desktop-downloads)。

## 独立 Rust 服务器 {#standalone-server}

使用内置网页界面和插件的原生 `codenomad-rs` 归档包，无需 Node.js 即可运行 CodeNomad 独立服务器：

| 平台 | 独立 Rust 服务器（`codenomad-rs`） |
| --- | --- |
| Windows 10 或更高版本 | [ZIP，x64](release:server-windows-x64) |
| macOS 14+ | [归档包，Apple Silicon](release:server-macos-arm64) · [归档包，Intel](release:server-macos-x64) |
| Linux | [归档包，x64](release:server-linux-x64) · [归档包，arm64](release:server-linux-arm64) |

使用一条命令安装，之后可用 `codenomad-rs --upgrade` 更新。若 `latest-rune.json` 包含 SHA-256 摘要，安装脚本会据此校验归档：

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## 软件包管理器与独立服务器 {#package-managers}

WinGet 以 `NeuralNomadsAI.CodeNomad` 提供 CodeNomad 1.x。要在 Windows 上安装 CodeNomad 2.0，请在 [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) 选择已公开的 `v2.0.0-dev-*` 预览版，再运行其中的 `CodeNomad-Rune-windows-x64-<version>-setup.exe`。

若要将 CodeNomad 作为独立服务器运行并在浏览器中使用，请在主机上配合其 `public/` WebAssembly 界面包启动 `codenomad-rs`：

```sh
codenomad-rs serve --generate-token
```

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
