# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · **简体中文** · [한국어](README.ko.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## 面向开发者的原生 Rust OpenCode 工作区

**CodeNomad (`v2.1.2`)** 是一款基于 **Rust** 构建的 OpenCode 桌面、浏览器与移动端工作区，由 GPU 加速的原生界面与始终运行的独立 Rust 后端服务器（`codenomad-rs`）组成。单一 Rust 代码库覆盖 **Windows、macOS（Apple Silicon 与 Intel `x64`）、Linux、WebAssembly 浏览器、Android 与 iOS**，无需在 OpenCode 中安装任何插件，运行时也不需要 Node.js 或 npm。

> OpenCode 提供引擎，CodeNomad 提供工作区。

![CodeNomad 演示：递归任务、实时消息过滤、分栏 Git Diff、内置网页预览与原生桌面设置](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 界面（Classic 深色配色，示例数据）。*

[下载 CodeNomad](https://codenomad.neuralnomadsai.org/zh-Hans/download.html) · [中文帮助文档（10 种语言）](https://codenomad.neuralnomadsai.org/zh-Hans/) · [最新稳定版 v2.1.2](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) · [在 GitHub 阅读中文指南](help/zh-Hans/index.md)

---

## CodeNomad v2.1.2 的核心特性

- **零插件接入 OpenCode，常驻 Rust 服务器**：需要 **OpenCode `v2.6.7` 或更高版本**。智能体工具、任务、配额恢复与历史读取全部直接运行在 `codenomad-rs` 服务器内，无需在 OpenCode 中安装任何插件（首次启动会自动清理旧版插件文件）。只要主机保持开机，关闭桌面窗口后智能体与任务仍会继续运行；服务器重启后窗口会自动重连并保留草稿、打开的文件与对话框。
- **单窗口多后端工作区与远程控制（Remote Control）**：在同一个窗口的标签页中并排打开本地项目与多台已配对远程服务器上的仓库，新建项目、克隆、临时标签与设置均自动归属当前标签所在的服务器。支持通过端到端加密的 [OpenTunnel](https://github.com/anomalyco/opentunnel) 中继开启**远程控制**（无需开放入站端口、密码或 VPN），也支持局域网或 Tailscale **直接 HTTPS 配对**（主机在证书到期前升级至 `2.1.2` 后，30 天证书续期可保持设备配对；可在**设置 → 远程访问**管理或撤销设备）。
- **递归任务（Missions）与节点视图**：把单个对话装不下的长周期工作交给协调者智能体，自动拆分为带依赖关系的子任务并委派给原生 OpenCode 会话。支持实时**节点视图**、**剧本**（`custom`、`debug`、`wayfinder`、`delivery`、`compare`）、定时循环计划、事件触发运行与结构化报告。
- **直通（Direct）与 Telegram / Discord / Slack 聊天桥接**：在**直通**面板集中处理智能体发来的简短汇报与问题表单，支持 Markdown 以及图片/文件附件（单条最多 10 个文件、总计 20 MiB）。可在**设置 → 聊天**统一配置 **Telegram、Discord 或 Slack** 机器人桥接（支持 10 种应用显示语言），无需公网地址或开放端口，随时随地回复智能体。
- **语音输入、实时听写与语音通话**：在**设置 → 提供商 → 语音**统一配置语音服务。支持桌面端与移动端的实时语音通话（Gemini Live / OpenAI Realtime）、回复朗读、OpenAI `gpt-live-transcribe` 实时流式听写、Windows 语音键入、Android 12+ 设备端系统听写，以及桌面端离线本地 Hex 听写。
- **多项目、全历史搜索与 Git 工作树**：支持嵌套会话家族、对话分支、JSON 对话导入导出、跨项目与跨工作树全量历史检索、带预览的时间轴跳转、Git 工作树创建与切换、行内与分栏 Diff、`/btw` 侧边提问、模型配额自动重试与账号轮换，且默认将 `.codenomad/design/` 排除在 Git 之外。
- **每标签独立网页预览、面板扩展与 SideCars**：每个标签页拥有独立的网页预览地址与尺寸（即使两个标签打开同一对话），并可从已配对的远程设备打开主机预览。在 Windows（WebView2）、macOS（WKWebView）、Linux（X11/XWayland 下的 WebKitGTK 4.1）和 Android WebView 上提供内嵌原生浏览器预览；支持沙箱化 JS/TS 右侧面板扩展（含 **Design**）与受信任的 Web 工具 **SideCars**。
- **面向开发者的定制体验**：支持多窗口独立标签与草稿、切换对话或重启后精准恢复阅读位置、命令面板、自定义快捷键、多套内置与自定义浅色/深色配色、10 种界面语言，以及针对中文/CJK 字体与 Linux X11 输入法（`fcitx5`、`rime`）的适配。

---

## 快速开始

### 桌面端与移动端应用

前往[中文下载页](https://codenomad.neuralnomadsai.org/zh-Hans/download.html)或 [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) 下载最新稳定版（`v2.1.2`）。预览版（`vX.Y.Z-dev-*`）与 Alpha 版本也在同一 Releases 页面发布。

| 平台 | 安装包 | 架构 | 说明 |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | 单用户安装程序，Windows 10 及以上，WebView2 预览 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`)、Intel (`x64`) | 解压得到 `CodeNomad.app`，WKWebView 预览（macOS 14+ 支持按配置隔离） |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64、arm64 | x64 构建于 Ubuntu 22.04（glibc 2.35+），arm64 构建于 Ubuntu 24.04（glibc 2.39+），X11/XWayland 下支持 WebKitGTK 4.1 预览 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0（API 26）及以上；已签名 APK，内置二维码扫描与应用内更新 |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 及以上；未签名包，需自签侧载安装 |

**软件包管理器安装：**

- **Windows（WinGet，`2.1.2`）**：

```powershell
winget install NeuralNomadsAI.CodeNomad
```

- **Arch Linux（AUR，社区维护）**：安装 [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin)（`x86_64`）。

**Linux AppImage 启动：** 请先安装发行版的 GTK 3 与 WebKitGTK 4.1 运行库，然后运行（将文件名替换为实际下载的版本）：

```bash
appimage=./CodeNomad-linux-x64-2.1.2.AppImage
chmod +x "$appimage"
"$appimage"
```

在无 FUSE 环境（例如容器）中，请使用 `--appimage-extract-and-run` 启动。桌面安装包已内置 `CodeNomad`、`codenomad-rs` 与 WebAssembly 网页端资源（`public/`），支持应用内签名更新，无需安装 Node.js 或 npm。

如果你使用 **Intel Mac (`macos-x64`)**，请参阅专门的 [Intel Mac 迁移与使用指南](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)。

### 独立服务器（`codenomad-rs`）

在任意主机上运行 `codenomad-rs`，即可通过桌面应用、WebAssembly 浏览器或 Android/iOS 手机客户端连接。

**一键安装**（默认安装最新稳定版 `codenomad-rs` 与 `public/` WebAssembly 资源）：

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

隧道就绪后，终端会输出一次性配对链接与二维码。后续可使用 `codenomad-rs pair` 配对新设备，或使用 `codenomad-rs --upgrade` 原地升级。若需本地引导令牌或直接局域网 HTTPS，请运行 `codenomad-rs serve --generate-token`。完整参数与 TLS 配置请参阅[独立服务器指南](help/zh-Hans/server.md)。

---

## 环境要求与 OpenCode V2

- **[OpenCode V2](https://opencode.ai/v2/docs/)**：需要 **2.6.7** 或更高版本。可通过首次启动向导或**设置 → OpenCode** 安装管理，或在主机上运行 `codenomad-rs opencode install`。CodeNomad 与终端共享同一个 OpenCode 服务：关闭标签、窗口或选择**文件 → 完全退出**（停止 `codenomad-rs`）都不会终止 OpenCode 本身。
- **[Git](https://git-scm.com/downloads)**：需在 CodeNomad 后端的 `PATH` 中可用，用于仓库操作、Diff 与工作树管理（Windows 上仅安装于 WSL 的 Git 不适用于 Windows 后端）。未安装 Git 时，CodeNomad 仍可以纯目录模式打开本地文件夹并运行对话。
- **无需 Node.js / npm**：桌面发行版与独立服务器运行时均不依赖 Node.js。

---

## SideCars

SideCars 允许你在 CodeNomad 的标签页中直接打开运行于服务器主机回环地址（`127.0.0.1:<port>`）上的受信任 Web 工具（例如 OpenVSCode Server 或 `ttyd`）。启动本地服务后，在**设置 → SideCars** 中添加即可。本地 SideCars 拥有与应用相同的访问权限，请仅添加受信任的服务。浏览器预览与自动化说明请参阅 [Browser Automation](../dev-docs/BROWSER_AUTOMATION.md)。

---

## 常见问题排查

<details>
<summary><strong>macOS 提示“CodeNomad.app 已损坏，无法打开”</strong></summary>

这是未公证归档触发的 macOS Gatekeeper 隔离标记。确认下载来源后，清除隔离属性：

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

在 Intel Mac 上首次启动时，请同时检查 **系统设置 → 隐私与安全性**。
</details>

<details>
<summary><strong>Linux：无 FUSE 环境或 WebKitGTK 预览异常</strong></summary>

无 FUSE 环境启动：

```bash
./CodeNomad-linux-x64-2.1.2.AppImage --appimage-extract-and-run
```

嵌入式 WebKitGTK 预览需要在 X11 或 XWayland 会话下运行。如遇到 NVIDIA DMA-BUF/GBM 渲染问题，可尝试：

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-linux-x64-2.1.2.AppImage
```
</details>

---

## 从源码构建与参与贡献

CodeNomad 以 Rust 为核心构建（源码构建需 Rust `1.99.1`、Git 及对应平台依赖；独立服务器位于 [`packages/server-rs`](../packages/server-rs)）。完整的桌面端、WebAssembly 与移动端构建及测试流程请参阅 [BUILD.md](../BUILD.md) 和 [CONTRIBUTING.md](../CONTRIBUTING.md)。

---

## 延伸阅读与技术资源

- [CodeNomad 产品首页与文档（10 种语言）](https://codenomad.neuralnomadsai.org/) · [简体中文文档](https://codenomad.neuralnomadsai.org/zh-Hans/)
- [最新稳定版下载（GitHub Releases）](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)
- [CodeNomad 2.1 架构与基准测试：零插件设计与常驻 Rust 服务器](https://neuralnomadsai.org/blog/codenomad-2-1-zero-plugin-architecture-and-benchmarks/)
- [CodeNomad vs OpenCode Desktop 对比指南](https://neuralnomadsai.org/compare/codenomad-vs-opencode-desktop/)
- [Intel Mac (`macos-x64`) 使用 OpenCode 与 CodeNomad 指南](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)
- [稳定版完整更新日志（Changelog）](https://neuralnomadsai.org/changelog/)

---

## 社区

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**由 [Neural Nomads](https://neuralnomadsai.org) 用 ♥ 构建** · [MIT 许可证](../LICENSE) · [隐私政策](../PRIVACY.md) · [代码签名政策](../CODE_SIGNING.md)
