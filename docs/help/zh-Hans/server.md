# 独立服务器

在项目和工具所在位置运行 `codenomad-rs`，然后从 WebAssembly 浏览器工作区、Android 应用或桌面客户端连接。

浏览器和移动设备访问不会将执行移离主机。

## 准备主机 {#prerequisites}

1. 构建或获取 `codenomad-rs` 二进制文件及其 `public/` WebAssembly 界面包（参阅[从源码构建](support.md#build-from-source)）。在主机上运行 `codenomad-rs` 无需 Node.js 运行时。
2. 将 Git 加入**后端进程的 PATH**。仅 WSL 内的 Git 不满足 Windows 后端。
3. 安装或选择 OpenCode：必需最低版本为 **2.4.2**（推荐 **2.4.5**）。参阅 [OpenCode 设置](opencode.md)。
4. 选择启动服务器的文件夹，或显式传入 `--workspace-root`。

没有 Git 时，对话仅在显式打开的物理文件夹内可用；Git 和工作树操作会失败。安装 Git，更改 PATH 后重启后端。工作区根目录限制打开/浏览，而非智能体执行：参阅[安全](security.md)。

## 运行或安装 {#run}

要在无头服务器上使用已配对的设备，请参阅[远程控制](remote-control.md#headless-server)。

在前台启动 `codenomad-rs` 并使用一次性本地初始化令牌，而非将密码写入 Shell 历史：

```sh
codenomad-rs serve --generate-token
```

默认情况下，`codenomad-rs` 从二进制文件旁的 `public/` 目录（或 macOS `.app` 应用包中的 `Contents/Resources/public`）提供 WebAssembly 界面包。传入 `--ui-dir <path>` 可指向其他界面包目录。

1. 在主机的浏览器中打开打印的 **Local Connection URL**。使用打印的 `CODENOMAD_BOOTSTRAP_TOKEN` 完成[本地初始化](security.md)，然后保存持久服务器密码。
2. 后续启动省略 `--generate-token`；也可在每次启动时提供 `CODENOMAD_SERVER_PASSWORD`。
3. 使用 `codenomad-rs --help` 查看已安装二进制文件的选项。

`codenomad-rs` 在前台运行。关闭终端或发送 Ctrl+C 会停止该后端及其远程控制连接。需要无人值守可用性时，在操作系统进程/服务管理器下运行同一命令，并显式指定配置、工作目录、环境和重启策略。不要将秘密写入服务日志或公开 unit 文件。

关闭浏览器不会停止单独运行的独立后端。关闭项目标签页会移除该项目的 CodeNomad 连接，但会话继续在 OpenCode 中运行；重新打开项目即可再次找到。关闭整个窗口、退出或重新加载会保留项目连接以便恢复。关闭后端同样让 OpenCode 服务继续运行。依赖后端的功能会在 CodeNomad 返回前不可用；独立的原生调度生命周期参阅[任务](missions.md)。

## 地址与端口 {#addresses}

启动时打印 **Local Connection URL** 和 **Remote Connection URL**。请使用打印的协议和端口，不要猜地址。回环 URL（`127.0.0.1` / `localhost`）仅在该机器可达；打印的局域网地址仍需要路由和防火墙访问。

HTTPS 首选端口 **9898**，HTTP 首选 **9899**。没有端口覆盖时，首选端口被占用会回退到操作系统分配端口。显式非零端口不回退；`0` 请求操作系统分配。端口接受 0 至 65535 的整数。

有关监听、证书以及配对其他设备的步骤，请参阅 [直接远程访问](remote-access.md)。若要在不开放入站端口的情况下访问，请使用[远程控制](remote-control.md)。

## 公共 CLI 参考 {#cli-reference}

需要启动桌面应用（`codenomad-rune`）？请参阅[桌面应用启动参数](desktop.md#desktop-cli)，了解 `--new-window`、桌面配置文件和可执行文件示例。下表适用于独立的 `codenomad-rs` 服务器二进制文件。

标志覆盖对应环境变量。带值标志接受 `--flag <value>` 或 `--flag=<value>`；开关不带值。HTTPS/HTTP 值不区分大小写，将 `1`、`true`、`yes`、`y` 和 `on` 识别为启用；为清晰起见请显式使用 `true`/`false`。

**严格布尔环境变量**（`CLI_UNRESTRICTED_ROOT`、`CLI_UI_NO_UPDATE`、`CLI_LAUNCH`、`CLI_REMOTE_CONTROL`、`CODENOMAD_GENERATE_TOKEN` 和 `CODENOMAD_SKIP_AUTH`）在值为 `1`、`true`、`yes` 或 `on` 时启用相应开关，忽略大小写及两端空白。`0`、`false`、`no`、`off`、空值、仅含空白的值或未设置的变量均让开关保持关闭。任何其他值都会阻止服务器启动，即使指定了对应的 CLI 标志。CLI 标志可覆盖有效的关闭值并启用开关；否则使用下列 `false` 默认值。

| 标志或命令 | 环境变量 | 默认值与影响 |
| --- | --- | --- |
| `-h, --help` | — | 打印帮助并退出。 |
| `-v, --version` | — | 打印服务器版本并退出。 |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`；`localhost` 规范化为 IPv4 回环。必须是 IP 地址；拒绝 IPv6 区域标识符。HTTP 始终仅绑定到 `127.0.0.1`。 |
| `--https <enabled>` | `CLI_HTTPS` | `true`；HTTPS 监听器。 |
| `--http <enabled>` | `CLI_HTTP` | `false`；回环 HTTP 监听器（仅 `127.0.0.1`）。至少启用一个监听器。 |
| `--https-port <number>` | `CLI_HTTPS_PORT` | 首选 `9898`；`0` 自动。 |
| `--http-port <number>` | `CLI_HTTP_PORT` | 首选 `9899`；`0` 自动。 |
| `--tls-key <path>` | `CLI_TLS_KEY` | 未设置；PEM 私钥，要求 `--tls-cert`。 |
| `--tls-cert <path>` | `CLI_TLS_CERT` | 未设置；PEM 证书，要求 `--tls-key`。 |
| `--tls-ca <path>` | `CLI_TLS_CA` | 未设置；所提供证书的可选 PEM CA 链。 |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | 未设置；为生成证书添加的逗号分隔 DNS 名/IP。 |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | 进程工作目录；用作打开工作区根目录的本地绝对目录。 |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`；允许浏览整个文件系统。不是智能体沙箱设置。 |
| `--config <path>` | `CLI_CONFIG` | 解析后的活动默认值：`~/.config/codenomad/config.yaml`。接受目录或 YAML 文件以显式指定位置。 |
| `--log-level <level>` | `CLI_LOG_LEVEL` | 为 CLI 兼容性而接受（`trace`、`debug`、`info`、`warn`、`error`）。 |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | 为 CLI 兼容性而接受。 |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`；运行时认证用户名。没有运行时密码覆盖时，已存储认证文件保留其用户名。 |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | 未设置；仅运行时密码，优先于受管理认证文件。 |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`；字母、数字、`_` 和 `-` 之外的字符变为 `_`。 |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`；打印一次性、有效 60 秒的本地初始化令牌。 |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`；启动远程控制，无需密码。标准输出连接到终端时，会打印一次性配对链接和二维码。 |
| `pair [--config <path>]` | `CLI_CONFIG` | 打印新的远程控制配对链接和二维码。请在运行服务器的主机终端中执行此命令，使用与 `serve` 相同的用户账户和配置。 |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | 在终端打印一次性邀请链接和二维码。默认 7 天，可设为 1–30 天。 |
| `pair --invites` | `CLI_CONFIG` | 列出邀请名称、创建和到期日期、使用状态及最后使用时间。 |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | 撤销邀请。添加 `--with-devices` 可同时撤销通过该邀请配对的设备的访问权限。 |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`；跳过回环连接的登录。直接 HTTPS 和远程控制仍要求设备配对。参见[安全](security.md)。 |
| `--ui-dir <path>` | `CLI_UI_DIR` | 二进制文件旁的 `public/`（或 macOS `.app` 应用包中的 `Contents/Resources/public`）；显式覆盖时提供该 WebAssembly 界面包。 |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | 未设置；通过本地 HTTP 监听器代理界面。开发时使用 `--https=false --http=true`；HTTPS 监听器不代理开发界面。 |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | 为 CLI 兼容性而接受；`codenomad-rs` 直接提供其捆绑的或 `--ui-dir` 指定的界面。 |

`codenomad-rs` 不支持 `--launch`（`CLI_LAUNCH`），传入时会报错退出。可使用 `--upgrade [stable|preview|alpha]`（或 `codenomad-rs upgrade [stable|preview|alpha] [--check]`）按已签名的 `latest-rune.json` 原地更新独立 `codenomad-rs` 安装。

### 其他部署环境 {#deployment-environment}

| 变量 | 默认值与范围 |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`；查询发行版本的仓库。 |
| `CODENOMAD_REMOTE_CONTROL_API` | 未设置：托管 OpenTunnel API。自托管中继部署时设置 `http`/`https` 来源。 |
| `CODENOMAD_REMOTE_CONTROL` | 未设置：用户可以启动远程控制。`disabled`：已被管理员关闭（[策略](remote-control.md#administrator-policy)）；未设置或为空表示无策略，任何其他值（包括空格）都会阻止启动。 |
| `CODENOMAD_LOCKED_HOST` | 未设置或为空：使用 `--host`；仅含空格会阻止启动。一个 IP 地址：无论 `--host`、`CLI_HOST` 或监听开关如何设置，服务器都在该地址监听（[策略](remote-access.md#administrator-policy)）。 |
| `CODENOMAD_ALLOWED_ORIGINS` | 逗号分隔的精确 HTTP(S) 来源；无效条目会阻止启动。只有符合条件的 HTTPS 条目才会添加配对地址。参阅[允许的来源](remote-access.md#upgrading)。 |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | 直接会话过期的正整数秒数（默认：空闲 `86400`，绝对 `604800`）。 |
| `NODE_EXTRA_CA_CERTS` | 可选的额外 PEM CA 文件，用于 SideCar 上游 HTTPS 验证，并在启动缺失的 OpenCode 守护进程时传递。不改变已运行守护进程。 |

## 配置与存储归属 {#storage}

以下默认路径使用后端用户主目录。显式 `--config` 目录改变配置根目录；YAML 文件名选择该文件及同级状态/存储。每个部署请有意识地使用一个配置身份，并用操作系统权限保护整个目录。

| 所有者/数据 | 默认位置或规则 |
| --- | --- |
| 稳定 CodeNomad 偏好 | `~/.config/codenomad/config.yaml` |
| 可变 CodeNomad 状态 | `~/.config/codenomad/state.yaml` |
| CodeNomad 实例元数据 | `~/.config/codenomad/instances/` |
| 密码哈希 | 活动 YAML 配置旁的 `auth.json`；应用管理。 |
| 生成的 TLS 证书和私钥 | 配置根目录下的 `tls/`。 |
| 远程控制路由、启用选择和设备哈希 | 配置根目录下的 `remote-control-devices.json`。 |
| 临时工作区注册表和文件夹 | 该根目录下的 `temporary-workspaces.json` 和 `temporary-workspaces/`。 |
| 已安装面板扩展和权限回执 | 该根目录下的 `panel-extensions/` 和 `permission-receipts/`。 |
| OpenCode 对话、消息、服务注册和提供商连接 | 执行主机上 OpenCode 自身的全局存储，而非 CodeNomad 实例目录。 |
| 桌面恢复状态 | `<localData>/CodeNomad/rune/`（Windows 为 `%LOCALAPPDATA%\CodeNomad\rune`，macOS 为 `~/Library/Application Support/CodeNomad/rune`，Linux 为 `~/.local/share/CodeNomad/rune`）；配置文件/窗口范围参阅[桌面](desktop.md)。 |

启动环境仅影响新启动的守护进程。另行配置的完整会话环境会在每条提示词、自定义命令或会话 Shell 请求前应用，而非仅查看或编辑偏好时。参阅 [OpenCode 设置](opencode.md)。

## 事件与重新连接 {#events}

重新连接不意味着允许重复回复丢失的发送、删除、回答或其他修改操作。请先检查结果状态。恢复不完整时保留已知待处理请求和草稿；参阅[权限](permissions.md)和[故障排查](troubleshooting.md)。

## 维护与更新 {#maintenance}

需要隔离 CodeNomad 设置时，请有意使用单独的 `--config` 路径；运行另一个二进制文件不会隔离共享 OpenCode 存储。**设置 → 信息 → 更新 → 更新通道**控制提供的版本，而非后端数据身份或已安装的二进制文件。

要更新独立的 `codenomad-rs` 部署，请停止正在运行的进程，替换 `codenomad-rs` 二进制文件及其 `public/` WebAssembly 界面包（或从源码重新构建），然后使用目标配置和标志重新启动。更新 `codenomad-rs` 不会重启或更新共享 OpenCode 服务。

桌面和 Android 维护参阅[更新](updates.md)，源码构建命令参阅[从源码构建](support.md#build-from-source)，提供商计划用量参阅[提供商](providers.md)。
