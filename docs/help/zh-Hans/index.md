# CodeNomad

CodeNomad 是一款与 OpenCode 智能体协作的应用。在电脑、浏览器或手机上，并排打开多个项目和对话。

[下载 CodeNomad](download.md)

{{tour-video}}

## 获得第一个回答 {#read-this-first}

1. [安装 CodeNomad](install.md)并打开。如果缺少 OpenCode，请在 **设置 → OpenCode** 中安装。
2. 在空白标签页中选择 **浏览**，然后选中项目文件夹。
3. 打开 **设置 → 提供商**，[连接一个模型提供商](providers.md#connect)。
4. 回到项目中，选择 **新建会话**，然后在消息框下方选择模型。
5. 写下你的要求，按 Enter。

智能体在你打开的文件夹中工作：它可以在那里读取、修改文件并运行命令。如果希望先批准编辑和命令，请把对话切换为[受监督](permissions.md#conversation-mode)。

## 已经在用 OpenCode？ {#from-opencode}

打开同一个文件夹：你的对话、提供商和配置都已经在那里。CodeNomad 与终端使用同一个 OpenCode 服务，因此在一边开始的对话可以在另一边继续。需要 OpenCode 2.6.7 或更高版本。要选择它使用哪个安装版本，请参阅 [OpenCode 设置](opencode.md)。

## 查找你需要的内容 {#explore-by-task}

- **与智能体交谈**：[对话、模型、撤销和命令](conversations.md)
- **回应智能体的请求**：[权限和问题](permissions.md)
- **检查智能体的工作**：[文件、更改和提交](files.md)、[网页预览](browser-sidecars.md)
- **同时运行多个智能体而不冲突**：[项目和工作树](projects.md)
- **查找或清理旧对话**：[历史记录](history.md)
- **连接模型和工具**：[提供商](providers.md)、[MCP、插件和技能](integrations.md)、[扩展](extensions.md)
- **按自己的习惯调整**：[设置](settings.md)、[快捷键](shortcuts.md)、[语音](voice.md)
- **在服务器上运行**：[独立服务器](server.md)、[网络和 TLS](remote-access.md)、[安全](security.md)
- **解决问题**：[故障排查](troubleshooting.md)、[报告错误](support.md)

## 把长时间的工作交给任务 {#missions}

只需描述一次想要的结果。协调者把工作拆分成子任务，交给其他智能体，再向你汇报。任务可以运行一次、按计划运行，或在项目中有变化时运行。参阅[任务](missions.md)和[剧本](playbooks.md)。

## 用手机继续工作 {#phone-access}

扫描二维码，即可把手机、平板或另一台电脑连接到你电脑上运行的 CodeNomad。你可以跟进对话、回答问题、发送新请求，而工作仍在你的电脑上进行。参阅[远程控制](remote-control.md)和[移动访问](mobile.md)。

## 在长历史记录中找到方向 {#large-histories}

搜索一个对话或整个项目中说过的所有内容，并用时间线跳到任意位置。参阅[历史记录](history.md)。

## 关闭后哪些内容仍在运行 {#state-and-scope}

- **标签页**：其中的对话会继续。重新打开文件夹即可找到它们。
- **窗口**：对话、任务和已连接的手机继续运行。
- **全部**：选择 **设置 → 信息 → 故障排查 → 停止服务器**，同时停止 CodeNomad 服务器，然后退出。任务和手机访问要等下次启动才恢复。OpenCode 本身继续运行。

## 选择使用方式 {#choose-your-client}

- **桌面应用**：功能齐全，在存放项目的电脑上使用。
- **浏览器**：连接到运行 CodeNomad 的电脑，自己的设备上无需安装任何东西。
- **手机**：使用 [Android 或 iPhone 应用](mobile.md)，或手机浏览器，以同样的方式连接。
