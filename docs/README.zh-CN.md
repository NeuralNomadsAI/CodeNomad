# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · **简体中文** · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## 面向开发者的纯 Rust OpenCode 原生客户端

**CodeNomad 2.0** 是一款基于 **Rust** 构建的 OpenCode 桌面、浏览器与移动端工作区，将 OpenCode 团队的 [Rune](https://github.com/anomalyco/rune) GPU 渲染界面框架与独立的 `codenomad-rs` 后端服务合二为一。一套 Rust 代码覆盖 **Windows、macOS、Linux、WebAssembly 浏览器、原生 Android 与 iOS**，无需 Electron、Chromium 外壳或 Node.js 运行时开销：启动极快、内存占用极低，在大规模长对话与多项目并行场景下依然流畅。

> OpenCode 提供引擎，CodeNomad 提供工作区。

![CodeNomad 2.0 快速演示：递归 Missions、实时消息内容过滤、分栏 Git Diff、内置 Web 预览与原生桌面设置](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 2.0 界面（Classic 深色主题，示例数据）。*

[下载 CodeNomad](https://codenomad.neuralnomadsai.org/zh-Hans/download.html) · [用户帮助（10 种语言）](https://codenomad.neuralnomadsai.org/zh-Hans/) · [在 GitHub 阅读中文指南](help/zh-Hans/index.md)

---

## CodeNomad 2.0 的核心优势

- **⚡ 基于 Rune 的纯 Rust 原生架构**：GPU 加速原生界面与独立 Rust 后端（`codenomad-rs`），同一套代码编译至桌面端、WebAssembly、Android 与 iOS。启动迅速、内存占用低，运行时完全不依赖 Node.js 或 npm。
- **🌐 单窗口真正的多后端工作区**：在同一个窗口的标签页中，将本地仓库与任意多台已配对远程服务器上的项目并排打开。支持直接 HTTPS 配对，或通过 [OpenTunnel](https://github.com/anomalyco/opentunnel) 中继一键开启**远程控制**，无需开放入站端口或配置 SSH 隧道；可直接在**设置**中管理已配对的独立服务器，并在本地与远程后端间统一使用内置预览、SideCars、面板扩展与实时语音。
- **🧭 递归 Missions（v3）**：将长周期复杂任务交给无头、感知依赖关系的任务树；协调器与子 Mission 会将有界任务委派给原生 OpenCode 会话，支持 Playbooks（`custom`、`debug`、`wayfinder`、`delivery`、`compare`）、定时循环计划、事件触发运行、会话挂载、重新归属父级以及结构化证据报告。
- **🧠 大规模多项目、全历史搜索与 Git worktree**：按项目标签轻松管理数百个仓库与数千条会话；支持嵌套会话家族浏览、对话分支、跨项目与跨 worktree 的全量历史检索、带预览的时间轴快速跳转、Git worktree 创建与切换、会话家族跨检出目录迁移，以及工作区内直接审查 Diff。
- **💬 丰富的对话渲染与配额容错**：支持 Markdown、代码语法高亮、行内与分栏 Diff、Code Mode 文件变更与嵌套输出、Mermaid 图表、可缩放图片预览、`/btw` 侧边提问，以及通用模型服务商配额重置自动重试与账号轮换。
- **🧩 沙箱化 JS/TS 面板扩展与 SideCars**：在桌面端和浏览器端均可从 `CodeNomad-Panels` 目录或本地开发目录安装右侧面板扩展（含 **Design**），支持将面板拆分为独立浮动窗口、通过 `panelBundle` 与 `plugin.data`/`plugin.actions` 承载第三方 OpenCode 插件界面、流式传输二进制 3D 视口，并将受信任的本地或远程 Web 工具作为 SideCars 打开。
- **🔎 Agent 驱动的原生浏览器预览**：允许 Agent 在 Windows（WebView2）、macOS（WKWebView）、Linux（X11/XWayland 下的 WebKitGTK 4.1）和 Android WebView 的内嵌原生浏览器中打开、检查、执行脚本和上传文件，兼容固定证书的 HTTPS 服务。
- **🎙️ 语音输入与实时语音对话**：在本地与已保存的远程服务器上均可语音听写提示词、朗读回复并进行实时语音交互。
- **⌨️ 高度可定制**：支持独立标签与草稿的多窗口配置、命令面板、自定义快捷键、17 套内置及自定义浅色/深色配色、应用图标会话状态指示，以及包含简体中文与 RTL 在内的 10 种界面语言。

---

## 快速开始

### 🖥️ 桌面端与移动端应用

前往[中文下载页](https://codenomad.neuralnomadsai.org/zh-Hans/download.html)或 [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) 下载最新稳定版。Preview（`vX.Y.Z-dev-*`）与 Alpha（`vX.Y.Z-alpha-*`）预览版同样发布在 Releases 页面。

| 平台 | 安装包 | 架构 | 说明 |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | 单用户安装程序，Windows 10 及以上，WebView2 预览 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`)、Intel (`x64`) | 解压得到 `CodeNomad.app`，WKWebView 预览（macOS 14+ 支持按配置隔离） |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64、arm64 | x64 构建于 Ubuntu 22.04（glibc 2.35+），arm64 构建于 Ubuntu 24.04（glibc 2.39+），X11/XWayland 下支持 WebKitGTK 4.1 预览 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0（API 26）及以上；远程客户端，支持应用内更新，连接运行中的 `codenomad-rs` 后端 |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 及以上；未签名包，需自签侧载安装 |

受支持的桌面端与 Android 安装支持原地自动更新，并通过内置公钥校验更新包签名（详见 [Desktop updates](../dev-docs/TAURI_UPDATER.md#rune)）。

在 Linux 上启动前请先安装系统发行版的 GTK 3 与 WebKitGTK 4.1 运行库：

```bash
appimage=./CodeNomad-linux-x64-2.0.0.AppImage
chmod +x "$appimage"
"$appimage"
```

在无 FUSE 环境（例如容器）中，可使用 `--appimage-extract-and-run` 启动。

桌面安装包已内置 `CodeNomad`、`codenomad-rs`、随附 OpenCode 插件与 WebAssembly 网页端资源（`public/`），无需安装 Node.js 或 npm。首次启动时会自动检测 OpenCode，并在需要时提供引导安装。

**从 CodeNomad 1.x 升级：** CodeNomad 2.0 会保留并导入现有桌面标签与配置，自动将 Missions 迁移至 v3，并在连接时更新随附 OpenCode 插件。

### 💻 独立服务器（`codenomad-rs`）

在任意主机上运行 `codenomad-rs`，即可通过桌面端（与本地项目同窗口分标签并排使用）、WebAssembly 浏览器或 Android/iOS 原生客户端连接。

**一键安装**：

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**无头远程控制**（无需密码、无需开放入站端口）：

```bash
codenomad-rs serve --remote-control
```

隧道就绪后终端会打印一次性配对链接与二维码。使用 `codenomad-rs pair` 可配对更多设备，使用 `codenomad-rs --upgrade` 可原地升级独立服务器。完整参数与 TLS 配置请参阅[独立服务器指南](help/zh-Hans/server.md)。

---

## 环境要求

- **[OpenCode V2](https://opencode.ai/v2/docs/)**：最低 **2.4.2**，推荐 **2.6.3** 及以上。可通过桌面端向导安装，或在服务器主机上提供兼容 CLI。
- **[Git](https://git-scm.com/downloads)**：需在 CodeNomad 后端的 `PATH` 中可用，用于仓库识别、Git Diff 与 worktree 管理。未安装 Git 时，CodeNomad 仍可以纯目录模式打开本地文件夹并运行对话。

---

## 源码构建

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

更多打包与贡献流程请参阅 [BUILD.md](../BUILD.md) 和 [CONTRIBUTING.md](../CONTRIBUTING.md)。

---

## 社区

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**由 [Neural Nomads](https://neuralnomadsai.org) 用 ♥ 构建** · [MIT 许可证](../LICENSE) · [隐私政策](../PRIVACY.md) · [代码签名政策](../CODE_SIGNING.md)