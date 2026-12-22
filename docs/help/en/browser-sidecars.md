# Browser previews and SideCars

Iframe previews and SideCars refuse connections to CodeNomad's own listening addresses and ports, including DNS aliases. Use your application's separate server port.

## Open a session browser {#session-browser}

1. In a conversation's toolbar, choose **Open web preview**.
2. In the preview toolbar, enter a credential-free `http://` or `https://` address in **Preview URL**, then choose **Go** or press Enter. Use **Back**, **Forward** and **Refresh** in the toolbar.
3. Choose **Close preview** to return to chat. Reopen it in the same tab and conversation to load the saved URL.

Service workers stay disabled in remote previews.

Clicking a `localhost` or `127.0.0.1` link in a conversation opens it in your system browser, where the address refers to your device. To preview it on the project’s server, choose **Open web preview** and enter the URL there.

Save unsent forms and other page work before closing the preview or choosing **Open here**. Moving a floating preview, switching servers or reconnecting a remote preview can reload the page.

On desktop, choose **Floating window** in the preview toolbar to detach the session's preview into a floating window while keeping the conversation visible in the main window. Choose **Dock in conversation** or the conversation header's preview toggle to dock it back; closing the floating window closes the preview. Agents can use the preview even when its floating window is minimized. **Comment mode** and the **Viewport size** picker remain available when the preview is docked. Detaching and docking keep the page running, including unsent form entries, selected files and the agent’s browser tab.

With startup restoration enabled, activating a tab that had a preview open can reload the saved page once its conversation reconnects. CodeNomad saves the current position and up to 64 URLs per session within a shared window storage limit. Save form entries before closing the page. A reload starts a fresh document.

Remote project previews use the project’s server and show the application URL. Closing the preview or its tab, disconnecting the server, or quitting ends the live page. Unsaved page work is lost. Keep internal loading addresses private.

**Close preview** keeps the address and history for that session on that server. Closing the tab while its preview is open discards them unless another tab also has that preview selected. If a saved address has no server identity, enter it again on the intended server.

**Open web preview** stays visible for an active conversation. Remote preview access depends on the host’s policy.

On desktop, remote previews behave like local ones: context menus, the clipboard, link dragging and downloads work, as do printing and page dialogs on Windows and Linux. An internal loading address copied from a link or printed with a page only opens on this computer while the preview is open. Camera, microphone, location and notifications stay denied. Save page work before closing.

For Remote Control, **Web previews** is on by default under **Settings → Remote Access → Remote Control** on the host. Turning it off blocks access and ends active previews and their WebSockets. The **Open web preview** button stays visible. Signing out of a paired browser clears its device cookie and revokes that device’s preview access. You can also end device access with [**Revoke** on the host](remote-control.md#paired-devices).

## Shared sign-ins and automation boundaries {#signins-automation}

The desktop automation restart (`codenomad.act`, `restart`) relaunches the inspected profile, configuration and build. It inspects the original window again if restored; otherwise it reports the missing window and leaves other windows uninspected. A successful inspection during reconnection takes precedence.

If the restart is cancelled, use `codenomad.inspect` with `targets: true` to list the open windows, then inspect the window you want by its `target`.

Native previews share cookies, sign-ins and site storage across projects/sessions within the same desktop engine and profile/configuration scope, separately from the trusted CodeNomad renderer. Logging out of a site in one preview affects other previews using that store. Documents, forms, session storage, navigation histories and automation attachments belong to each session.

Each desktop window can have at most one native preview per session. If a duplicate tab shows **Preview open in another tab**, choose **Go to tab** to find it, or **Open here** to move it to this tab. On the same server, a direct docked preview keeps the live page. A floating preview reopens docked at the saved address. Closing the owning tab ends the live page and frees the preview for another tab.

When several windows have a preview for the same session, automation prefers an available page, then an active preview, then the window it used most recently.

Agents can open, navigate and snapshot their session's preview with OpenCode's browser tools (OpenCode 2.4.2 or later) while its project is connected in the desktop app. The preview keeps the same page when you switch projects or conversations. Windows input and PNG capture also target the background preview; if WebView2 refuses an operation while hidden, show the preview and inspect the page before retrying. In a local preview, `localhost` is this computer, even when OpenCode runs in WSL. A saved remote project's preview runs through that project's server, so `localhost` means the remote server.

The agent takes a snapshot before acting on or capturing the preview. If the preview changes, the command stops instead of using a different preview.

On Windows, an agent can attach files to a form in the embedded preview with `browser.files.upload` without opening a file picker. It takes up to eight files from the machine running OpenCode (5 MiB total) and requires permission to read them.

| Client | Preview implementation | Agent browser automation | Mobile presets |
| --- | --- | --- | --- |
| Windows desktop | Embedded WebView2 preview; downloads, dialogs and printing | Open, navigate, snapshot, native input, PNG capture and file input upload. JavaScript (`browser.evaluate`) is available in direct previews. | Android/Chromium identity, touch and pixel-density emulation |
| macOS and Linux desktop | Embedded WKWebView (macOS) or WebKitGTK (Linux, X11 window required) preview; downloads; dialogs and printing on Linux | Open, navigate, snapshot and scripted selection. Native pointer and keyboard input, PNG capture, file upload and JavaScript evaluation are unavailable. | WebKit mobile identity and CSS viewport; native density/input limits |
| Android app | Embedded Android WebView preview | No local desktop preview target | Fits available preview area |
| Web browser / remote view | Iframe fallback | No local desktop preview target | Dimensions only |

Turn on **Comment mode** in the preview toolbar (available on desktop and web previews), select an element on the page, enter your note, and choose **Add comment** to append it to the conversation draft. For sites blocking iframe embedding in a browser view, open them in an external browser.

On desktop, new tabs open in the same preview. **Back** returns to the previous page. In a direct Web preview, popups such as sign-in windows and additional URLs opened by an agent open in separate floating child windows (up to eight per session) with their own browser tab identifiers, so the original page keeps your form entries. Closing the owning preview closes its child windows. Remote previews and SideCars stay in a single view. On Windows, site-initiated popups and new-tab requests require a user gesture.

Typed/restored addresses accept credential-free HTTP(S); sites can also open blank and same-origin blob documents. File and app schemes are blocked. Desktop preview downloads save to your downloads folder, keep existing files and require you to open the result yourself. On Android, remote previews suppress downloads; an unrestricted preview hands eligible download URLs to the system's external opener. Camera, microphone, location and notifications are denied; classified permissions use consent, unknown requests show an error. Windows and Linux previews handle page `alert`, `confirm` and `prompt` dialogs and printing.

Save page work before closing or reloading the owning CodeNomad window.

## Choose one of six viewport templates {#templates}

1. Open the compact **Viewport size** trigger in the preview toolbar (shown as the current device icon and a chevron).
2. Select a preset from the listbox using the pointer or arrow keys and Enter (`Escape` closes the list and returns focus to the trigger). Choose the portrait or landscape preset for the orientation you want.
3. On desktop previews, expect a reload when entering, changing or leaving mobile emulation.

- **Responsive viewport** uses the available preview space.
- **Desktop viewport (1440 x 900)**
- **Tablet viewport (768 x 1024)**
- **Tablet landscape (1024 x 768)**
- **Mobile viewport (390 x 844)**
- **Mobile landscape (844 x 390)**

On Windows desktop, mobile presets set Android/Chromium identity, orientation, touch and pixel density (DPR 2.75) on the owned preview only. On macOS and Linux desktop, they apply a WebKit mobile identity and fit CSS viewports independently of app zoom; native density and input limits apply. On all three platforms, the page reloads when entering, changing or leaving mobile emulation. In a web browser's iframe fallback, presets resize dimensions only. These profiles provide layout references; phone keyboards, system bars and mobile OS text settings stay outside their scope. Save page work before changing presets because a reload can discard unsent page state.

## Register a SideCar {#register-sidecar}

1. Start the web tool separately on the CodeNomad backend host, listening on `127.0.0.1:<port>`.
2. Open **Settings → SideCars**. Enter **Name** and **Port**; check the derived **Base path** (`/sidecars/<id>`).
3. Set **Protocol** to match the upstream service, and choose **Prefix mode**.
4. Choose **Add SideCar**, then **Open preview** beside the running service. [project tabs](projects.md#open-project).

SideCars appear in **Recent tabs** on the device that opened them, including those hosted on a saved server.

| Choice | Exact effect |
| --- | --- |
| HTTPS (form default) | CodeNomad connects to the upstream as `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad connects to the upstream as `http://127.0.0.1:<port>`. The public CodeNomad connection keeps its own TLS setting. |
| Strip prefix (default) | `/sidecars/<id>/path` is forwarded upstream as `/path`. |
| Preserve prefix | `/sidecars/<id>/path` is forwarded upstream unchanged. Configure the service's own base path to match. |

Registration is server configuration, shared by its clients; it neither installs nor starts the service. The port is on the backend host, not your viewing laptop or phone. Removing registration does not stop the separately launched process. Closing its tab does not stop it either.

If unreachable, check the process and port on the backend. If HTML loads but assets or WebSockets fail, check the tool’s base path and prefix mode. Use **Edit** on the existing SideCar row in **Settings → SideCars** to correct its registration. Keep the upstream service bound to loopback. SideCar applications can expose a terminal or files with the server account’s authority; trust their users and configuration.

A SideCar is a trusted extension of CodeNomad, not a sandboxed preview: its page runs with CodeNomad's own origin, so its scripts can use CodeNomad with your signed-in access. Register only services whose code you trust. CodeNomad does not forward its own sign-in cookies to the service, while the service's own cookies are kept.

SideCar pages (`/sidecars/`) and WebSockets use host loopback by default. To open them from other devices, turn on **Open SideCars over HTTPS** in **Settings → SideCars** on the host and use a [browser paired over direct HTTPS](remote-control.md#direct-https). The [Remote Control tunnel](remote-control.md#remote-surface) blocks SideCar pages and WebSockets. Paired devices can still use the registration API (`/api/sidecars`). Live web previews (`/previews/`) use their own capability tokens and remain available while enabled.

In an empty tab, **Browse → SideCars** opens Settings on the primary host. Use **Server** to switch machines and add, edit or remove SideCars there. Remote SideCars open in isolated preview tabs without access to CodeNomad or its cookies.

## OpenVSCode Server recipe {#openvscode}

1. On the backend host, run Docker with the service bound to loopback:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Register **Name** `VSCode`, **Port** `8000`, **Protocol** `HTTP`, **Prefix mode** **Preserve prefix**.
3. Verify the displayed base path is `/sidecars/vscode`, then open the SideCar.

This shell recipe mounts your home directory into the container; use a narrower mount if that is all the editor should access. The service's `--server-base-path` must exactly match the registration. Stop the container separately when finished; deleting the SideCar does not remove it or its files.

## ttyd terminal recipe {#ttyd}

1. On the backend host, start a writable shell terminal bound to loopback:

```sh
ttyd --interface 127.0.0.1 --writable zsh
```

2. Register **Name** `Terminal`, **Port** `7681`, **Protocol** `HTTP`, **Prefix mode** **Strip prefix**.
3. Open the SideCar at its displayed `/sidecars/terminal` base path.

The terminal runs with the privileges of the account that started ttyd. Choose a different shell if `zsh` is unavailable. Use the actual port if you changed ttyd's default, and stop ttyd separately when finished. Authenticate and protect CodeNomad access; a writable terminal is not a sandbox.
