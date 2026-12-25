# 远程控制

从任何地方用手机或另一台电脑使用 CodeNomad。无需开放端口、密码或 VPN：用链接为每台设备配对。你的电脑必须保持开机并运行 CodeNomad；窗口可以关闭。

要不经中继、通过自己的网络连接，请使用[直接 HTTPS](#direct-https)。

## 启动并配对 {#start-and-pair}

1. 在电脑上打开 **设置 → 远程访问**，选择 **启动远程控制**。等待出现 **已准备好远程连接**。首次可能需要一些时间。
2. 在 **连接其他设备** 下扫描二维码，或选择 **复制链接** 并在另一台设备上打开。

链接只能使用一次，有效期五分钟。请像对待密码一样对待它：使用它的人即可获得访问权限。**创建新的配对链接** 会取消上一个链接。

在另一台运行 CodeNomad 的电脑上，把链接粘贴到 **设置 → 服务器 → 服务器地址或链接**。保留浏览器的网站数据以保持配对。

## 从已配对设备添加设备 {#add-device-from-paired-one}

无需向新设备复制链接即可批准它。必须已有至少一台设备以同样方式配对（隧道或直接地址）。

1. 在新设备上，在浏览器中打开 CodeNomad 地址，或在 **浏览 → 服务器地址或链接** 下输入它，然后选择 **请求访问**。
2. 在你的电脑或使用同一地址的已配对设备上，打开 **设置 → 远程访问 → 已配对设备**。在 **设备访问请求** 下，输入新设备上显示的 **批准码**，选择 **批准**，或选择 **拒绝**。

请求在三分钟后过期。同一时间只能有一个请求在等待。

## 通过直接 HTTPS 配对 {#direct-https}

在自己的网络或 VPN（例如 Tailscale）上使用，不经中继。先[启用直接访问](remote-access.md#enable-direct-access)。然后：

1. 打开 **设置 → 远程访问 → 远程控制**。
2. 在 **HTTPS 直接配对** 下选择一个 **HTTPS 地址**，选择 **创建 HTTPS 配对链接**。
3. 在另一台设备上扫描二维码或打开链接。

在没有屏幕的服务器上，改为运行 `codenomad-rs pair`：参阅[局域网上的无界面服务器](remote-access.md#headless-local-network)。

### 细节与限制 {#direct-https-details}

- 该链接遵循同样的一次性、五分钟规则，并替换任何未使用的链接。
- CodeNomad 应用用链接检查生成的证书。证书更改后请重新配对。浏览器需要[受信任的证书](remote-access.md#tls)，否则会显示警告。
- 这些设备只使用其 HTTPS 地址。**停止远程控制** 不会断开它们。
- 一个浏览器对每个主机名只保留一个配对：同名主机上的另一端口配对会替换它。

## 管理已配对设备 {#paired-devices}

**设置 → 远程访问 → 远程控制** 列出 **已配对设备** 及其 **上次活动** 时间。选择 **重命名**，或选择 **撤销** 立即切断丢失的手机或任何其他设备。

- 设备 30 天未使用即过期。
- 最多配对 32 台设备。此时新的配对链接会替换最久未使用的设备。邀请和访问请求则需要你先撤销一台。
- 如果设备显示 **撤销待保存**，请在重启前再次选择 **撤销**。
- 更改服务器密码或停止远程控制不会移除设备：请选择 **撤销**。

### 重新配对而不丢失进度 {#re-pair}

1. 如果浏览器显示 **重新配对此设备**，保持页面打开：它保留着你的草稿。
2. 在电脑上创建新链接（对于直接 HTTPS，使用同一地址）。
3. 在同一浏览器中打开链接，然后回到该页面。**检查连接** 会立即检查。

在 CodeNomad 应用中，打开服务器的连接表单，把链接粘贴到 **新配对链接**，或扫描它。失败的操作不会重放：重复之前先检查它是否已经发生。

## 可用性与生命周期 {#lifetime}

- 远程控制保持开启，并随 CodeNomad 重新启动，直到你选择 **停止远程控制**。
- 关闭远程浏览器不会有任何变化。关闭桌面窗口不会中断访问。
- [完全退出](desktop.md#windows-tabs)或停止服务器会使其离线，直到下次启动。
- 要在没有桌面应用时运行它，使用[独立服务器](server.md)。

## 可用与不可用的功能 {#remote-surface}

已配对设备拥有广泛的访问权限，而不是只读：它可以发送提示词、读取文件和批准权限。

| 从已配对设备 | |
| --- | --- |
| 项目、对话、文件、权限、问题 | 可用 |
| [网页预览](browser-sidecars.md#session-browser) | **网页预览** 开启时可用 |
| [实时语音](voice.md#conversation) | 可用 |
| [已保存的服务器](remote-access.md#saved-servers) | 主机允许时可用 |
| **设置 → 信息** 中的 **重启服务器** 和 **停止服务器** | 可用。它们会断开所有设备。停止后，请在其电脑上重新启动 CodeNomad。 |
| [SideCar](browser-sidecars.md#register-sidecar) 页面 | 远程控制下不可用。通过直接 HTTPS 配对的浏览器在开启 **通过 HTTPS 打开 SideCars** 后可用。 |
| 密码登录、启动或停止远程控制、配对链接、撤销 | 仅限电脑本机，下述情况除外 |

在桌面应用中，你还可以管理与它配对的服务器：OpenCode 日志、已配对设备及其链接、配置文件，以及（对于独立服务器）更新。

## 无界面服务器 {#headless-server}

```sh
codenomad-rs serve --remote-control
```

在终端中，这会打印配对链接和二维码。要获得新链接，在服务器上以同一用户运行 `codenomad-rs pair`，并使用与 `serve` 相同的 `--config` 或 `CLI_CONFIG`。如果 `codenomad-rs` 不在 `PATH` 中，请在其所在文件夹中以 `./codenomad-rs` 运行（PowerShell 中为 `.\codenomad-rs.exe`）。

隧道运行期间，`pair` 给出隧道链接；`pair --address <address>` 给出直接 HTTPS 链接。

### 邀请他人 {#invite-someone}

邀请是给一台设备的链接，可在多天内有效：`codenomad-rs pair --invite --name Ada`。默认有效 7 天，可用 `--days` 设为 1 到 30 天。请私下分享。

- `pair --invites` 列出邀请及其使用情况。
- `pair --revoke-invite Ada` 撤销某个邀请；加上 `--with-devices` 还会撤销已配对的设备。

这些命令需要隧道正在运行。

## 中继与隐私 {#relay-privacy}

远程控制使用随机地址的 [OpenTunnel](https://github.com/anomalyco/opentunnel)。流量一直加密到你的电脑，因此中继无法读取。它能看到主机名、时间和大小。无法猜测的地址不能代替配对。

`CODENOMAD_REMOTE_CONTROL_API` 用于选择自托管的 OpenTunnel。请像保护密码一样保护 CodeNomad 的配置：参阅[安全](security.md)。

## 管理员策略 {#administrator-policy}

要在某台电脑上禁止远程控制，为整台机器设置 `CODENOMAD_REMOTE_CONTROL=disabled`，然后[完全退出](desktop.md#windows-tabs)并重启。这也会阻止直接 HTTPS 的配对和已配对设备。设置中显示 **已被管理员禁用**，你仍可撤销设备。

未设置或空值不起作用。除 `disabled` 之外的任何其他值（忽略大小写和首尾空格）都会导致服务器无法启动。

## Telegram 桥接 {#telegram-bridge}

参阅[从 Telegram 回复](direct.md#telegram)。

## Discord 桥接 {#discord-bridge}

参阅[从 Discord 回复](direct.md#discord)。

## Slack 桥接 {#slack-bridge}

参阅[从 Slack 回复](direct.md#slack)。
