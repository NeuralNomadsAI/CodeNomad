# 面板扩展

扩展向 CodeNomad 的右侧面板添加一个标签页，[集成](integrations.md)则为 OpenCode 的智能体添加新工具。

## 查找扩展 {#browse}

打开 **自定义右侧面板**，展开 **扩展**，使用 **搜索扩展**。列表包含已安装的扩展和[在线目录](https://github.com/NeuralNomadsAI/CodeNomad-Panels)。

## 安装扩展 {#install}

1. 在目录条目上选择 **安装…**，或为从别处获得的软件包选择 **从 ZIP 安装…**。
2. 检查作者、仓库和权限。
3. 勾选 **我信任此软件包及其作者**，然后选择 **安装**。

新扩展默认对所有项目启用。

扩展运行的是别人的代码，无论目录收录还是作者名称都不能证明代码出自谁手。条件允许时，请将它的 SHA-256 与你信任的来源公布的值进行比较。

## 桌面与网页 {#rune}

扩展在桌面应用和网页客户端中均可使用。在桌面应用中，**分离为浮动窗口** 把扩展移出右侧面板，**重新停靠到面板** 把它移回。

## 启用或停用 {#activate-scope}

使用 **自定义右侧面板** 中扩展的复选框。它作用于你所连接服务器上的每个项目，而不只是你的设备。**重置** 恢复布局，扩展保持原状。

## 更新或移除 {#replace-remove}

- **更换版本…** 或具有相同 ID 的 ZIP 会在重新审核后替换扩展。其设置保留。
- **移除…**，再选择 **确认移除**，会删除扩展及其设置和备注。

随 OpenCode 集成或插件附带的面板，如果新版本的作者和仓库相同且不要求新权限，会自动更新。如果扩展行为异常，请先停用它。

## 扩展能做什么 {#permissions-sandbox}

扩展在沙箱中运行，无法直接访问你的文件、网络、凭据或 OpenCode。它只能获得审核中列出的权限，启用时一次性全部授予。它添加的智能体和技能则不同：它们进入 OpenCode 的全局配置，在沙箱之外工作，在 OpenCode 自己的应用中也一样。

沙箱并非保证：恶意扩展仍可能干扰应用，因此绝不要把机密交给它。能读取图像提示词的扩展可能会将其外传。

向消息框添加文字从不会发送它。

### Issue、拉取请求和备注 {#work-items}

- Issue 和拉取请求来自项目的 `upstream` 远程仓库，否则来自 `origin`，使用你已登录的 `gh`、`glab` 或 `tea` 读取。github.com、gitlab.com、codeberg.org 和 gitea.com 上的公开仓库无需这些工具即可读取。CodeNomad 不存储任何令牌。
- 当扩展请求工作树时，CodeNomad 会先征求你的同意，然后把对话及其子智能体移到那里。`pr-N` 分支没有上游分支：请用你平常的 Git 命令推送。
- 备注按项目保存在服务器上，需要 Git。同一仓库的克隆和工作树共享备注。

## 用 Design 扩展创作图像 {#design}

**Design** 是一个扩展，用于与智能体一起创作图像，并并排评审。

1. [连接一个提供图像模型的提供商](providers.md#images)。
2. [安装 **Design**](#install)，打开它的标签页，选择 **打开“Design”对话**。
3. 描述你的需求并发送。智能体会问几个问题，说明将生成多少张图像，然后生成并评审它们。

图像保存在项目文件夹的 `.codenomad/design/` 中。CodeNomad 会将它们排除在 Git 之外；如需提交某张图像，请使用 `git add -f`。

撤销一轮对话或覆盖图像可能丢失文件：请把想保留的图像复制到别处。

### Design 对话 {#design-conversation}

每个项目文件夹或工作树都有自己的 Design 对话。打开它不会发送任何内容。**新建“Design”对话** 从空白的看片台重新开始。请使用能接收图像的模型，以便智能体看到自己的作品。

### 看片台 {#design-light-table}

**看片台** 按从新到旧显示当前对话的图像。选择一张可查看大图和小尺寸效果，或用 **比较** 并排比较两张。

**从模板开始**、**优化**、**变体**、**保存到项目…** 以及其他操作只是在消息框中写入请求。发送之前不会生成任何内容。**每轮图像数** 可设为 1 到 4，默认 3。

### 脱离 CodeNomad 使用 {#design-without-codenomad}

Design 启用期间，它的智能体和技能是 OpenCode 全局配置中的普通文件，因此 OpenCode 的终端和桌面应用也能使用它们，即使 CodeNomad 已关闭。停用 Design 即可移除。你编辑过的文件 CodeNomad 会保留并停止更新，而你自己的 `design` 智能体或 `design-*` 技能优先。

在没有 CodeNomad 的电脑上，把 [Design 内容文件夹](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode)连同其 `NOTICE.md` 和许可证复制到项目的 `.opencode/` 文件夹或 `~/.config/opencode/`，然后选择 **design** 智能体。

这些智能体和技能改编自 [Open Design](https://github.com/nexu-io/open-design)（Apache-2.0）和 [taste-skill](https://github.com/Leonxlnx/taste-skill)（MIT）。该扩展复用了 MCP Assets 扩展（MIT）的代码。
