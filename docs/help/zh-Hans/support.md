# 错误报告与源码构建

遇到问题？先看[故障排查](troubleshooting.md)，然后报告问题。

## 报告错误 {#report-a-bug}

1. 打开 **设置 → 信息 → 诊断**。
2. 选择 **报告错误**，打开 GitHub 上的表单。
3. 写明你做了什么、预期结果和实际情况，检查文字后提交。

表单中已填入你的 CodeNomad 和 OpenCode 版本、系统和应用详情。**复制到剪贴板** 和 **下载 .txt** 提供更完整的报告，其中可能包含本地路径和网络地址：附加前请删除私密内容，并检查截图和日志中是否有机密。

## 社区与发行版 {#community}

| 位置 | 用途 |
| --- | --- |
| [Issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) | 先搜索，再报告错误或提出功能请求。 |
| [拉取请求](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | 关注和提议改动。 |
| [下载](download.md) | 最新稳定版。 |
| [全部发行版](https://github.com/NeuralNomadsAI/CodeNomad/releases) | 预览版和发行说明。 |
| [源代码](https://github.com/NeuralNomadsAI/CodeNomad) | [MIT 许可证](../../../LICENSE)。 |

OpenCode 自身的配置，请参阅 [OpenCode 文档](https://opencode.ai/v2/docs/)。

## 从源码构建 {#build-from-source}

克隆[仓库](https://github.com/NeuralNomadsAI/CodeNomad)的 `dev` 分支，然后按照 [BUILD.md](../../../BUILD.md) 中各平台的工具和命令操作。

### 构建与验证 {#build-and-validate}

改动需要运行的检查见 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。

## 代码结构与贡献 {#contribute}

先在 Issue 中讨论你的想法，然后向 `dev` 发起拉取请求；如果行为有变化，请同时更新帮助页面。[CONTRIBUTING.md](../../../CONTRIBUTING.md) 介绍了项目的结构。
