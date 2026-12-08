# 直接远程访问

经局域网或 VPN 直接访问时，请使用 CodeNomad 的 HTTPS 监听器及对应地址的配对链接。[远程控制](remote-control.md) 使用无需开放入站端口的隧道。

## 选择访问路径 {#access-paths}

| 路径 | 需要管理的内容 |
| --- | --- |
| 主机上的浏览器 | 使用打印的环回 HTTP 地址和本地身份验证。 |
| 局域网或 VPN | 将 HTTPS 绑定到可达接口，限制防火墙访问，建立证书信任并配对各设备。 |
| SSH 转发 | 经 SSH 转发打印的环回 HTTP 端口，并使用本地身份验证。 |
| 远程控制 | 从主机配对设备；其较窄界面和生命周期参阅[远程控制](remote-control.md)。 |

绑定不会创建防火墙规则、端口转发、DNS 或 VPN。不要向互联网发布未认证 HTTP 监听器。工作区根目录不是安全沙箱；公开服务器前阅读[安全](security.md)。

## 启用直接访问 {#enable-direct-access}

1. 在主机设置中打开 **远程访问**，展开 **直接访问（局域网，高级）**。
2. 在 **监听模式** 中开启 **允许其他 IP 连接**，选择 **确认**，然后关闭该配置文件的所有窗口。
3. 重新启动 CodeNomad 前，请将 `CLI_TLS_SANS` 设置为浏览器实际使用的局域网 IP 地址，多个地址以逗号分隔。例如，在 PowerShell 中使用 `$env:CLI_TLS_SANS = "192.168.1.10"`，或在 POSIX shell 中使用 `export CLI_TLS_SANS="192.168.1.10"`。从同一终端运行 CodeNomad 桌面可执行文件，查看 **可访问地址**，并在浏览器中配置[证书信任](#tls)。
4. 在主机的 **远程控制 → HTTPS 直接配对** 下选择 **创建 HTTPS 配对链接**，然后在该设备上打开链接。参阅[通过直接 HTTPS 配对](remote-control.md#direct-https)。

此开关用于桌面应用的后端。独立服务器应在启动时设置 `--host`。要恢复环回绑定，请关闭开关并重启应用，或使用 `--host 127.0.0.1` 启动独立服务器。请在[远程控制](remote-control.md)中管理隧道和已配对设备。

### 监听器绑定矩阵 {#binding-matrix}

`--host` 默认为 `127.0.0.1`；`localhost` 会规范化为该地址。以下规则适用于已启用监听器：

| 启动/模式 | HTTP 绑定到 | HTTPS 绑定到 |
| --- | --- | --- |
| 独立，仅 HTTPS（默认） | 仅私有回环监听器 | `--host` |
| 独立服务器，仅 HTTP | `127.0.0.1`（默认值，也是唯一可绑定的地址） | — |
| 独立，双监听器 | `127.0.0.1`，不受 `--host` 影响 | `--host` |
| 原生桌面后端 | HTTP 监听器始终在 `127.0.0.1`，包括宿主内部监听器 | 启用 HTTPS 时为 `--host` |

HTTPS 监听器接受环回地址、私有 IPv4、唯一本地 IPv6 和通配绑定。`--host` 接受 IP 地址或 `localhost`。`0.0.0.0` 监听所有 IPv4 接口；`::` 监听 IPv6，系统允许双栈时也监听 IPv4。请使用显示的可达地址。

对独立 HTTPS 部署，请先按[初始化流程](security.md#bootstrap)设置本地管理。将示例中的 `192.168.1.10` 换成服务器的实际局域网 IP：

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

仅使用环回 HTTP 时，请使用已配置的密码。首次设置时，请加上 `--generate-token` 并按[初始化流程](security.md#bootstrap)操作。

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

不要假定端口是 9898 或 9899：省略端口时，繁忙会回退。显式非零的 `--https-port`，或启用 HTTP 时的 `--http-port`，会固定端口，无法绑定则失败；`0` 请求操作系统分配。本次运行以打印的 **Local Connection URL**、**Remote Connection URL** 和刷新的**可访问地址**为准。参阅完整[服务器 CLI 参考](server.md)。

## 管理员策略 {#administrator-policy}

管理员可在系统范围设置 `CODENOMAD_LOCKED_HOST` 并重启 CodeNomad，以固定监听地址。它优先于 `--host`、`CLI_HOST` 和 **允许其他 IP 连接**。使用内部网络地址进行直接 HTTPS 配对，或使用 `127.0.0.1` 仅限本地访问。`CODENOMAD_REMOTE_CONTROL=disabled` 会关闭隧道，阻止新配对和已有设备凭据，也适用于直接 HTTPS。参阅[管理员策略](remote-control.md#administrator-policy)。

## 接受的 HTTPS 地址 {#upgrading}

直接配对使用链接中公布的 HTTPS IP 地址及端口。服务器根据绑定 IP（通配绑定时为接口 IP）推导接受的源。证书 SAN 用于标识 TLS 验证的主机；浏览器写入请求必须来自匹配的源。

使用环回 HTTP 管理密码和远程控制、提交初始化令牌，以及直接访问 [SideCar](browser-sidecars.md#register-sidecar) 内容。参阅[可用和不可用界面](remote-control.md#remote-surface)。

## 配置可信 TLS {#tls}

### 提供自己的证书 {#custom-certificates}

1. 使用 SAN 包含公布 IP 地址的证书。对于私有局域网 IP，请使用[生成的本地 CA](#generated-certificates)或浏览器信任的其他 CA；公共 CA 不能为私有 IP 签发证书。
2. 同时提供 PEM 格式的 `--tls-key <path>` 和 `--tls-cert <path>`。部署需要 CA 链/证书包时，添加 `--tls-ca <path>`。
3. 重启 CodeNomad，然后在信任该证书的浏览器中打开使用此 IP 的直接配对链接。

自定义证书文件在启动时读取，CodeNomad 绝不重写。续期及加载续期文件所需重启由你负责。`--tlsSANs` 配置生成的证书，无法为提供的证书添加名称。保护私钥，只信任已验证主机身份的证书。

### 使用生成的本地 CA {#generated-certificates}

启用 HTTPS 且未提供密钥/证书对时，CodeNomad 会在配置根目录下创建本地 CA 和服务器证书：

| 文件 | 用途 |
| --- | --- |
| `tls/ca-cert.pem` | 公共 CA 证书，可安全分发给你管理的客户端。 |
| `tls/ca-key.pem` | CA 私钥；绝不分发。 |
| `tls/server-cert.pem` | 服务器证书。 |
| `tls/server-key.pem` | 服务器私钥；绝不分发。 |

1. 通配监听器会公布接口 IP。请将这些 IP 显式提供给要生成的证书：启动前为桌面应用设置 `CLI_TLS_SANS`，或向 `codenomad-rs serve` 传入 `--tlsSANs "192.168.1.10,192.168.1.11"`。请填写浏览器实际使用的局域网地址。
2. 重启后端以生成/重新检查证书。
3. 通过可信渠道核实主机和 CA，仅将 **CA 证书**导入每个目标浏览器使用的信任存储。

在私有局域网中进行浏览器配对时，请信任生成的 CA，并使用公布的 IP 地址。原生应用使用内置 WebPKI 根证书，忽略设备安装的 CA。原生应用请通过[远程控制隧道](remote-control.md#start-and-pair)配对。

生成的服务器证书有效期为 30 天。启动时若距离到期不足三天、缺少所需 SAN、验证失败或私钥缺失，则会续订证书。CA 有效期为 365 天；若过期、验证失败或缺少私钥，启动时会替换 CA 并重新签发服务器证书。浏览器必须信任替换后的 CA。请安排在到期前重启。

出现证书警告时，请检查主机名、SAN、信任存储和有效期。远程浏览器访问及[麦克风访问](mobile.md#secure-context)请使用受信任的 HTTPS。

## 保存远程服务器 {#saved-servers}

在本地设置中使用 **服务器**；若主机允许，也可在已配对的浏览器中使用。

在**设置 → 服务器**中，将地址或配对链接粘贴到**服务器地址或链接**，或输入后按 Enter。这样会保存服务器，但不会打开项目。**编辑服务器**可修改 **URL** 或可选的**名称**；URL 和 TLS 策略相同时，离线也能改名。确认后，**移除**会关闭当前窗口中该服务器的标签页并移除其最近快捷方式。临时项目可选择**保留**或**丢弃**；丢弃会删除其文件和会话。其他项目和会话仍保留在服务器上。

CodeNomad 主机需要安装 OpenSSH，且目标端必须已运行 CodeNomad。 在 **设置 → 服务器** 中选择 **添加 SSH 服务器**。输入从 SSH 主机访问 CodeNomad 的 **URL**、**SSH 主机（可选）**或别名，然后选择 **保存**。配置可离线保存。OpenSSH 需要密钥认证和 `known_hosts` 中已验证的主机密钥。请登录该服务器上的 CodeNomad；HTTPS 证书仍会验证。

服务器编辑器中有**跳过 TLS 验证**复选框。**服务器地址或链接**输入框仅在该地址的证书验证失败后提供此选项；更换地址会清除选择。配对始终验证 TLS。

## 在标签页中打开远程项目 {#remote-project-tabs}

在空白标签页中，选择 **浏览**，再选择服务器。将地址或配对链接粘贴到 **服务器地址或链接** 以保存服务器。若有提示，请登录。点击文件夹可进入；在路径字段中按 Enter 或选择 **打开**（箭头）即可打开。**返回浏览** 返回服务器列表。

本地和远程项目在同一窗口中打开。浏览时，**最近的标签页** 显示所选服务器的快捷方式。混合列表为在此打开的远程项目显示服务器图标和名称。 [恢复远程标签页](projects.md#restore-remote-tabs)。

在 **设置 → 服务器** 中，**打开** 会在 **浏览** 中选中服务器。如果已有空白标签页，就复用其中一个。

### 重新连接已保存的服务器 {#connect-server}

若配对过期，请将同一地址的新链接粘贴到服务器或项目行的连接表单。
