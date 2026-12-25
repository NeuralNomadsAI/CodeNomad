# 直接远程访问

通过自己的网络或 VPN 从另一台设备打开 CodeNomad，不经过中继。要在不开放端口的情况下从任何地方访问，请改用[远程控制](remote-control.md)。

直接连接的设备使用 HTTPS，且必须配对。公开服务器之前请阅读[安全](security.md)。

## 启用直接访问 {#enable-direct-access}

1. 在运行 CodeNomad 的电脑上，打开 **设置 → 远程访问**，展开 **直接访问（局域网，高级）**。
2. 在 **监听模式** 下开启 **允许其他 IP 连接**，然后选择 **确认**。
3. 选择 **文件 → 完全退出**，然后重新打开 CodeNomad。
4. 使用某个 **可访问地址** [配对你的设备](remote-control.md#direct-https)。

已配对的浏览器打开同一 HTTPS 地址即可重新连接。**显示二维码** 显示该地址，不含配对码。

### 细节与限制 {#direct-access-details}

- 要停止，关闭开关，完全退出并重新打开：在此之前服务器仍在监听。如果使用反向代理，还要移除它的路由。
- 要更改 HTTPS 端口，在 **端口** 中输入（1024 到 65535，留空表示 9898），选择 **保存**，完全退出后重新打开。通过直接 HTTPS 配对的设备必须重新配对。
- 如果启动时端口被占用，CodeNomad 会使用一个空闲端口，并显示在 **可访问地址** 中。
- CodeNomad 不会设置你的防火墙、端口转发、DNS 或 VPN。只让你打算允许的设备访问该端口。

## 选择访问路径 {#access-paths}

| 你想要 | 操作 |
| --- | --- |
| 在同一电脑上使用浏览器 | 无需更改：打开本地地址。 |
| 通过自己的网络或 VPN 连接 | [启用直接访问](#enable-direct-access)。 |
| 把 CodeNomad 放在自己的域名后面 | 设置[反向代理](#upgrading)。 |
| 从任何地方连接，无需开放端口 | 使用[远程控制](remote-control.md)。 |
| 访问可通过 SSH 连接的服务器 | [把它保存为 SSH 服务器](#saved-servers)。 |

### 局域网上的无界面服务器 {#headless-local-network}

1. [在你的网络上启动服务器](server.md#local-network)。
2. 在服务器的终端中，以同一用户运行 `codenomad-rs pair`，并使用与服务器相同的 `--config` 或 `CLI_CONFIG`。在终端中启动时，服务器会替你打印该命令。
3. 在另一台设备上打开链接或扫描二维码。

有多个地址时，`pair` 会选一个并列出其他地址。用 `--address` 指定，例如 `codenomad-rs pair --address https://192.0.2.10:9898`。在[远程控制](remote-control.md)运行时，这也能得到直接链接。

### 监听地址 {#binding-matrix}

- `--host` 设置 HTTPS 的监听位置。默认为 `127.0.0.1`（仅本机）；`localhost` 含义相同。
- 明文 HTTP 始终只监听 `127.0.0.1`，桌面应用中也一样。
- `--host` 接受本机、私有 IPv4 地址或唯一本地 IPv6 地址。不能指定公网地址，但 `0.0.0.0` 和 `::` 也会监听机器拥有的任何公网地址：这种情况下，请指定私有地址或使用防火墙。
- `0.0.0.0` 监听所有 IPv4 接口。`::` 监听所有 IPv6 接口，在系统允许时也监听 IPv4。不接受 IPv6 区域标识符。

端口请参阅[地址和端口](server.md#addresses)。

## 管理员策略 {#administrator-policy}

要固定监听地址，为整台机器设置 `CODENOMAD_LOCKED_HOST` 并重启 CodeNomad（桌面端请先选择 **文件 → 完全退出**）。它优先于 `--host`、`CLI_HOST` 和 **允许其他 IP 连接**。使用内网地址，或用 `127.0.0.1` 只允许本机。

要禁止远程控制和配对，参阅[远程控制策略](remote-control.md#administrator-policy)。

## 接受的 HTTPS 地址 {#upgrading}

要使用自己的域名或反向代理，在 `CODENOMAD_ALLOWED_ORIGINS` 中列出设备将打开的地址：

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. 先在服务器上[设置密码](security.md#bootstrap)。
2. 给代理配置一个你的设备针对该名称信任的证书。
3. 让代理指向服务器的 HTTPS 地址（而不是 HTTP 地址），并保留 `Host` 和 `Origin` 头。代理必须信任服务器的证书。
4. 使用该地址[通过直接 HTTPS 配对](remote-control.md#direct-https)：在 **HTTPS 地址** 中选择它，或运行 `codenomad-rs pair --address https://code.example.test`。

更新服务器后，请重新加载已打开的标签页和窗口。如果你单独托管 Web 界面，请在更新服务器之前先更新并重新加载它。

### 细节与限制 {#origin-details}

- 多个地址用逗号分隔。给出协议、主机和任何非默认端口，不含路径、凭据或通配符。条目无效会导致服务器无法启动。
- 直接访问只支持 HTTPS 地址。
- 使用生成的证书时，如有需要，把代理使用的名称或 IP 添加到 `CLI_TLS_SANS`。
- 不发送 ALPN 协议的代理（如 nginx）收到的证书与 CodeNomad 应用相同：即会过期的第一张证书。若要让代理验证服务器，请[提供自己的证书](#custom-certificates)。

## 配置受信任的 TLS {#tls}

在直接 IP 地址上，CodeNomad 应用会用配对链接检查生成的证书，因此无需安装任何东西。浏览器以及你自己的域名需要设备信任的证书：请提供证书，或安装 CodeNomad 的证书颁发机构。不要关闭证书检查。

如果仍有警告，请检查名称或 IP 地址、证书有效期以及设备的受信任证书。

### 使用自己的证书 {#custom-certificates}

1. 使用覆盖浏览器打开的确切名称或 IP 地址的证书。
2. 用 `--tls-key <path>` 和 `--tls-cert <path>`（PEM 文件）启动服务器，如果需要证书链，再加 `--tls-ca <path>`。
3. 重启，然后使用匹配的 **HTTPS 地址** 配对。

这些文件由你自己续期，并需重启以加载；CodeNomad 从不改写它们。`--tlsSANs` 无法向你的证书添加名称。请对私钥保密。

### 使用生成的本地 CA {#generated-certificates}

如果没有自己的证书，CodeNomad 会在其[配置](server.md#storage)的 `tls/` 文件夹中创建一个。

1. 添加设备将使用的名称或 IP 地址：`CLI_TLS_SANS`，或 `--tlsSANs "host.example.test,192.0.2.10"`。使用 `0.0.0.0` 时，请包含你的网络 IP。
2. 重启 CodeNomad。
3. 通过你信任的渠道把 `tls/ca-cert.pem` 复制到每台设备，并添加到受信任证书。

绝不要分享 `tls/ca-key.pem` 或 `tls/server-key.pem`。

服务器证书有效期为 820 天；启动时若剩余三天或更短，会沿用同一密钥续期。通过直接 HTTPS 配对的 CodeNomad 应用保持配对，信任该机构的浏览器无需任何操作。证书颁发机构有效期为十年。到期前，CodeNomad 会用同一密钥签发新的证书颁发机构：请在浏览器现有的那个到期前，把新的 `tls/ca-cert.pem` 复制到每个浏览器。

如果密钥可能已经泄露，请删除 `tls/server-key.pem` 和 `tls/ca-key.pem` 并重启。然后[重新配对应用](remote-control.md#re-pair)，并在每个浏览器中替换旧的证书颁发机构。

## 保存远程服务器 {#saved-servers}

保存其他 CodeNomad 服务器，方便随时打开它们的项目。在 **设置 → 服务器** 中，把地址或配对链接粘贴到 **服务器地址或链接**。已配对设备与电脑共享此列表。

**编辑服务器** 更改它的 **URL** 或 **名称**。**移除** 在你确认后关闭本窗口中它的标签页；对于临时项目，**丢弃** 会删除其文件和对话，而 **保留** 会保留它们。

对于通过 SSH 访问的服务器：

1. 在其上启动 CodeNomad，并确认本机有 OpenSSH、密钥认证，且 `known_hosts` 中有该服务器的密钥。
2. 选择 **添加 SSH 服务器**。在 **URL** 中输入服务器的本地地址（`http://127.0.0.1:<port>`），在 **SSH 主机（可选）** 中输入主机或别名。选择 **保存**。
3. 在 **浏览** 下打开它，使用它的 CodeNomad 用户名和密码登录。

### 细节与限制 {#saved-servers-details}

- **这不是此服务器的配对链接。** 表示该链接属于另一个地址：请复制所选服务器的完整链接。
- **跳过 TLS 验证** 会取消对你是否连到正确服务器的检查：请避免使用。配对时总是检查证书。

## 在标签页中打开远程项目 {#remote-project-tabs}

1. 在空白标签页中打开 **浏览**，选择已保存的服务器，或把新的配对链接粘贴到 **服务器地址或链接**。
2. 如有提示，在 **最近的标签页** 下登录。
3. 在那里打开最近的项目。要打开其他文件夹，选择服务器的 **浏览文件夹** 按钮，进入该文件夹并选择 **打开**。

在标签栏中，服务器图标标记远程项目。

### 细节与限制 {#remote-tabs-details}

- **最近的标签页** 为每台设备保留单独的历史。选择某部已配对手机可查看其最近和打开中的标签页；打开其中一个不会关闭它在手机上的打开状态。
- 在电脑上，本地文件夹使用系统的文件夹选择器。
- 重启后要找回标签页，参阅[恢复远程标签页](projects.md#restore-remote-tabs)。

### 连接已保存的服务器 {#connect-server}

如果配对已过期，为同一地址创建新链接，并粘贴到 **最近的标签页** 下该服务器的表单中。
