# 更新

## 选择发布通道 {#feed}

1. 打开**设置 → 信息 → 更新**。
2. 将**更新通道**设为**稳定版**、**预览版和稳定版**或 **Alpha 测试版 (Rune)**。
3. 选择**刷新**检查更新，并在接受安装前查看提供的版本。

通道只改变提供的版本。桌面数据配置文件、草稿、窗口、OpenCode 会话和服务配置保持不变。未显式选择时，`-alpha` 构建默认使用 Alpha 通道，`-dev` 构建默认使用预览版通道，其他构建默认使用稳定版通道。

稳定版通道选择附带 `latest-rune.json` 的最新正式版本。预览版和 Alpha 通道按发布顺序选择，因为预发布构建可能共用同一个基础版本号；系统会拒绝降级。预发布包用于测试；重启前请检查发行说明并保护重要草稿。

## 更新桌面或 Android 安装 {#desktop-update}

1. 在桌面上使用**帮助 → 检查更新…**、更新通知或**设置 → 信息 → 更新**。在 Android 上打开**设置 → 信息 → 更新**或点击应用内更新通知。
2. 在符合条件的桌面安装中，查看已验证的更新提示，并显式选择**安装并重启**。
3. 在 Android 上选择**安装并重启**。首次使用时，请在 Android 打开的设置页面中允许 CodeNomad 安装应用。在 Android 12 及更高版本上，之后的更新通常无需确认即可安装；应用会关闭，请重新打开。
4. 安装/重启前请保存每个窗口中的重要工作，重新启动后在**设置 → 信息**中确认版本。

| 安装方式 | 应用内更新行为 |
| --- | --- |
| Windows x64 (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | 下载发行版安装程序，验证 SHA-256 和 Ed25519 minisign 签名，然后静默运行暂存的安装程序（`--silent --launch`）以替换并重新启动应用。 |
| macOS Apple Silicon / Intel（`.app` 应用包） | 下载并验证签名的 `.app.tar.gz` 载荷，原子替换可写的 `.app` 应用包并重新启动。 |
| Linux x64 / arm64 AppImage | 需要可写的 `$APPIMAGE` 文件和内嵌更新器密钥；下载并验证签名的 `.AppImage`，原子替换后重新启动。 |
| Android `arm64` APK | 验证 `latest-rune.json` 及其 Ed25519 minisign 签名（`latest-rune.json.sig`），然后提供**安装并重启**：应用下载 APK，检查其签名和 SHA-256，并覆盖安装自身。 |
| 未安装的二进制文件、只读位置、未签名/无密钥构建或浏览器 | 显示**下载更新**（打开发行页面），而非应用内安装。 |

在**设置 → 信息 → 更新**中，有已验证版本可用时，符合条件的桌面安装和 Android 会显示**安装并重启**，浏览器或不符合条件的构建则会显示**下载更新**。**帮助 → 检查更新…** 会运行原生更新检查，并在更新就绪时通知你。

每次桌面和 Android 更新在安装或下载前都会验证 `latest-rune.json` 和 Ed25519 minisign 签名（若清单中包含载荷 SHA-256 也会一并验证）。更新器签名不同于操作系统代码签名或公证保证。

桌面更新安装会保存窗口状态、关闭该配置文件的所有窗口，并在替换和重启应用前停止所拥有的本地 `codenomad-rs` 后端。独立管理的 OpenCode 守护进程不会被停止。关闭 CodeNomad 仍会在其返回前中断依赖后端的功能；不要因 OpenCode 会话继续运行就推断界面服务未中断。

## 更新独立服务器 {#standalone-update}

1. 确认 `codenomad-rs` 的运行方式（发行版二进制文件或源码构建），并保存依赖该后端的所有工作。
2. 使用常规进程或服务控制停止正在运行的 `codenomad-rs` 进程。
3. 替换 `codenomad-rs` 二进制文件及其同级 `public/` WebAssembly 界面包（或从源码重新构建；参阅[从源码构建](support.md#build-from-source)）。
4. 使用相同的 `--config` 路径、认证和 TLS 标志重新启动 `codenomad-rs`；参阅[独立服务器](server.md)。

受支持的独立安装可用 `codenomad-rs --upgrade` 原地更新二进制、Web 界面和内置插件。参阅[独立服务器](server.md)。

## 单独维护 OpenCode {#opencode-separate}

更新 CodeNomad 不等于更新所选 OpenCode CLI。更新该 CLI 不等于重启运行中的共享守护进程。重新加载原生配置又是独立的显式操作，对已加载 Location 和请求有自身影响。

桌面构建捆绑了 `codenomad-rune`、原生 `codenomad-rs` 后端和 WebAssembly 界面包；不附带也不需要内置 Node.js 或 npm 运行时。系统工具、平台 WebView（WebView2、WKWebView 或 WebKitGTK）和 OpenCode 服务各自独立管理。

使用**设置 → OpenCode**选择运行时、安装/更新和显式控制服务。重启或重新加载前请检查 [OpenCode 设置](opencode.md)，尤其当其他窗口/用户或任务共享守护进程时。切勿仅因更新/重连完成而重复不确定的提示词或修改操作。
