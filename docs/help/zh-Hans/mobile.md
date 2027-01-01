# 移动应用与浏览器访问

用手机跟进对话、回应智能体并发送请求。项目和智能体仍在你的电脑或服务器上，它必须保持开机并运行 CodeNomad。

## Android 应用 {#android-app}

1. 从[下载](download.md)页面下载签名的 `arm64` APK 并安装。需要 Android 8.0 或更高版本。
2. 与你的电脑[配对](#connect)。

该应用会[自行更新](updates.md#desktop-update)。某些手机（例如搭载 HyperOS 的小米手机）会要求在 Android 安装程序中确认每次更新。

## iPhone 和 iPad 应用 {#ios-app}

该应用不在 App Store 中：需要用侧载工具安装。要求 iOS 16 或更高版本。

1. 从某个 CodeNomad 发行版下载 `CodeNomad-ios-<version>-unsigned.ipa`。
2. 用 Sideloadly 之类的工具安装，它会用你的 Apple 账户签名。使用免费账户时，每 7 天要重做一次。
3. 在设备上开启[开发者模式](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)，然后打开应用并[配对](#connect)。

更新时，应用会在所选渠道中检查包含此 IPA 的较新发行版，并打开发行页面，以便用同样方式安装较新的文件。

听写、朗读、实时语音和[语音通话](direct.md#voice-call)在两种应用中都可用。

## 从手机或平板连接 {#connect}

1. 在电脑上打开 **设置 → 远程访问 → 远程控制**，选择 **启动远程控制**。
2. 在手机应用中，用 **服务器地址或链接** 旁的按钮扫描二维码，或把链接粘贴到那里。使用浏览器时，用相机扫码，并在打算长期使用的浏览器中打开链接。

若要通过自己的网络连接，请使用[直接 HTTPS](remote-control.md#direct-https)。如果配对丢失，请[重新配对](remote-control.md#re-pair)。

## 把 CodeNomad 添加到主屏幕 {#install-pwa}

要像应用一样使用浏览器，请通过 HTTPS 打开 CodeNomad 并将它添加到主屏幕。在 Safari 中使用 **共享 → 添加到主屏幕**。如果快捷方式要求配对，请从那里配对。

这也是获得[手机提醒](settings.md#notifications)的方式：来自已安装的 Web 应用或兼容浏览器、通过 HTTPS、在已配对设备上。提醒从不显示消息文本。Android 和 iOS 应用仅在保持连接时发出通知。

### 安全上下文与证书 {#secure-context}

浏览器需要受信任的 HTTPS（名称或 IP 地址完全匹配）才能使用麦克风和其他功能。使用[CodeNomad 生成的证书](remote-access.md#generated-certificates)时，请在手机上安装其证书颁发机构。不要关闭证书检查。

## 使用触屏布局 {#touch-layout}

- **左侧面板** 和 **右侧面板** 在对话上方打开导航和工具，一次一个。
- 放不下的操作移入菜单。
- 在手机、竖屏平板和窄屏上，顶部的项目标签页会改为下拉选择器，并保留 **+** 和标签页操作。
- 发送后屏幕键盘不会重新弹出。点按消息框即可继续输入。
- 智能体工作时，[**更多操作**](conversations.md#follow-ups)让你将消息加入队列或立即插入。

## 功能与连接限制 {#limits}

| | Android 应用 | iPhone 和 iPad 应用 | 移动浏览器 |
| --- | --- | --- | --- |
| [网页预览](browser-sidecars.md#session-browser) | 支持 | 支持 | 支持，有限制 |
| 听写 | 提供商或 **系统** | 提供商 | 提供商或 **系统**，需通过 HTTPS |
| 通知 | 仅应用内 | 应用内 | 可接收手机提醒 |

- 离线时一切无法使用：请让电脑保持[唤醒](settings.md#keep-computer-awake)并运行 CodeNomad。可以关闭它的窗口。[停止服务器](desktop.md#windows-tabs)会切断访问。
- 你附加的文件来自手机。项目文件在电脑上读取。
- 启用 **恢复上次状态** 后，重新加载同一个浏览器标签页会恢复项目、草稿和对话中的阅读位置。新标签页从空白开始。
- 连接中断后，重新操作之前先检查该操作是否已经发生。
