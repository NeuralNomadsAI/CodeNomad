# Mobile apps and browser access

Continue work from the Android or iPhone/iPad app or from a mobile browser. Projects and agent execution stay on the connected host.

## Android app {#android-app}

1. Download and install the signed Android `arm64` APK from CodeNomad releases.
2. To pair, paste a link from the host into **Server address or link**, or scan its pairing QR code with the button next to that field.
3. To update, open **Settings → Info → Updates** (or follow the in-app update notification) and choose **Install and restart** when a newer signed release is available. The first time, allow CodeNomad to install apps when Android asks; on Android 12 and later, later updates usually install without confirmation. Some phones, such as Xiaomi with HyperOS, open Android's installer instead, which asks you to confirm each update. The app closes once the update is installed; open it again.

Attaching files to prompts and saving downloads or diagnostic reports use Android's native system file picker (Storage Access Framework). Embedded web previews and SideCars open inside an Android WebView. Voice features (dictation, playback and live voice conversation) and system notifications are unavailable in the Android app; in-app notifications and notification history remain available.

## iPhone and iPad app {#ios-app}

1. From a CodeNomad Rune release, download the unsigned `CodeNomad-Rune-ios-<version>-unsigned.ipa`.
2. Install it with a sideloading tool such as Sideloadly, which signs it with your Apple account. With a free account, sign and install it again every 7 days; install newer versions the same way. On iOS 16 and later, turn on [Developer Mode](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) before opening it the first time.
3. To pair, paste a link from the host into **Server address or link**.

Attaching a device file or saving a download or report opens the system file picker. Paste pairing links in **Server address or link**, install a newer IPA to update, and read notifications in the app. Use a supported browser for web previews or voice features.

## Connect from a phone or tablet {#connect}

Saved servers are available from **Browse** in an empty tab and **Settings → Servers**. [Restore remote tabs](projects.md#restore-remote-tabs).

1. On the host, open **Settings → Remote Access → Remote Control**, then choose **Start Remote Control**.
2. In the Android app, tap the QR scanner button beside **Server address or link** to scan the pairing QR code. In a mobile browser, scan the QR code with your device and open the link in the browser you intend to keep using.
3. If you connect over your own network instead, configure [direct access](remote-access.md) and use a [direct HTTPS pairing link](remote-control.md#direct-https). With a generated local CA, pair in a browser that trusts it. In the native apps, use a certificate for the advertised address that chains to a built-in trusted root, or pair through the Remote Control tunnel.

Direct HTTPS also needs a reachable address and a trusted certificate. After pairing, reopen the saved server or use the same HTTPS address to reconnect with the saved credential. If that credential is gone or expired, [pair again](remote-control.md#re-pair).

## Add CodeNomad to your home screen {#install-pwa}

1. Open the working CodeNomad URL over trusted HTTPS in your mobile browser.
2. Use your browser's own add-to-home-screen or install-site action, if offered. In Safari on iPhone or iPad, use **Share → Add to Home Screen**.
3. Open the new shortcut and pair there if it uses separate browser storage.

The launcher opens the site on this device and still uses the connected backend. To remove the device's access, [revoke it on the host](remote-control.md#paired-devices).

### Secure context and certificates {#secure-context}

Use trusted HTTPS matching the exact hostname or IP for remote browser access. Microphone access requires a browser-recognized secure context. If using a [generated local CA](remote-access.md#generated-certificates), install its CA certificate in the client device or browser's trust store.

Do not turn off authentication or TLS verification to fix installation.

## Work with touch layouts {#touch-layout}

Use **Left panel** and **Right panel** controls to open navigation and tools. On narrow layouts, panels overlay the conversation rather than forcing a desktop-width canvas; opening one floating panel closes the other. Choosing a session in the floating session panel closes it to show your choice, even the session already shown; **Back** and **Forward** keep it open. Conversation-header actions move into their overflow menu when space is limited.

The composer keeps Agent, Model and Thinking in its footer. The field is sized relative to the conversation height without the on-screen keyboard. When the keyboard opens, the field can shrink temporarily to leave room for controls and messages, without changing your saved height proportion. Long drafts still scroll. On touch-only devices, sending does not reopen the on-screen keyboard, so you can read the reply; tap the composer to continue. While a session runs, the composer's **More actions** menu offers **Queue message** or **Steer now**, whichever your normal send does not do, without needing a hardware-keyboard shortcut. Opening an interruption temporarily compacts the composer without changing its saved height or draft. Answer permissions/questions in the dock above it, keeping the dock's action footer reachable. See [Conversations](conversations.md) and [Permissions](permissions.md).

## Capability and connectivity limits {#limits}

| Capability | Android app | Mobile browser |
| --- | --- | --- |
| Projects, conversations, files and permissions | Operate on the connected backend host. Device attachments and saving downloads or diagnostics use Android's native system file picker (Storage Access Framework); project references resolve on the host. | Operate on the connected backend host, subject to its access controls. Device attachments upload from the phone; project references resolve on the host. |
| Pairing and updates | Built-in QR scanner beside **Server address or link**; signed APK updates via **Settings → Info → Updates → Install and restart**. | Pair via system camera/link; UI updates are served from the connected host. |
| Browser preview | Embedded Android WebView preview (no desktop browser-automation tools or viewport presets). | Browser iframe fallback (dimensions only; no native guest-browser capabilities). |
| SideCar content and WebSockets | Depend on connection path; Remote Control blocks the SideCar content proxy and serves web previews, with their WebSockets, while the host allows them. See its [exact restrictions](remote-control.md). | Depend on connection path; Remote Control blocks the SideCar content proxy and serves web previews, with their WebSockets, while the host allows them. See its [exact restrictions](remote-control.md). |
| Voice and system notifications | Voice features and system notifications are unavailable; in-app notifications and history still work. | Microphone, clipboard and notifications depend on browser/OS support, secure context and user permissions. |
| Workspace access | Uses the connected host. | Uses the connected host, including when opened from a home-screen launcher. |

Keep the backend reachable. Check whether an action completed before retrying it. A standalone backend keeps running when you close the browser. Quitting the host desktop app and its backend takes Remote Control offline until the next launch.

Each browser tab restores its projects, selected conversations, drafts and scroll positions when that tab reloads, including after an app switch or screen lock. A new browser tab opens with an empty project tab. To turn off restoration, use **Settings → General → Restore previous state**.
