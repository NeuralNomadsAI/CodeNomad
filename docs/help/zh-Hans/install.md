# 安装 CodeNomad

安装内置 `codenomad-rs` 的桌面应用，使用[移动客户端](mobile.md)连接运行中的主机，或运行[独立服务器](server.md)。共享服务及历史由 OpenCode 管理。

## 桌面下载 {#desktop-downloads}

1. 打开[下载页面](download.md)或 [GitHub 发行版](https://github.com/NeuralNomadsAI/CodeNomad/releases)。
2. 选择与你的操作系统和处理器匹配的软件包。
3. 运行安装程序、解压压缩包，或为 AppImage 赋予可执行权限，然后启动 CodeNomad。

| 平台 | 软件包 | 架构 | 平台说明 |
| --- | --- | --- | --- |
| Windows | 安装程序（`CodeNomad-windows-x64-<version>-setup.exe`） | x64 | Windows 10 或更高版本；内嵌预览使用 WebView2。 |
| macOS | 压缩包（`CodeNomad-macos-<arch>-<version>.app.tar.gz`） | Apple Silicon (`arm64`)、Intel (`x64`) | 解压得到 `CodeNomad.app`；内嵌预览使用 WKWebView（macOS 14+ 支持按配置文件隔离存储）。 |
| Linux | AppImage（`CodeNomad-linux-<arch>-<version>.AppImage`） | x64、arm64 | 在 Ubuntu 22.04（`x64`，glibc 2.35+）和 Ubuntu 24.04（`arm64`，glibc 2.39+）上构建；需要 Vulkan/OpenGL 驱动和 WebKitGTK 4.1 以支持内嵌预览。 |
| Android | 签名 APK（`CodeNomad-android-arm64-<version>.apk`） | arm64 | Android 8.0（API 26）或更高版本；连接到运行中的 CodeNomad 主机的远程客户端（参阅[移动访问](mobile.md#android-app)）。 |
| iPhone、iPad | 未签名应用(`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 或更高版本;通过使用你的 Apple 帐户签名的侧载工具安装;远程客户端(参见[移动访问](mobile.md#ios-app))。 |

桌面发行版捆绑了原生桌面应用、原生 `codenomad-rs` 后端和 WebAssembly 浏览器包，因此运行它们无需安装 Node.js 或 npm。不附带 Git。Windows、macOS 和 Linux 桌面端均支持智能体原生浏览器自动化；macOS 和 Linux 使用 WebKit 预览，其像素密度和输入受引擎限制。在 Linux 上，嵌入式预览需要 X11 窗口；不支持原生 Wayland 窗口。参阅[浏览器预览](browser-sidecars.md#signins-automation)。

已验证的下载若在启动时被阻止，请参阅[平台故障排查](troubleshooting.md#desktop-launch)。切勿仅为绕过警告而运行不可信的压缩包。

## 在 Linux 上安装 {#linux-install}

在下载的 AppImage 所在文件夹中，替换为实际架构（`x64` 或 `arm64`）和版本号：

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

如果 FUSE 不可用，请使用 AppImage 的解压运行模式：

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux 图形驱动或 FUSE 启动问题请参阅 [Linux 图形与 FUSE](troubleshooting.md#linux-graphics)。

## 要求 {#requirements}

| 要求 | 必须可用的位置 | 当前要求 |
| --- | --- | --- |
| OpenCode CLI | 所选执行主机，适用时包括所选 WSL 发行版 | 最低 **2.6.7**。更新版本或自定义版本只要提供 CodeNomad 所需的功能即可使用。读取历史记录和执行清理要求 CodeNomad 与 OpenCode 位于同一系统。 |
| Git | CodeNomad 后端账户的 `PATH` | 仓库身份识别、Git 操作和工作树必需。CodeNomad 不附带 Git。 |
| 工作区文件夹 | 后端可访问的磁盘 | 显式打开的物理文件夹，而非远程浏览器或手机推断出的设备本地文件夹。 |
| 构建工具链 *(仅源码构建)* | 构建主机 | Rust `1.99.1`、Git，以及用于打包和帮助脚本且固定在 `.opencode-bun` 中的 OpenCode 内置 Bun；参阅[从源码构建](support.md#build-from-source)。桌面发行版、独立 `codenomad-rs` 二进制文件和源码构建不需要 Node.js 或 npm。 |

Windows 上，请安装 [Git for Windows](https://gitforwindows.org/)，并启用命令行/第三方访问。用户可写的按用户安装即可。macOS/Linux 上，请使用 [Git 平台说明](https://git-scm.com/downloads)。

更改 `PATH` 后，请完全退出并重新启动桌面应用，或以目标账户重启独立后端。重新加载浏览器不会更新后端环境。仅在 WSL 内可用的 Git 不满足 Windows 后端的 Git 要求。

没有 Git 时，仍可打开物理文件夹并使用仅目录模式的对话，包括请智能体协助安装。仓库/工作树操作仍不可用；会话访问仅限该文件夹。智能体执行主机可能不同于后端主机，因此应为后端安装 Git，而非仅为智能体的 Shell 安装。

## 首次启动时选择 OpenCode {#first-launch}

1. 在设置流程中，选择兼容的现有可执行文件，或使用提供的 OpenCode 安装操作。
2. 打开项目前确认运行时状态。
3. 返回 **设置 → OpenCode**，分别管理可执行文件、安装和共享服务。

CodeNomad 优先使用 `PATH` 中兼容的可执行文件，也支持显式选择。如果 `PATH` 启动的是较旧的 OpenCode，设置流程会在确认后替换通过 npm 安装的 OpenCode 1.x；对于以其他方式安装的版本，则会在其旁边为 CodeNomad 安装 OpenCode 2，且绝不修改原安装；参阅 [OpenCode 设置](opencode.md#select-cli)。安装/更新 CLI 不会静默重启已运行的共享服务。重启/重新加载的影响、WSL 和会话环境请参阅 [OpenCode 设置](opencode.md)。

## 改用浏览器 {#browser-install}

在主机上安装 Git 和 OpenCode，然后按照[服务器启动流程](server.md)，使用 `codenomad-rs` 可执行文件及其 `public/` WebAssembly 界面包。在主机上使用打印的环回 HTTP 地址；在其他设备上使用隧道或直接 HTTPS 配对链接。使用时请保持后端运行。

端口、绑定和 TLS 请参阅[直接访问](remote-access.md)。无需开放入站端口即可配对设备，请使用[远程控制](remote-control.md)。开发和打包命令请参阅[源码构建](support.md#build-from-source)。

## 从 CodeNomad 1.x 升级 {#upgrade-v1}

CodeNomad 2 会在不删除用户数据的前提下导入现有标签页与配置。从 2.1 起，任务会自动迁移到 CodeNomad 服务器。在 Windows 上，安装程序会干净替换现有的 1.x 安装及快捷方式；如曾使用便携版 1.x 压缩包，请在 CodeNomad 2 正常运行后手动删除。
