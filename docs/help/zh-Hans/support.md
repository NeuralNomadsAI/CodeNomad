# 错误报告与源码构建

通过仓库报告错误、查看当前版本和贡献。[故障排查指南](troubleshooting.md)介绍报告问题前的安全恢复。

## 报告错误 {#report-a-bug}

1. 打开**设置 → 信息 → 诊断**。
2. 选择**报告错误**打开 GitHub 问题表单。
3. 检查预填版本/客户端信息。添加最小复现、预期行为和实际结果，然后通过 GitHub 提交。

该操作会预填 CodeNomad 和 OpenCode 版本（包括与已安装版本不同的运行中服务版本）、客户端操作系统和运行时、窗口上下文、界面来源、服务器操作系统和架构。在浏览器中也包括用户代理。请在 GitHub 上提交前检查草稿。

如需更多诊断，**复制到剪贴板**或**下载 .txt**会生成单独报告。该完整报告可能包含本地路径和网络地址：附件前请检查并脱敏。即使自动诊断报告排除了认证秘密，截图或日志片段仍可能包含秘密。

## 社区与版本 {#community}

| 资源 | 用途 |
| --- | --- |
| [CodeNomad 仓库](https://github.com/NeuralNomadsAI/CodeNomad) | 源码、项目活动和文档。 |
| [问题](https://github.com/NeuralNomadsAI/CodeNomad/issues) | 提交可复现错误或功能请求前，先搜索已有报告。 |
| [拉取请求](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | 审查提议更改或协调贡献。 |
| [下载页面](download.md) | 适用于你所用平台的最新稳定桌面构建。 |
| [最新版本](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | 稳定下载产物。 |
| [所有版本](https://github.com/NeuralNomadsAI/CodeNomad/releases) | 已发布预览和发行说明。 |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | 项目组织。 |
| [MIT 许可证](../../../LICENSE) | 许可条款。 |

若问题涉及原生 OpenCode 配置而非 CodeNomad 控件，请参阅 [OpenCode 文档](https://opencode.ai/v2/docs/)和[上游版本](https://github.com/anomalyco/opencode/releases)。

## 从源码构建 {#build-from-source}

在 Windows 上，请安装 Visual Studio Build Tools 和 MSVC C++ 工具链。在 macOS 上，请安装 Xcode 命令行工具（`xcode-select --install`）。使用 Rust `1.99.1`（`rustup`）、Git、兼容的 OpenCode CLI 以及 `.opencode-bun` 固定的 OpenCode 内置 Bun（用于打包和帮助脚本；无需 Node.js）。在 x86_64 桌面主机和 Linux 上需安装用于 AVIF 汇编的 `nasm`；Linux 还需要 Vulkan、Wayland/X11、`libxkbcommon`、GTK 3、WebKitGTK 4.1 和 `pkg-config` 开发头文件。在开发检出目录运行：

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
export PATH="$(bash scripts/setup-opencode-bun.sh):$PATH"
bun install --frozen-lockfile --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

打包请参阅 BUILD.md 的 [WebAssembly 包](../../../BUILD.md#web--webassembly-bundle)或 [Android APK](../../../BUILD.md#android-apk-arm64)完整命令。`CARGO_TARGET_DIR` 必须为绝对路径；网页打包需要 `--wasm`，Android 打包需要 `--lib` 和 `--abi`。

原生打包需要相应目标工具；优先在目标操作系统构建。

### 构建与验证 {#build-and-validate}

| 命令，在仓库根目录运行 | 用途 |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | 构建桌面客户端（`codenomad-rune`）。 |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | 构建独立 Rust 服务器（`codenomad-rs`）。 |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | 构建用于浏览器和移动端访问的 WebAssembly 客户端。 |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | 构建 Android arm64 应用库（由 `scripts/rune/bundle-android.mjs` 打包）。 |
| `cargo test --locked --workspace` | 运行 Rust 客户端与共享 crate 测试。 |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | 运行 Rust 服务器测试。 |
| `cargo fmt --all -- --check` | 检查 Rust 工作区代码格式（服务器使用 `--manifest-path packages/server-rs/Cargo.toml`）。 |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | 运行 Clippy 正确性与可疑代码检查。 |
| `cargo run --locked -p rune-style-policy` | 验证主题令牌与样式策略合规性。 |
| `bun run test:help` | 验证所有公共帮助语言和链接。 |
| `bun run build:help` | 将独立公共帮助构建到 `dist/help`。 |

帮助构建不需要运行 CodeNomad 或 OpenCode 服务。打包详情参阅 [BUILD.md](../../../BUILD.md)，范围验证和 PR 约定参阅 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。

## 软件包分工与贡献 {#contribute}

| 软件包 / crate | 职责 |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | 桌面、WebAssembly、Android 和 iOS 客户端、控件与适配器。 |
| `packages/server-rs`（`codenomad-rs`） | Rust 服务器：工作区/API/Git 控件、OpenCode 连接、认证、远程控制、事件和语音。 |
| `crates/rune-theme-codenomad` | 主题令牌、共享界面组件、Markdown/数学公式渲染和十语种文案目录。 |
| `crates/codenomad-*` | 客户端协议（`codenomad-client`）、PsychoScript 面板脚本运行时（`codenomad-panel-script`）、桌面 WebView、宿主进程、更新器、安装程序与通知。 |
| `crates/rune-style-policy` | 构建期主题与样式策略检查器。 |

1. 实现重叠工作之前，先在相关问题中讨论范围。
2. 从 `dev` 创建分支，保持更改集中。
3. 运行受影响区域的检查，随行为更新用户帮助，并以 `dev` 为 PR 目标。

公共帮助源码位于 `docs/help/<locale>/`。翻译时保留每个英语标题的显式 ID、层级和顺序；翻译标题不得破坏深链接。[帮助维护契约](../../../dev-docs/USER_HELP.md)说明严格完整性检查和静态发布流程。
