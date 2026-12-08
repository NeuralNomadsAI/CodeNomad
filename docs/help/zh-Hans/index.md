# CodeNomad

面向 OpenCode 的 AI 编程驾驶舱：由 `codenomad-rs` 驱动的原生桌面、WebAssembly 浏览器和 Android 工作区，专为在多个项目、长对话和 Git 工作树中运行大量智能体的开发者打造。

[下载 CodeNomad](download.md)

{{tour-video}}

## 将长时间工作交给任务 {#missions}

只需描述一次工作。任务的协调者将其规划为任务树，把有界任务委派给原生 OpenCode 对话，并报告结果及其证据。可以运行一次、按选定时间或间隔运行，或在核实项目变化后运行；创建会保存已暂停的任务，等待你显式启动。剧本涵盖调试、产品交付，以及由盲评裁判比较两个模型。参阅[任务](missions.md)。

## 用手机继续工作 {#phone-access}

远程控制通过一次性链接或二维码，将手机、平板或另一台电脑与运行中的 CodeNomad 后端配对，无需开放入站网络端口。你可以在手机上跟进对话、回答问题和权限请求；项目、凭据和智能体执行都保留在主机上。参阅[远程控制](remote-control.md)和[移动设备与 PWA](mobile.md)。

## 在长历史记录中找到方向 {#large-histories}

搜索对话的完整已存储历史，或对所打开项目及其工作树中的结果进行排序，需要时还可包含工具输出和思考内容。消息时间线可在长会话中跳转，而无需加载中间的每条消息。参阅[历史记录、搜索与清理](history.md)。

## 请先阅读 {#read-this-first}

CodeNomad 将工作区连接到一个共享的 OpenCode 后台服务。会话和消息属于 OpenCode；标签页、输入框草稿和布局属于 CodeNomad 客户端。关闭标签页会在 CodeNomad 中关闭该项目，但会话继续在 OpenCode 中运行，重新打开项目即可再次找到。关闭 CodeNomad 也不等于停止 OpenCode。

1. 查看[主机要求](install.md#requirements)和 [OpenCode 设置](opencode.md)。
2. [打开项目](projects.md)，然后选择对话的智能体、模型和思考控件。
3. 更改凭据、重启服务或删除历史记录之前，先检查受影响的范围。其他客户端可能也在使用同一个原生服务。

公共帮助站点无需 CodeNomad、其后端或登录即可使用。桌面的 **帮助 → CodeNomad 帮助** 和命令面板中的**打开帮助**会以当前界面语言单独打开该站点。更改语言不会翻译已存储的对话。

本地桌面客户端的**设置**会打开原生**偏好设置**窗口；浏览器和远程客户端使用内嵌设置。**设置 → 提供商**之类的路径在两种界面中都指向相同的设置部分。

若要在准备好的主机上运行独立浏览器工作区，请参阅[服务器指南](server.md)，了解如何运行 `codenomad-rs` 及其认证/TLS 要求：

```sh
codenomad-rs serve --generate-token
```

## 选择客户端 {#choose-your-client}

| 功能 | 本地桌面 | 直接浏览器 (WASM) | Android 应用与远程控制 |
| --- | --- | --- | --- |
| 项目、对话、文件和历史记录 | 后端的文件夹和原生会话 | 所连接服务器的文件夹和会话 | 主机授权的工作区界面（Android 使用系统文件选择器处理附件和保存文件） |
| 偏好设置和桌面窗口 | 原生偏好设置和多个桌面窗口 | 浏览器中的内嵌设置 | 内嵌设置；主机专用桌面控件不可用 |
| 会话浏览器预览 | Windows、macOS 和 Linux 上的原生 WebView（WebView2、WKWebView、WebKitGTK） | 支持时使用 iframe | Android 应用中使用 Android WebView；主机允许网页预览时在浏览器中使用 iframe |
| 原生桌面/浏览器自动化 | 所拥有的本地窗口和预览 | 不能代替原生桌面自动化 | 主机专用自动化端点不可用 |
| 认证 | 本地初始化或密码会话 | 通过主机回环连接使用密码；其他设备使用[直接 HTTPS 配对](remote-control.md#direct-https) | 通过远程控制或直接 HTTPS [使用链接或二维码配对](mobile.md#connect) |
| 安装与更新 | 带签名应用内更新的原生应用 | 由 `codenomad-rs` 提供；可在可信 HTTPS 下可选安装浏览器 PWA | 带应用内**安装并重启**更新的签名 Android `arm64` APK，或移动浏览器/PWA |

具体限制请参阅[浏览器预览与 SideCar](browser-sidecars.md)、[远程控制](remote-control.md)和[移动设备/PWA](mobile.md)。从另一台设备连接不会将该设备的文件系统变成服务器工作区。

## 了解状态的归属 {#state-and-scope}

| 术语 | 在 CodeNomad 中的含义 |
| --- | --- |
| 项目标签页 / 工作区 / 实例 | CodeNomad 与显式打开的文件夹之间的连接；多个标签页可以使用共享服务。 |
| 对话 / 会话 | 与其目录关联的原生 OpenCode 历史记录和执行。 |
| 会话族 | 一个对话及其递归子会话；涉及移动、活动 和任务控件。 |
| 工作树 | 选择用于浏览或放置会话的、归属已确认的仓库检出目录。浏览它不会移动对话。 |
| Location | OpenCode 按目录划分的原生运行时上下文；关闭项目标签页时 CodeNomad 不会卸载它，其生命周期由 OpenCode 管理。 |
| CodeNomad 后端 | 提供工作区、Git、认证和客户端连接的服务器。其账户和环境决定后端的文件系统访问权限。 |
| 配置 | 服务器配置目录中的 CodeNomad 设置；全局/项目 OpenCode 设置各有其原生作用域。 |
| 窗口 | 拥有各自的标签页、导航、草稿和恢复视图。原生历史记录是共享的，并非为每个窗口复制。 |
| 桌面数据配置文件 | 在设置中选择的原生/客户端存储；不会自动隔离 OpenCode 会话或所有共享配置。 |

工作区根目录限制 CodeNomad 可打开的文件夹，并非智能体沙箱。公开主机或允许广泛的工具访问之前，请阅读[安全](security.md)。

## 按任务查找 {#explore-by-task}

| 任务 | 指南 |
| --- | --- |
| 安装或提供工作区服务 | [安装](install.md)、[服务器参考](server.md)、[网络与 TLS](remote-access.md) |
| 跨检出目录和对话工作 | [项目](projects.md)、[对话](conversations.md)、[文件](files.md) |
| 查找历史记录或安全清理 | [历史记录](history.md) |
| 设置对话权限或回应请求 | [权限模式](permissions.md#conversation-mode)、[问题与权限](permissions.md) |
| 协调有界任务或计划工作 | [任务](missions.md) |
| 配置执行和集成 | [OpenCode](opencode.md)、[提供商](providers.md)、[集成](integrations.md) |
| 连接另一台设备 | [远程控制](remote-control.md)、[安全](security.md)、[移动设备](mobile.md) |
| 调整工作区 | [设置](settings.md)、[快捷键](shortcuts.md)、[语音](voice.md)、[扩展](extensions.md) |
| 管理原生应用 | [桌面](desktop.md)、[浏览器预览与 SideCar](browser-sidecars.md)、[更新](updates.md) |
| 诊断或贡献 | [故障排查](troubleshooting.md)、[错误报告与源码构建](support.md)、[赞助 CodeNomad](sponsor.md) |

## 监控工作而不更改它 {#monitor-work}

状态面板显示活动会话的提供商用量和原生后台 Shell。对话状态和子会话活动标明正在工作、压缩和等待输入的会话。监控后台 Shell 不同于发送输入框 Shell 请求，也不同于使用单独托管的终端 SideCar。

1. 打开所选对话 Location 的**状态 → 后台 Shell**（未选择对话时则为当前工作区）。
2. 明确转入后台且仍在运行的命令各占一行，配有低调的状态指示；长命令会截断显示。点击命令，或将焦点移到命令上并按 Enter 或空格键，即可打开其输出窗口。
3. 将指针悬停在命令上、通过键盘聚焦或在触摸屏上长按，可查看完整命令和状态，以及可用的文件夹、Shell、PID、退出代码和开始/结束日期。按 Escape 或点击外部区域可关闭详情。
4. 垃圾桶按钮位于命令框外侧的右边。对于运行中的 Shell，选择**停止并移除**并确认；如果已结束的条目仍在显示，选择**移除**并确认。垃圾桶按钮直接操作 Shell，不会打开其输出。

移除正在运行的 Shell 会停止该进程；关闭其输出窗口则不会。

如果结果不确定，请在重试修改操作前刷新权威状态；不要仅因错过通知或事件就再次提交。
