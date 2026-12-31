# 认证与安全

任何能访问 CodeNomad 的人都可以通过 OpenCode 在承载它的电脑上运行命令。请像保护那台电脑的钥匙一样保护密码、配对链接和已配对设备。

## 已配对设备能做什么 {#paired-device-access}

已配对设备与电脑上的应用拥有相同权限：可以运行你的智能体、读取文件、更改设置和服务器密码，以及配对或撤销设备。只配对你愿意把整台电脑托付给它的设备和人。参阅[可用的功能](remote-control.md#remote-surface)。

要切断某台设备，打开 **设置 → 远程访问 → 远程控制 → 已配对设备**，选择 **撤销**。

## 选择服务器的认证方式 {#authentication}

其他设备通过[配对](remote-control.md)接入。在电脑本机上，桌面应用自动登录；浏览器使用密码。

| 方式 | 作用 |
| --- | --- |
| 在设置中设置的密码 | 以哈希形式保存在 `auth.json` 中，每次启动时使用。 |
| `CODENOMAD_SERVER_PASSWORD` 或 `--password` | 仅对本次运行生效，并覆盖已保存的密码。 |
| `--generate-token` | 打印一个令牌，仅可在电脑本机上于 60 秒内用于登录一次。 |

默认用户名是 `codenomad`。优先使用来自受保护服务设置的环境变量，而不是在命令中输入密码，后者会留在 Shell 历史中。

独立服务器需要以上某一种方式，或 `--remote-control`，才能启动。只用 `--remote-control` 时，如果还想从那台电脑的浏览器登录，请加上 `--generate-token`。

## 引导设置持久密码 {#bootstrap}

1. 在服务器上，不带密码变量或选项启动：

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. 在同一电脑的浏览器中打开 `<Local Connection URL>/auth/token#<token>`，使用打印出的地址以及 `CODENOMAD_BOOTSTRAP_TOKEN:` 之后的值。不要分享这段输出。
3. 打开 **设置 → 远程访问 → 直接访问（局域网，高级） → 服务器密码**。
4. 选择 **设置密码**，如果已有密码则选择 **修改密码**。输入两次，至少八个字符，然后选择 **保存密码**。

令牌只能使用一次，有效 60 秒，且不能从其他设备使用。如果已过期，重启服务器获取新令牌。

不要编辑或公开 `auth.json`。如果无法读写它，请修复权限，而不是关闭认证。设置无法替换启动时给出的密码：请先不带该密码重启。

## 浏览器登录与撤销 {#sessions}

浏览器登录在 24 小时未使用、总计七天或服务器重启后失效。退出登录会结束它。更改密码会让该用户的所有浏览器退出登录。已配对设备是另一回事：请逐个撤销。

重新登录后，重复上一个操作之前先检查它是否已经发生。

如果认为有人闯入：

1. 切断网络访问并设置新密码。
2. 重启服务器（桌面端：**设置 → 信息 → 故障排查 → 重启服务器**），让所有浏览器退出登录。
3. 在 **已配对设备** 下对未知设备选择 **撤销**。
4. 清除被撤销设备可能留下的东西：[聊天应用](direct.md#chat-apps)中未知的聊天和机器人，以及未使用的[邀请](remote-control.md#invite-someone)。如果还想关闭隧道，选择 **停止远程控制**。
5. 检查你的文件、提供商账户和 OpenCode 活动：切断访问前启动的工作可能仍然执行过。

## 保护传输与监听暴露面 {#transport}

其他设备只通过 HTTPS 连接。不要通过关闭检查来绕过证书警告：请[设置受信任的 TLS](remote-access.md#tls)。

`--dangerously-skip-auth` 或 `CODENOMAD_SKIP_AUTH` 会取消本地 HTTP 上的密码：任何能访问它的人（包括经由反向代理）都能进入。请保持关闭。

[让反向代理指向 HTTPS 地址](remote-access.md#upgrading)。使用本地 HTTP 地址的代理获得与电脑本机相同的权限，需要自己的访问控制。

## 了解主机边界 {#host-boundary}

CodeNomad 不是沙箱，也不是隔离多个用户的方式。`--workspace-root` 和 `--unrestricted-root` 只改变你能打开哪些文件夹。智能体、命令、插件和 MCP 工具以运行服务器的用户的权限和凭据行事。服务器设置和共享的 OpenCode 服务也会影响你的其他项目。要真正隔离，请使用单独的系统账户、容器或虚拟机，以及[权限](permissions.md)。

[SideCar](browser-sidecars.md) 页面作为 CodeNomad 的一部分运行，可以用你已登录的会话行事：只添加你像信任 CodeNomad 一样信任的服务。**设置 → SideCars** 中的 **通过 HTTPS 打开 SideCars** 还让已配对浏览器可以使用它们。桌面应用会以[没有这种权限](browser-sidecars.md#register-sidecar)的方式打开本机的部分工具。

安装[扩展](extensions.md)之前请先检查。

## 保护凭据和诊断信息 {#privacy}

OpenCode 保存你的提供商连接和对话。CodeNomad 不会把提供商密钥发给浏览器。谁会收到你的数据，参阅[提供商](providers.md)和[语音](voice.md#privacy)。

- 绝不要把密码、令牌、配对链接或 Cookie 贴到 Issue、截图或共享日志中。
- 不要上传你的配置文件夹：`auth.json`、`runtime.json`、私钥和隧道身份都是机密。请加密其备份。
- 分享日志、网络抓包或对话之前，删除密钥、路径、地址和姓名。

[报告错误](support.md#report-a-bug)不会把地址、路径、凭据或对话填入表单。请检查你自己添加的内容。
