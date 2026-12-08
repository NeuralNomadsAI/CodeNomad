# Browser previews and SideCars

Iframe previews and SideCars refuse connections to CodeNomad's own listening addresses and ports, including DNS aliases. Use your application's separate server port.

## Open a session browser {#session-browser}

1. In a conversation's toolbar, choose **Open web preview**.
2. Enter a credential-free `http://` or `https://` **Preview URL**, then **Open preview**. Use the toolbar to navigate, refresh and go Back/Forward.
3. Use the preview's close button to return to chat. Reopen it in the same tab and conversation to continue.

Service workers stay disabled in remote previews.

Clicking a `localhost` or `127.0.0.1` link in a conversation opens it in that session's web preview, on every client where previews are available. Through Remote Control when the host keeps web previews off, or on a client where previews are otherwise unavailable, such links keep their normal browser behavior. Ctrl+click (⌘-click on macOS) or middle-click opens the link in your browser instead.

The native preview keeps its live page when you return to chat or move it to another tab in the same window.

On desktop, choose **Floating window** in the preview toolbar to detach the session's preview into a floating window while keeping the conversation visible in the main window. Choose **Floating window** again or the conversation header's preview toggle to dock it back; closing the floating window closes the preview. Agents can use the preview even when its floating window is minimized. **Comment mode** and the **Viewport size** picker remain available when the preview is docked.

Each tab saves its chat/preview choice; the session saves its shared URL, viewport template and history. Saved pages load only when you explicitly reopen the session browser. Persistence keeps URLs and a cursor; live forms, DOM, POST bodies and JavaScript memory end with the document. History is bounded to 32 URLs per session and a shared window budget; older entries may be trimmed. Restoring a URL may load a fresh page.

Remote project previews use the project’s server and show the application URL. Closing the preview or its tab, disconnecting the server, or quitting ends the live page. Reopening loads the saved address and history, not unsaved page work. Keep internal loading addresses private.

Preview controls appear once the host and the remote project server confirm that previews are available.

On desktop, remote previews behave like local ones: context menus, the clipboard, link dragging and downloads work, as do printing and page dialogs on Windows and Linux. An internal loading address copied from a link or printed with a page only opens on this computer while the preview is open. Camera, microphone, location and notifications stay denied. Save page work before closing.

For Remote Control, **Web previews** is on by default under **Settings → Remote Access → Remote Control** on the host. Turning it off ends previews and their WebSockets; reloading hides **Open web preview**. Signing out or revoking a paired device ends that client's previews and their WebSockets.

## Shared sign-ins and automation boundaries {#signins-automation}

The desktop automation restart (`codenomad.act`, `restart`) relaunches the inspected profile, configuration and build. It inspects the original window again if restored; otherwise it reports the missing window and leaves other windows uninspected. A successful inspection during reconnection takes precedence.

If the restart is cancelled, use `codenomad.inspect` with `targets: true` to list the open windows, then inspect the window you want by its `target`.

Native previews share cookies, sign-ins and site storage across projects/sessions within the same desktop engine and profile/configuration scope, separately from the trusted CodeNomad renderer. Logging out of a site in one preview affects other previews using that store. Documents, forms, session storage, navigation histories and automation attachments belong to each session.

Each desktop window can have at most one native preview per session. If a duplicate tab shows **Preview open in another tab**, choose **Go to tab** to find it, or **Open here** to move it within the same window. The previous tab then shows the same message. Closing the owning tab frees the preview for another tab.

When several windows have a preview for the same session, automation prefers an available page, then an active preview, then the window it used most recently.

Agents can open, navigate and snapshot their session's preview with OpenCode's browser tools (OpenCode 2.4 or later) while its project is connected in the desktop app. The preview keeps the same page when you switch projects or conversations. Windows input and PNG capture also target the background preview; if WebView2 refuses an operation while hidden, show the preview and inspect the page before retrying. In a local preview, `localhost` is this computer, even when OpenCode runs in WSL.

The agent takes a snapshot before acting on or capturing the preview. If the preview changes, the command stops instead of using a different preview.

On Windows, an agent can attach files to a form in the Rune preview with `browser.files.upload` without opening a file picker. It takes up to eight files from the machine running OpenCode (5 MiB total) and requires permission to read them.

| Client | Preview implementation | Agent browser automation | Mobile presets |
| --- | --- | --- | --- |
| Windows desktop | Embedded WebView2 preview; downloads, dialogs and printing | Open, navigate, snapshot, native input, PNG capture and file input upload. JavaScript (`browser.evaluate`) is available in direct previews. | Android/Chromium identity, touch and pixel-density emulation |
| macOS and Linux desktop | Embedded WKWebView (macOS) or WebKitGTK (Linux) preview; downloads; dialogs and printing on Linux | Open, navigate, snapshot and scripted selection. Native pointer and keyboard input, PNG capture, file upload and JavaScript evaluation are unavailable. | WebKit mobile identity and CSS viewport; native density/input limits |
| Android app | Embedded Android WebView preview | No local desktop preview target | Fits available preview area |
| Web browser / remote view | Iframe fallback | No local desktop preview target | Dimensions only |

Turn on **Comment mode** in the preview toolbar (available on desktop and web previews), select an element on the page, enter your note, and choose **Add comment** to append it to the conversation draft. For sites blocking iframe embedding in a browser view, open them in an external browser.

Links and scripts that open a new window open it in your system browser. Typed/restored addresses accept credential-free HTTP(S); sites can also open blank and same-origin blob documents. File and app schemes are blocked. Downloads save to your downloads folder, never overwrite a file and never open automatically. Camera, microphone, location and notifications are denied; classified permissions use consent, unknown requests show an error. Windows and Linux previews handle page `alert`, `confirm` and `prompt` dialogs and printing.

Save page work before closing or reloading the owning CodeNomad window.

## Choose one of six viewport templates {#templates}

1. Open the compact **Viewport size** trigger in the preview toolbar (shown as the current device icon and a chevron).
2. Select a preset from the listbox using the pointer or arrow keys and Enter (`Escape` closes the list and returns focus to the trigger). Use the portrait and landscape presets directly; there is no separate rotate control.
3. On desktop previews, expect a reload when entering, changing or leaving mobile emulation.

| Template | CSS viewport |
| --- | --- |
| Responsive viewport | Available preview space |
| Desktop viewport | 1440 × 900 |
| Tablet viewport | 768 × 1024 |
| Tablet landscape | 1024 × 768 |
| Mobile viewport | 390 × 844 |
| Mobile landscape | 844 × 390 |

On Windows desktop, mobile presets set Android/Chromium identity, orientation, touch and pixel density (DPR 2.75) on the owned preview only, reloading when entering, changing or leaving mobile emulation. On macOS and Linux desktop, mobile presets apply a WebKit mobile identity and fit CSS viewports independently of app zoom, reloading when entering or leaving mobile emulation; native density and input limits apply. In a web browser's iframe fallback, presets resize dimensions only. These profiles provide layout references; phone keyboards, system bars and mobile OS text settings stay outside their scope. Save page work before changing presets because a reload can discard unsent page state.

## Register a SideCar {#register-sidecar}

1. Start the web tool separately on the CodeNomad backend host, listening on `127.0.0.1:<port>`.
2. Open **Settings → SideCars**. Enter **Name** and **Port**; check the derived **Base path** (`/sidecars/<id>`).
3. Set **Protocol** to match the upstream service, and choose **Prefix mode**.
4. Choose **Add SideCar**, then open it from **Browse**. [project tabs](projects.md#open-project).

A running SideCar stays in Recent tabs after its tab closes.

| Choice | Exact effect |
| --- | --- |
| HTTPS (form default) | CodeNomad connects to the upstream as `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad connects to the upstream as `http://127.0.0.1:<port>`. This does not change the public CodeNomad connection's TLS setting. |
| Strip prefix (default) | `/sidecars/<id>/path` is forwarded upstream as `/path`. |
| Preserve prefix | `/sidecars/<id>/path` is forwarded upstream unchanged. Configure the service's own base path to match. |

Registration is server configuration, shared by its clients; it neither installs nor starts the service. The port is on the backend host, not your viewing laptop or phone. Removing registration does not stop the separately launched process. Closing its tab does not stop it either.

If unreachable, check the process and port on the backend. If HTML loads but assets/WebSockets fail, check the tool's base path and prefix mode. Recreate a wrong registration with the intended settings; do not expose the upstream publicly just to work around a proxy error. SideCar applications can expose a terminal or files with the server account's authority; trust their users and configuration.

A SideCar is a trusted extension of CodeNomad, not a sandboxed preview: its page runs with CodeNomad's own origin, so its scripts can use CodeNomad with your signed-in access. Register only services whose code you trust. CodeNomad does not forward its own sign-in cookies to the service, while the service's own cookies are kept.

SideCar content (`/sidecars/`) and SideCar WebSockets require a loopback connection on the host. To open them from other devices too, turn on **Open SideCars over HTTPS** in **Settings → SideCars** on the host: browsers signed in through this server's HTTPS addresses or an HTTPS origin in `CODENOMAD_ALLOWED_ORIGINS`, such as a TLS reverse proxy, can then open SideCars. Plain HTTP, `localhost` addresses and Remote Control stay host-only. Registration through `/api/sidecars` is available to paired devices and authenticated direct LAN clients. Live preview content (`/previews/`) is available over direct LAN access with a valid capability token; [Remote Control](remote-control.md#remote-surface) web previews remain available with their capability token while enabled. See [Allowed origins](remote-access.md#upgrading) for direct-access requirements.

While you browse a saved server in an empty tab, **Browse** lists that server's SideCars and refreshes their status automatically. You can open a SideCar once it is running. It opens in a tab as that server's web preview: sandboxed on its own origin, without CodeNomad's access or cookies, and never in your system browser. Its tab is not restored after a restart.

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
