# 故障排查

## 桌面启动问题 {#desktop-launch}

### macOS 隔离 {#macos-quarantine}

macOS 可能阻止处于隔离状态的应用首次启动，例如该构建未经过 Apple 公证。允许运行前请与官方发布核对归档。

1. 检查下载来源和已安装应用路径。
2. 如果应用安装在 `/Applications/CodeNomad.app`，请移除其隔离属性：

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. 再次启动。对于 **Not Opened** 消息，也可以在启动被阻止后，在 **System Settings → Privacy & Security** 中为 CodeNomad 选择 **Open Anyway**，并用管理员密码确认。

这会更改该应用的 macOS 隔离属性。不会修复损坏下载，也不会使未知二进制变可信。

### Linux 图形与 FUSE {#linux-graphics}

如果 AppImage 因 FUSE 不可用而无法挂载，请使用解压运行模式（在 ARM64 主机上替换为 `arm64`）；参阅 [Linux 安装](install.md#linux-install)：

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

若 Linux 窗口无法打开或显示空白，请检查显卡驱动。Debian 或 Ubuntu 上可按需安装 Vulkan 加载器和 Mesa 驱动（`libvulkan1`、`mesa-vulkan-drivers`）。若要排查 GPU 启动问题，可用 CPU 优先设置启动：

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

符合条件的不透明窗口会使用 CPU 渲染，直到某帧需要 GPU 专属功能。透明窗口仍可能使用 GPU。若本地 `codenomad-rs` 无法启动，请在终端运行 AppImage，查看错误并检查系统架构及 glibc 版本。

## Git 与工作区可用性 {#git-and-workspaces}

1. 检查后端账户 `PATH` 中的 Git，而非仅检查智能体 Shell 内的 Git。
2. 缺少时为该主机/账户安装 Git，然后重启 CodeNomad 后端以继承更新环境。
3. 重新打开/刷新工作区并检查仓库状态。

没有 Git 时仍可使用仅目录对话；工作树和 Git 控件不可用。Windows 上只在 WSL 内安装 Git 不足以满足 Windows 后端。没有仓库的已知文件夹可显示**初始化 Git**；缺少 Git 可执行文件是不同情况，必须先修复。参阅[要求](install.md#requirements)和[文件](files.md)。

无法验证所属工作树或对话位置时，请显式打开其物理文件夹，而非尝试任意路径或编辑原生存储。强制移除工作树可能销毁未提交文件；不要用它修复连接。

## OpenCode 运行时与 WSL {#opencode-runtime}

如需覆盖环境变量，请使用 **高级 → 环境变量**。

1. 打开 **设置 → OpenCode**。在 **OpenCode 版本** 中检查已安装版本和服务状态，再在 **OpenCode 可执行文件** 中检查所选可执行文件。
2. 缺少必需运行时时，使用受支持安装/更新操作。当前最低版本：**2.6.7**。
3. 已安装 CLI 与运行服务不同时，显式决定是否重启共享服务。

未安装 OpenCode 时，打开项目会给出提示，并提供 **打开 OpenCode 设置**。在那里选择 **安装并启动 OpenCode**，随后项目会自动打开。

当 OpenCode 低于最低版本时，打开项目会显示两个版本，并提供 **打开 OpenCode 设置**。更新后，同一条消息会提供 **重启共享服务**，随后项目会自动打开。

**故障排查** 下的 **重启 OpenCode 服务** 会立即重启。重启会中断所有已连接客户端的工作，并保留会话历史。**重新加载 OpenCode 配置** 也会立即执行；它会保留进程、重建已加载的位置，并取消待处理的问题和权限请求。执行任一操作前，请安排工作中断。

对于 WSL 可执行文件，确认目标发行版和 Windows localhost 转发。服务生命周期在 Linux 内运行；CodeNomad 仍须从 Windows 访问其回环端点。切勿从 Windows 编辑服务注册/数据库或向猜测的 Linux 进程 ID 发送信号。

## 登录、TLS 与直接连接 {#login-and-tls}

| 症状 | 安全检查与恢复 |
| --- | --- |
| **重新登录 CodeNomad** | 通过环回 HTTP 访问时，输入凭据并选择 **登录**。若为配对连接，请[重新配对](remote-control.md#re-pair)。保持页面打开以保留草稿。 |
| 服务器不可达 | 确认后端运行，使用打印地址/实际端口。 |
| 证书名称/信任错误 | 在浏览器中，确认 IP 或主机名与证书的 SAN 匹配，并信任签发证书的 CA。在 CodeNomad 中，如果固定的生成证书发生变化，请使用新链接重新配对。参见[生成的本地 CA](remote-access.md#generated-certificates)。 |
| 直接连接被拒绝 | 检查实际 HTTP/HTTPS 绑定、防火墙和路由。 |

运行时密码必须每次后端启动都提供；通过设置保存的密码会持久保留。参阅[安全](security.md)、[TLS/绑定规则](remote-access.md)和[服务器参考](server.md)。

## 远程控制配对 {#pairing}

1. 在主机上为原连接创建新链接（[远程控制](remote-control.md#start-and-pair)或[直接 HTTPS](remote-control.md#direct-https)）。请在链接过期前扫描二维码，或在目标设备上打开链接。
2. 如果客户端显示**重新配对此设备**，从主机配对，然后在客户端选择**检查连接**。

已撤销或因不活动过期的设备凭据需要重新配对。关闭桌面窗口后，服务器和远程控制仍会继续运行；**文件 → 完全退出** 会停止两者，启用的服务会在下次应用启动时恢复。主机专用不可用界面和撤销参阅[远程控制](remote-control.md)。

## 提供商、插件和扩展状态 {#providers-and-addons}

- 添加的插件失败或显示**未确认** — 检查 OpenCode 主机上的软件包名称、版本和注册表访问。用插件提示中的错误编号搜索 OpenCode 日志。停用的插件也会显示**未确认**。
- 已安装扩展缺失 — 在面板自定义中启用它。
- **完整时间线暂不可用** — 选择**重试**。

参阅[提供商](providers.md)、[集成](integrations.md)和[扩展](extensions.md)。

## 历史、待处理请求和清理 {#history-and-requests}

完整历史搜索不局限于当前已加载的对话行。显示筛选隐藏内容而不删除；请通过[历史](history.md)区分搜索、压缩、技术清理和删除。

取消或部分清理时，开始另一轮删除前先阅读进度/回执。取消不撤销已派发批次。不要通过编辑原生数据库修复历史。

- **无法读取历史记录：CodeNomad 必须与 OpenCode 运行在同一系统上。**OpenCode 运行在 WSL 或另一台计算机上：请在同一系统中运行 CodeNomad。
- **无法读取历史记录：请更新 CodeNomad 以支持此 OpenCode 版本。**此 OpenCode 保存对话的方式是你的 CodeNomad 无法读取的：请更新 CodeNomad。

这两种情况下，只显示最新的消息。

## 日志与安全诊断 {#diagnostics}

1. 打开 **设置 → OpenCode → 查看 OpenCode 日志**。窗口显示所选执行主机的全局日志末尾最多 128 KiB。选择 **刷新** 可重新读取。
2. 如需更多细节，请在 **设置 → OpenCode** 中打开 **OpenCode 日志级别**。CodeNomad 后端日志参阅 [CLI 参考](server.md#cli-reference)。
3. 打开**设置 → 信息 → 诊断**，使用**报告错误**、**复制到剪贴板**或**下载 .txt**。

详细日志可能暴露路径、输出和应用数据。共享日志/截图前请脱敏凭据、配对链接、网络地址、私有路径和对话内容。完整诊断报告包含路径/地址；预填错误表单有意排除它们。参阅[报告错误](support.md#report-a-bug)。
