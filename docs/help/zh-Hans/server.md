# 独立服务器

在没有桌面应用的机器（例如家用服务器）上运行 CodeNomad，并从浏览器、手机或桌面应用使用它。项目和智能体都留在那台机器上。

## 运行或安装 {#run}

1. [安装服务器](download.md#standalone-server)，并检查[它需要什么](#prerequisites)。
2. 进入存放项目的文件夹并启动它：

```sh
codenomad-rs serve --remote-control
```

3. 在手机或电脑上打开它打印的配对链接。

这使用[远程控制](remote-control.md#headless-server)：无需密码，无需开放端口。运行 `codenomad-rs --help` 查看所有选项。如果 `codenomad-rs` 不在 `PATH` 中，请用完整路径启动。

### 在同一台机器上使用浏览器 {#local-browser}

```sh
codenomad-rs serve --generate-token
```

然后用打印出的令牌[设置密码](security.md#bootstrap)。以后启动时，去掉 `--generate-token`，或每次设置 `CODENOMAD_SERVER_PASSWORD`。

### 使用自己的网络 {#local-network}

不使用 `--remote-control` 时，服务器需要密码：[保存一个密码](security.md#bootstrap)或设置 `CODENOMAD_SERVER_PASSWORD`。然后使用你服务器的 IP 地址：

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

接着[配对设备](remote-access.md#headless-local-network)。

### 保持运行 {#keep-running}

关闭浏览器后服务器继续运行。关闭它的终端或按 Ctrl+C 会停止它，远程控制也随之停止。要在无人值守时保持运行，请使用系统的服务管理器，并避免密码出现在日志和公开的服务文件中。

CodeNomad 停止时对话在 OpenCode 中继续，但它自己的功能要等它恢复。定时工作参阅[任务](missions.md)。

## 准备主机 {#prerequisites}

- OpenCode 2.6.7 或更高版本。参阅 [OpenCode 设置](opencode.md)。
- Git 位于服务器的 `PATH` 中。在 Windows 上，仅 WSL 内的 Git 不够。
- 程序旁边的 `public/` 文件夹。下载的压缩包已包含它；如果[从源码构建](support.md#build-from-source)，请把它放在那里。

不需要 Node.js。没有 Git 时，只能在你打开的文件夹中使用对话，Git 和工作树操作会失败。更改 `PATH` 后请重启服务器。

`--workspace-root` 限制你能打开哪些文件夹，而不限制[智能体能做什么](security.md#host-boundary)。

## 地址和端口 {#addresses}

启动时服务器打印其 Local Connection URL，如果有的话还打印 Remote Connection URL。请按打印的原样使用：带 `127.0.0.1` 或 `localhost` 的地址只能在服务器本机使用。

HTTPS 使用端口 9898，启用 HTTP 时使用端口 9899。如果端口被占用，会改用空闲端口。你自己设置的端口必须空闲；`0` 表示挑选空闲端口。

要向其他设备开放服务器，参阅[直接远程访问](remote-access.md)。

## 维护与更新 {#maintenance}

对于从压缩包安装的服务器：

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` 只做检查，服务器运行时也可用。升级前停止服务器，之后再启动。升级会检查下载内容的签名，并替换程序及其 `public/` 文件夹。

要自己替换文件，参阅[更新](updates.md)。OpenCode 保持当前版本继续运行。

### 细节与限制 {#upgrade-details}

- 添加 `stable`、`preview` 或 `alpha` 选择通道。未指定时，先用 `CODENOMAD_UPDATE_FEED`，再用已安装版本的通道。`--upgrade` 与 `upgrade` 作用相同。
- 从源码构建的服务器或未签名的预览版无法自行升级。属于桌面应用的服务器随应用一起更新。
- [签名服务安装](../../../packages/server-rs/install/README.md)会并排保留多个版本：请按其流程操作，切勿原地升级或替换正在使用或用于回滚的版本。
- 要让两个服务器分开，为每个 `--config` 指定单独的文件夹。同一文件夹中的文件共享状态、密码和已配对设备。OpenCode 的数据在任何情况下都是共享的。

## 公开 CLI 参考 {#cli-reference}

桌面应用参阅[桌面启动参数](desktop.md#desktop-cli)。

命令行参数优先于对应的环境变量。值写作 `--flag <value>` 或 `--flag=<value>`；开关类参数不带值。

| 参数或命令 | 环境变量 | 默认值与作用 |
| --- | --- | --- |
| `-h, --help` | | 打印帮助。 |
| `-v, --version` | | 打印版本。 |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`。IP 地址或 `localhost`。HTTP 仍在 `127.0.0.1` 上。 |
| `--https <enabled>` | `CLI_HTTPS` | `true`。必须启用 HTTPS 或 HTTP。 |
| `--http <enabled>` | `CLI_HTTP` | `false`，使用 `--http-port` 时为 `true`。 |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`；`0` 挑选空闲端口。 |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`；除非 `--http=false`，否则启用 HTTP；`0` 挑选空闲端口。 |
| `--tls-key <path>` | `CLI_TLS_KEY` | 你的 PEM 私钥；需要 `--tls-cert`。 |
| `--tls-cert <path>` | `CLI_TLS_CERT` | 你的 PEM 证书；需要 `--tls-key`。 |
| `--tls-ca <path>` | `CLI_TLS_CA` | 可选的 PEM 证书链。 |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | 生成证书的额外名称或 IP，用逗号分隔。 |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | 当前文件夹。打开项目的根目录。 |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`。浏览整个磁盘。 |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`。文件夹或 YAML 文件。 |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`、`debug`、`info`（默认）、`warn` 或 `error`。 |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | 配置文件夹中的 `logs/server.log`；`stdout` 不写文件。 |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`。已保存的密码保留自己的用户名。 |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | 仅本次运行的密码；覆盖已保存的密码。 |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`。字母、数字、`_` 和 `-` 之外的字符变为 `_`。 |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`。打印登录令牌，60 秒内一次性有效。 |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`。启动远程控制，不要求密码。 |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`。移除密码：请先阅读[风险](security.md#transport)。 |
| `--ui-dir <path>` | `CLI_UI_DIR` | 程序旁的 `public/`（macOS `.app` 中为 `Contents/Resources/public`）。 |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | 供开发使用：通过本地 HTTP（`--https=false --http=true`）代理界面。 |
| `--ui-no-update`、`--ui-auto-update <enabled>`、`--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`、`CLI_UI_AUTO_UPDATE`、`CLI_UI_MANIFEST_URL` | 接受但无效果。 |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | 参阅[更新](#maintenance)。 |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | 为运行中的服务器打印一次性配对链接：经由远程控制；指定 `--address` 或隧道关闭时为直接连接。 |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | 打印隧道邀请，有效 7 天（1 到 30）。 |
| `pair --invites` | `CLI_CONFIG` | 列出邀请。 |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | 撤销邀请，加 `--with-devices` 同时撤销其设备。 |

不支持 `--launch`（`CLI_LAUNCH`），使用时会报错停止。

`CLI_HTTPS` 和 `CLI_HTTP` 在值为 `1`、`true`、`yes`、`y` 或 `on` 时开启。`CLI_UNRESTRICTED_ROOT`、`CLI_UI_NO_UPDATE`、`CLI_LAUNCH`、`CLI_REMOTE_CONTROL`、`CODENOMAD_GENERATE_TOKEN` 和 `CODENOMAD_SKIP_AUTH` 在值为 `1`、`true`、`yes` 或 `on` 时开启，值为 `0`、`false`、`no`、`off`、空或未设置时关闭。忽略大小写和首尾空格。任何其他值都会关闭 `CLI_HTTPS` 或 `CLI_HTTP`；对其余六个变量，则会导致服务器无法启动。

### 其他部署环境变量 {#deployment-environment}

| 变量 | 作用 |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | 检查发行版的仓库。默认：`NeuralNomadsAI/CodeNomad`。 |
| `CODENOMAD_REMOTE_CONTROL_API` | 自托管中继的 `http` 或 `https` 源地址。 |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [关闭远程控制](remote-control.md#administrator-policy)。未设置或为空：无效果。其他值阻止启动。 |
| `CODENOMAD_LOCKED_HOST` | [固定监听地址](remote-access.md#administrator-policy)。仅含空格会阻止启动。非 `127.0.0.1` 的地址会阻止仅 HTTP 启动。 |
| `CODENOMAD_ALLOWED_ORIGINS` | [额外接受的地址](remote-access.md#upgrading)。无效条目阻止启动。 |
| `CODENOMAD_SESSION_IDLE_SECONDS`、`CODENOMAD_SESSION_ABSOLUTE_SECONDS` | 登录过期时间（秒）。默认：未使用 `86400`，总计 `604800`。 |
| `NODE_EXTRA_CA_CERTS` | SideCar HTTPS 的额外 PEM 证书颁发机构，也会传给 CodeNomad 启动的 OpenCode 服务。 |

## 配置与存储归属 {#storage}

请用系统权限保护整个配置文件夹。这些路径位于运行服务器的用户的主目录中；`--config` 可移动它们。

| 数据 | 位置 |
| --- | --- |
| 偏好设置 | `~/.config/codenomad/config.yaml` |
| 状态 | `~/.config/codenomad/state.yaml` |
| 运行中的实例 | `~/.config/codenomad/instances/` |
| 密码（以哈希存储） | 配置文件旁的 `auth.json` |
| 证书和私钥 | `tls/` |
| 远程控制与已配对设备 | `remote-control-devices.json` |
| 临时项目 | `temporary-workspaces.json` 和 `temporary-workspaces/` |
| 面板扩展和权限记录 | `panel-extensions.json` 和 `permission-receipts/` |
| 对话和提供商连接 | OpenCode 自己的存储，不在 CodeNomad 的文件夹中 |
| 桌面应用恢复数据 | Windows 上为 `%LOCALAPPDATA%\CodeNomad\rune`，macOS 上为 `~/Library/Application Support/CodeNomad/rune`，Linux 上为 `~/.local/share/CodeNomad/rune`。参阅[桌面](desktop.md)。 |

智能体命令的环境变量在 [OpenCode 设置](opencode.md#session-environment)中设置。

## 事件与重新连接 {#events}

连接中断后，重新操作之前先检查发送、删除或回答是否已经发生。草稿和待处理请求会保留。参阅[权限](permissions.md)和[故障排查](troubleshooting.md)。
