# 下载 CodeNomad

免费开源（MIT）的桌面应用（支持 Windows、macOS 和 Linux）以及远程 Android 应用。它连接到你的 OpenCode 服务；请先查看[要求](install.md#requirements)。

## 桌面和 Android 应用 {#desktop}

{{release}}

{{download-button}}

| 平台 | Rune（新原生） | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 或更高版本 | [安装程序，x64](release:rune-windows-x64) | [安装程序，x64](release:tauri-windows-x64) | [ZIP，x64](release:electron-windows-x64) |
| macOS — Rune 和 Tauri 14+；Electron 13.5+ | [归档包，Apple Silicon](release:rune-macos-arm64) · [归档包，Intel](release:rune-macos-x64) | [ZIP，Apple Silicon](release:tauri-macos-arm64) · [ZIP，Intel](release:tauri-macos-x64) | [ZIP，Apple Silicon](release:electron-macos-arm64) · [ZIP，Intel](release:electron-macos-x64) |
| Linux（在 Ubuntu 24.04 上测试） | [AppImage，x64](release:rune-linux-x64) · [AppImage，arm64](release:rune-linux-arm64) | [AppImage，x64](release:tauri-linux-x64) | [Debian 软件包，x64](release:electron-linux-x64) |
| Android 8.0（API 26）或更高版本 | [已签名 APK，arm64](release:rune-android-arm64) | — | — |

三种桌面构建提供相同的工作区，并在 Windows、macOS 和 Linux 上支持代理原生浏览器自动化。Rune 是新的原生 Rust 应用（内置无需 Node.js 运行时的 `codenomad-rs` 后端，并提供 Linux arm64 和远程 Android APK）；Rune 和 Tauri 可在应用内安装更新，Electron 通过下载新版本更新。macOS/Linux 上的 Rune 和 Tauri 使用原生 WebKit 预览，其像素密度和输入受引擎原生限制。[比较构建](install.md#desktop-downloads)。

## 独立 Rust 服务器 {#standalone-server}

使用内置网页界面和插件的原生 `codenomad-rs` 归档包，无需 Node.js 即可运行 CodeNomad 独立服务器：

| 平台 | 独立 Rust 服务器（`codenomad-rs`） |
| --- | --- |
| Windows 10 或更高版本 | [ZIP，x64](release:server-windows-x64) |
| macOS 14+ | [归档包，Apple Silicon](release:server-macos-arm64) · [归档包，Intel](release:server-macos-x64) |
| Linux | [归档包，x64](release:server-linux-x64) · [归档包，arm64](release:server-linux-arm64) |

使用单行命令安装（按 `latest-rune.json` 校验 SHA-256），之后可通过 `codenomad-rs --upgrade` 原地更新：

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## 软件包管理器 {#package-managers}

在 Windows 上，winget 可安装 Rune 构建或 Tauri 构建：

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

若要将 CodeNomad 作为独立服务器运行并在浏览器中使用，请在装有 Node.js 24 的主机上通过 npm 启动：

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

[独立服务器](server.md#run)页面介绍首次登录、全局安装、地址和认证；[要求](install.md#requirements)列出了 Node.js、Git 和 OpenCode。

## 安装与首次启动 {#verify-and-install}

请仅从本页或[官方发行版本](https://github.com/NeuralNomadsAI/CodeNomad/releases)下载，切勿仅为绕过警告而运行不可信的压缩包。

- **Linux**：为 AppImage 添加可执行权限（Rune x64/arm64 或 Tauri x64），或安装 Electron 的 Debian 软件包；参阅[在 Linux 上安装](install.md#linux-install)。
- **macOS**：如果 macOS 阻止首次启动，请参阅 [macOS 隔离](troubleshooting.md#macos-quarantine)。
- **Android**：安装已签名 Rune APK 并与运行中的 CodeNomad 主机配对；参阅[移动端与 PWA](mobile.md)。
- **所有平台**：按[要求](install.md#requirements)中所列安装 Git 和兼容的 OpenCode CLI，然后[在首次启动时选择 OpenCode](install.md#first-launch)。其他启动问题请参阅[故障排查](troubleshooting.md#desktop-launch)。

## 支持开发 {#support-development}

[赞助 CodeNomad](sponsor.md)页面说明了赞助为何重要以及如何处理。

{{funding}}
