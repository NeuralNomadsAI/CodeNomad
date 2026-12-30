# 键盘快捷键

`Mod` 在 Windows 和 Linux 上指 `Ctrl`，在 macOS 上指 `Cmd`。以下是默认值：你可以[更改它们](#customize)。

## 常用快捷键 {#renderer-defaults}

| 目的 | 按键 |
| --- | --- |
| 查找任意操作（命令面板） | `Mod+Shift+P` |
| 开始对话 | Windows 应用中为 `Ctrl+Alt+N`，其他环境为 `Mod+Shift+N` |
| 打开[新标签页](projects.md#new-instance-launcher) | `Mod+N` |
| 上一个或下一个对话 | `Mod+Shift+[` 或 `Mod+Shift+]` |
| 上一个或下一个项目标签页 | `Mod+[` 或 `Mod+]` |
| 发送消息 | `Enter` |
| 换行 | `Shift+Enter` 或 `Mod+Enter` |
| 停止智能体 | 一秒内按两次 `Escape` |
| 搜索对话历史 | `Mod+F` |
| 转到消息框 | `Mod+P` |
| 选择模型 | `Mod+Shift+M` |
| 听写 | `Mod+Shift+D`：点按开始和停止，或按住说话 |
| 关闭对话视图（不删除任何内容） | `Mod+Shift+W` |
| [关闭项目标签页](projects.md#close-stop) | `Mod+W` |

### 其他默认值 {#more-shortcuts}

| 目的 | 按键 |
| --- | --- |
| 项目标签页 1 到 9 | `Mod+1` 到 `Mod+9` |
| 列表中的对话 1 到 9 | `Mod+Shift+1` 到 `Mod+Shift+9` |
| 重命名获得焦点的项目标签页 | `F2` |
| 你的上一条或下一条消息 | `Alt+ArrowUp` 或 `Alt+ArrowDown`；macOS 上为 `Mod+Alt+ArrowUp` 或 `Mod+Alt+ArrowDown` |
| 上一个或下一个搜索结果 | `Shift+Enter` 或 `Enter` |
| 选择智能体或模型变体 | `Mod+Shift+A` 或 `Mod+Shift+T` |
| 打开 OpenCode 设置 | `Mod+Shift+L` |
| 消息框中的上一条或下一条提示词 | `ArrowUp` 或 `ArrowDown` |
| 清除正在撰写的消息 | `Mod+K` |
| 离开消息框或 Shell 模式 | `Escape` |
| 以[另一种方式](conversations.md#follow-ups)发送（排队或立即插入） | `Alt+Enter` 或 `Mod+Shift+Enter`；macOS 上仅 `Cmd+Shift+Enter` |
| 把阻塞中的工具移到后台 | `Mod+B` |
| 发送旁支问题（`/btw`） | `Mod+Enter` |
| 保存打开的文件 | `Mod+S` |

如果你的配置将 `promptSubmitOnEnter` 设为 `false`，则 `Mod+Enter` 发送，`Enter` 换行。

## 查找任意操作 {#discover-commands}

打开命令面板并输入名称的一部分。它会查找操作、设置分区、已打开项目中已加载的对话以及当前项目的文件。你定义的命令在消息框的 `/` 菜单中。

**打开帮助**（也可通过 **帮助 → CodeNomad 帮助**）在浏览器中打开本指南。

## 录制、禁用与重置 {#customize}

1. 打开 **设置 → 键盘快捷键**，用 **筛选快捷键** 找到操作。
2. 选择 **编辑**，然后按下按键。它们立即保存。
3. **清除快捷键** 移除它，**重置** 恢复默认值，**全部重置** 移除所有改动。

当两个操作使用相同按键时会显示警告：请修改其中一个。**压缩会话** 之类的操作在你指定之前没有快捷键。

你的快捷键在使用同一 CodeNomad 配置的所有地方生效。它们不会改变 OpenCode 自己的快捷键或下面的菜单快捷键。`F6` 和 `Shift+F6` 保留用于在窗口各区域之间移动。

## 菜单快捷键 {#native-keys}

桌面菜单的快捷键固定，无法更改。

| 菜单操作 | Windows | Linux | macOS |
| --- | --- | --- | --- |
| 新建窗口 | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| 关闭窗口 | 菜单 / 窗口关闭按钮 | `Ctrl+Alt+W` | `Cmd+Option+W` |
| 最小化 | 窗口控件 | 窗口控件 | `Cmd+M` |
| **重新加载** 和 **强制重新加载** | `Ctrl+R`、`Ctrl+Shift+R` | `Ctrl+R`、`Ctrl+Shift+R` | `Cmd+R`、`Cmd+Shift+R` |
| **实际大小**、**放大**、**缩小** | `Ctrl+0`、`Ctrl++`、`Ctrl+-` | `Ctrl+0`、`Ctrl++`、`Ctrl+-` | `Cmd+0`、`Cmd++`、`Cmd+-` |
| **全屏** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **开发者工具** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | 无 |

在浏览器标签页中，浏览器会保留某些按键，例如 `Mod+N`、`Mod+W` 或 `Mod+Shift+N`：请录制其他按键，或安装 Web 应用。如果某个快捷键始终无法传到 CodeNomad，请另选一个，而不要更改系统级按键或安全设置。

## 键盘布局与文本输入 {#layouts-ime}

数字和方括号快捷键按按键位置识别，因此在 AZERTY 和 QWERTZ 键盘上同样有效。Windows、macOS 和 Linux 应用、Chrome 和 Edge 会显示每个按键上的字符，例如法语 AZERTY 上第一个标签页为 `Ctrl+&`。其他环境显示美式键盘的字符。

当焦点在对话上或没有任何焦点时，输入的内容进入消息框。用输入法组字时，按键只输入文字。
