# 安装 CodeNomad

安装应用，确认 OpenCode 已就绪，然后打开第一个文件夹。适用于你系统的文件见[下载](download.md)。

**只需要服务器及其网页界面**？请直接前往[独立服务器](server.md)。

## 安装应用 {#desktop-downloads}

| 你的系统 | 操作 |
| --- | --- |
| Windows | 运行安装程序。 |
| macOS | 解压压缩包，打开 `CodeNomad.app`。如果 macOS 阻止打开，请参阅[桌面启动问题](troubleshooting.md#desktop-launch)。 |
| Linux | [为 AppImage 添加可执行权限](#linux-install)，然后运行。 |
| Android | [安装 APK](mobile.md#android-app)，然后与运行 CodeNomad 的电脑配对。 |
| iPhone、iPad | 需要 iOS 16 或更高版本。[侧载应用](mobile.md#ios-app)，然后以同样方式配对。 |

在 Windows、macOS 和 Linux 上，应用内置 CodeNomad 服务器，无需 Node.js 或 npm。OpenCode 和 Git 需单独安装。[网页预览和智能体浏览器操作](browser-sidecars.md#signins-automation)在不同系统上有所差异。

## 在 Linux 上安装 {#linux-install}

在下载文件所在的文件夹中运行以下命令，换成实际的处理器架构（`x64` 或 `arm64`）和版本号：

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

没有 FUSE 时，这样运行：

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

遇到显示或 FUSE 错误，请参阅 [Linux 图形与 FUSE](troubleshooting.md#linux-graphics)。

## 首次启动 {#first-launch}

1. **检查 OpenCode。** 打开 **设置 → OpenCode**。如果缺少 OpenCode，选择 **安装并启动 OpenCode**。如果现有版本低于 2.6.7，使用那里提供的更新或替换操作。
2. 如果还没有 Git，请**安装 Git**（见[所需条件](#requirements)）。
3. 在 **设置 → 提供商** 中**连接模型提供商**：见[连接提供商](providers.md#connect)。
4. **打开文件夹。** 在空白标签页的 **浏览** 下选择 **此电脑**，选中项目文件夹，然后选择 **打开**。

然后选择 **新建会话**，开始一个[对话](conversations.md)。

如果因 OpenCode 版本过旧而无法打开文件夹，请选择 **打开 OpenCode 设置**，完成更新，然后选择 **重试**。要指定某个安装版本或重启 OpenCode 服务，请参阅 [OpenCode 设置](opencode.md)。

## 所需条件 {#requirements}

- **OpenCode 2.6.7 或更高版本**，安装在存放文件夹的电脑上。更新的[版本](opencode.md#versions)同样可用。
- **Git**，安装在同一台电脑上并位于其 `PATH` 中，用于工作树、更改和提交。CodeNomad 不附带 Git。没有它仍然可以[与智能体交谈](projects.md#initialize-git)。

在 Windows 上安装 Git，请使用 [Git for Windows](https://gitforwindows.org/)，并允许从命令行和其他软件中使用。仅安装在 WSL 内的副本不算。在 macOS 和 Linux 上，按照 [Git 的说明](https://git-scm.com/downloads)操作。

在 Windows 上，安装 Git 或更改 `PATH` 后，选择 **设置 → 信息 → 故障排查 → 重启服务器**。在 macOS 和 Linux 上，装在 `PATH` 已有文件夹中的 Git 无需重启；更改 `PATH` 后，在同一处选择 **停止服务器**，注销电脑并重新登录，然后打开 CodeNomad。

如需自行编译 CodeNomad，请参阅[从源码构建](support.md#build-from-source)。

## 改用浏览器 {#browser-install}

在没有桌面应用的服务器上，运行[独立服务器](server.md)，并在同一台机器上安装 OpenCode 和 Git。要从另一台设备访问运行 CodeNomad 的电脑，请使用[远程控制](remote-control.md)或[直接访问](remote-access.md)。

## 从 CodeNomad 1.x 升级 {#upgrade-v1}

CodeNomad 2 会接管你的桌面标签页和设置，不会删除数据。在 Windows 上，安装程序会关闭正在运行的 1.x，然后替换它及其快捷方式：请先保存工作。便携版 1.x 文件夹请在 CodeNomad 2 正常工作后自行删除。

从 2.0.x 升级，请阅读[从 CodeNomad 2.0.x 更新](updates.md#from-2-0)。
