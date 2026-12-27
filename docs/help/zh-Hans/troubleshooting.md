# 故障排查

找到对应的消息或症状，然后按步骤操作。

## 文件夹打不开 {#opencode-runtime}

### 打开失败 · 检查文件夹或会话 {#opening-failed}

1. 检查该文件夹在运行 CodeNomad 的电脑上是否仍然存在。
2. 检查是否已安装 OpenCode：在 **设置 → OpenCode** 中，如果出现 **安装并启动 OpenCode**，请选择它。

未安装 OpenCode 时，打开项目会给出提示，并提供 **打开 OpenCode 设置**。在那里选择 **安装并启动 OpenCode**，随后项目会自动打开。

### 需要更新 OpenCode · 已安装 {version}，最低要求 {minimum} {#opencode-update-required}

选择 **打开 OpenCode 设置**，更新 OpenCode，然后选择 **重试**。参阅 [OpenCode 设置](opencode.md)。

### OpenCode 仍无响应 {#opencode-service}

1. 在 **设置 → OpenCode** 中选择 **检查状态和更新**。
2. 视出现的按钮，选择 **连接并继续** 或 **重启共享服务**。

[重启会中断所有已连接应用中的工作](opencode.md#maintenance)。

在 Windows 上，CodeNomad 无法运行安装在 WSL 中的 OpenCode：请[在 WSL 内运行 CodeNomad](opencode.md#execution-host)，或在 Windows 上安装 OpenCode。

## 缺少 Git {#git-and-workspaces}

**CodeNomad 无法使用 Git。** 在存放文件夹的电脑上[安装 Git](install.md#requirements)，然后选择 **文件 → 完全退出**，重新打开 CodeNomad。仅安装在 WSL 中的 Git 对 Windows 不算数。

**此文件夹不是 Git 仓库。** 如果需要工作树、更改和提交，请选择[**初始化 Git**](files.md#initialize-git)。没有它也可以对话。

如果某个工作树打不开，请直接打开它的文件夹。不要用强制删除来解决：你会丢失其中未提交的文件。

## 登录与连接 {#login-and-tls}

| 你看到的 | 处理方法 |
| --- | --- |
| **连接失败 · 检查地址和密码** | 检查服务器地址和密码，并确认服务器正在运行。 |
| **无法连接到此电脑上的服务器 · 请选择“文件 → 完全退出”，然后重新打开 CodeNomad** | 按提示操作。下次启动最长可能需要 1 分钟。如果该提示再次出现，请重启电脑。 |
| **重新登录 CodeNomad** | 输入用户名和密码，然后选择 **登录**。保持页面打开以保留草稿。 |
| **重新配对此设备** | 参阅[配对](#pairing)。 |
| **实例已断开连接** | 选择 **关闭标签页**，检查服务器，然后重新打开文件夹。 |
| 证书名称或信任错误 | 对照证书检查地址，并信任其签发者。如果 CodeNomad 生成的证书的密钥已更换，请重新配对。参阅[证书](remote-access.md#generated-certificates)。 |
| 连接被拒绝 | 检查地址、端口、HTTP 或 HTTPS 设置以及防火墙。 |

## 远程控制配对 {#pairing}

1. 在运行 CodeNomad 的电脑上[创建新链接](remote-control.md#start-and-pair)。
2. 在过期前，在另一台设备上打开它或扫描其二维码。每个链接只能使用一次。
3. 选择 **检查连接**。

已被撤销或长时间未使用的设备必须[重新配对](remote-control.md#re-pair)。

## 应用无法启动 {#desktop-launch}

### macOS 隔离 {#macos-quarantine}

macOS 可能在首次运行时阻止下载的版本。放行之前，请确认它来自官方发行版。

出现 **未打开** 提示后，打开 **系统设置 → 隐私与安全性**，为 CodeNomad 选择 **仍要打开** 并确认。或者移除隔离标记：

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

这无法修复损坏的下载，也不会让来源不明的文件变得安全。

### Linux 图形与 FUSE {#linux-graphics}

没有 FUSE 时，这样运行 AppImage（ARM 电脑上用 `arm64`）：

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

如果窗口打不开或一直空白，请检查显卡驱动（在 Debian 或 Ubuntu 上为 `libvulkan1` 和 `mesa-vulkan-drivers`），或尝试不使用显卡渲染：

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

从终端启动 AppImage 可阅读错误。检查文件是否与你的处理器匹配。参阅[在 Linux 上安装](install.md#linux-install)。

## CodeNomad 在浏览器中停止运行 {#web-crash}

**CodeNomad 已停止运行** 表示网页界面已崩溃。请选择 **重新加载**：正在进行的工作会在服务器上继续。如果再次发生，请附上消息下方显示的错误进行反馈。参见[日志与诊断](#diagnostics)。

## 插件、扩展或时间线缺失 {#providers-and-addons}

| 你看到的 | 处理方法 |
| --- | --- |
| 你添加的插件失败或显示 **未确认** | 在运行 OpenCode 的电脑上检查其名称、版本以及能否访问软件包注册源，然后在日志中搜索其提示框中的编号。被停用的插件也会显示 **未确认**。 |
| 已安装的扩展不见了 | 在[面板自定义](extensions.md)中启用它。 |
| **完整时间线暂不可用** | 选择 **重试**。 |

另请参阅[提供商](providers.md)和[集成](integrations.md)。

## 无法读取历史记录 {#history-and-requests}

- **无法读取历史记录：CodeNomad 必须与 OpenCode 运行在同一系统上。** 让 CodeNomad 运行在同一系统中，例如 WSL 内。
- **无法读取历史记录：请更新 CodeNomad 以支持此 OpenCode 版本。** [更新 CodeNomad](updates.md)。

在此之前，只显示最新的消息。

如果某次清理被取消或只完成了一部分，开始下一次之前请先阅读其进度：取消不会撤销已发出的操作。切勿编辑 OpenCode 的数据库。参阅[历史记录](history.md)。

## 日志与安全诊断 {#diagnostics}

- **设置 → OpenCode → 查看 OpenCode 日志** 显示日志末尾。**OpenCode 日志级别** 记录更多细节。
- **设置 → 信息 → 诊断** 提供 **报告错误**、**复制到剪贴板** 和 **下载 .txt**。

分享日志或报告之前，删除密码、配对链接、网络地址、私有路径和对话文字。参阅[报告错误](support.md#report-a-bug)。
