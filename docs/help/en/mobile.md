# Mobile and PWA

Continue work on your CodeNomad backend host from a phone or tablet using either the native Android app or a mobile browser / installed PWA. Both clients connect to your host; projects, credentials and agent execution stay on the host.

## Android app {#android-app}

1. Download and install the signed Android `arm64` APK from CodeNomad releases.
2. Connect using the built-in QR scanner next to **Server address or link** (which handles both initial pairing and re-pairing), or paste a pairing link or trusted HTTPS server URL.
3. To update, open **Settings → Info → Updates** (or follow the in-app update notification) and choose **Install and restart** when a newer signed release is available. The first time, allow CodeNomad to install apps when Android asks; on Android 12 and later, later updates usually install without confirmation. Some phones, such as Xiaomi with HyperOS, open Android's installer instead, which asks you to confirm each update. The app closes once the update is installed; open it again.

Attaching files to prompts and saving downloads or diagnostic reports use Android's native system file picker (Storage Access Framework). Embedded web previews and SideCars open inside an Android WebView. Voice features (dictation, playback and live voice conversation) and system notifications are unavailable in the Android app; in-app notifications and notification history remain available.

## iPhone and iPad app {#ios-app}

1. From a CodeNomad Rune release, download the unsigned `CodeNomad-Rune-ios-<version>-unsigned.ipa`.
2. Install it with a sideloading tool such as Sideloadly, which signs it with your Apple account. With a free account, sign and install it again every 7 days; install newer versions the same way. On iOS 16 and later, turn on [Developer Mode](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) before opening it the first time.
3. Connect by entering a pairing link or trusted HTTPS server URL in **Server address or link**.

Attaching a device file or saving a download or report opens the system file picker. The iPhone app does not show embedded previews, scan QR codes or update itself; voice features and system notifications are unavailable.

## Connect from a phone or tablet {#connect}

Saved servers are available from **Browse** in an empty tab and **Settings → Servers**. [Restore remote tabs](projects.md#restore-remote-tabs).

1. On the host, open **Settings → Remote Access → Remote Control**, then choose **Start Remote Control**.
2. In the Android app, tap the QR scanner button beside **Server address or link** to scan the pairing QR code. In a mobile browser, scan the QR code with your device and open the link in the browser you intend to keep using.
3. Alternatively, configure [direct access](remote-access.md), enter or open the host's reachable trusted HTTPS URL, and sign in with its server password.

Remote Control requires device pairing; direct connections require routing, a reachable listener and authentication. Do not use `localhost` on the phone to reach your workstation. Losing site data or switching browser profiles can require sign-in or pairing again; see [Remote Control](remote-control.md). Where the tunnel is blocked, pair over a trusted HTTPS address instead; see [Pair over direct HTTPS](remote-control.md#direct-https).

For another device, you can [request access from a paired one](remote-control.md#add-device-from-paired-one).

## Install the PWA {#install-pwa}

1. Open the working CodeNomad URL over trusted HTTPS in a browser that supports installation.
2. In Chrome/Edge and similar browsers, use the address-bar install action or the browser's **Install CodeNomad** action when offered. On iPhone/iPad Safari, use **Share → Add to Home Screen**; the exact wording depends on the OS/browser.
3. Open the new launcher and complete sign-in or pairing there if its browser storage is separate.

Installation is per device/browser and origin. It does not install Node, Git or OpenCode on the phone, start a backend, or grant native desktop integrations. Removing the launcher does not delete host conversations; revoke a paired device separately when removing access.

### Secure context and certificates {#secure-context}

Remote PWA installation and microphone access need a browser-recognized secure context. Use a trusted HTTPS certificate matching the exact hostname/IP. A generated local certificate must be explicitly trusted by the client device/browser; a warning page or bypass is not a reliable installation setup. Browser localhost exceptions apply to that device, not to an HTTP LAN address for another host.

Do not turn off authentication or TLS verification to fix installation.

## Work with touch layouts {#touch-layout}

Use **Left panel** and **Right panel** controls to open navigation and tools. On narrow layouts, panels overlay the conversation rather than forcing a desktop-width canvas; opening one floating panel closes the other. Choosing a session in the floating session panel closes it to show your choice, even the session already shown; **Back** and **Forward** keep it open. Conversation-header actions move into their overflow menu when space is limited.

The composer keeps Agent, Model and Thinking in its footer. The field is sized relative to the conversation height without the on-screen keyboard. When the keyboard opens, the field can shrink temporarily to leave room for controls and messages, without changing your saved height proportion. Long drafts still scroll. On touch-only devices, sending does not reopen the on-screen keyboard, so you can read the reply; tap the composer to continue. While a session runs, the composer's **More actions** menu offers **Queue message** or **Steer now**, whichever your normal send does not do, without needing a hardware-keyboard shortcut. Opening an interruption temporarily compacts the composer without changing its saved height or draft. Answer permissions/questions in the dock above it, keeping the dock's action footer reachable. See [Conversations](conversations.md) and [Permissions](permissions.md).

## Capability and connectivity limits {#limits}

| Capability | Android app | Mobile browser / PWA |
| --- | --- | --- |
| Projects, conversations, files and permissions | Operate on the connected backend host. Device attachments and saving downloads or diagnostics use Android's native system file picker (Storage Access Framework); project references resolve on the host. | Operate on the connected backend host, subject to its access controls. Device attachments upload from the phone; project references resolve on the host. |
| Pairing and updates | Built-in QR scanner beside **Server address or link**; signed APK updates via **Settings → Info → Updates → Install and restart**. | Pair via system camera/link; UI updates are served from the connected host. |
| Browser preview | Embedded Android WebView preview (no desktop browser-automation tools or viewport presets). | Browser iframe fallback (dimensions only; no native guest-browser capabilities). |
| SideCar content and WebSockets | Depend on connection path; Remote Control blocks the SideCar content proxy and serves web previews, with their WebSockets, while the host allows them. See its [exact restrictions](remote-control.md). | Depend on connection path; Remote Control blocks the SideCar content proxy and serves web previews, with their WebSockets, while the host allows them. See its [exact restrictions](remote-control.md). |
| Voice and system notifications | Voice features and system notifications are unavailable; in-app notifications and history still work. | Microphone, clipboard, notifications and install prompt depend on browser/OS support, secure context and user permissions. |
| Native desktop windows and offline work | No local backend, desktop windows or offline workspace; projects, credentials and agent execution stay on the host. | Not supplied by installing the PWA. Static UI assets may be cached, but documents and API responses are not an offline workspace. |

Keep the backend reachable. Check whether an action completed before retrying it. Closing the PWA does not stop a standalone backend; quitting the host desktop app and its backend makes Remote Control unavailable until the next launch.

Each browser tab, including the installed PWA, keeps its open projects, selected conversations, unsent drafts and scroll positions for that tab: when the page reloads, or the mobile OS reloads it after an app switch or screen lock, they come back. A new tab, or a PWA the OS fully closed, opens with an empty tab. Turn this off for the tab with **Settings → General → Restore previous state**.
