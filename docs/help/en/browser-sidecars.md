# Browser previews and SideCars

See your web app beside the conversation, let agents test it, and open your own web tools as tabs.

## Open a web preview {#session-browser}

1. In a conversation's header, choose **Open web preview**.
2. Enter an `http` or `https` address in **Preview URL**, then choose **Go**.
3. If a link or button opens a page in the same preview, use **Back** to return. **Close preview** returns to the conversation. Reopening the preview reloads the same address.

On desktop, **Floating window** and **Dock in conversation** move the same page without reloading it. Closing the window closes the preview. Save unsent input before you reload the page or close the preview or its tab.

CodeNomad Web keeps the four most recent previews open in the background. Older pages may reload when you return. **Back** and **Forward** can also reload the current page.

### Choose where links open {#links}

In the installed apps, click or tap a web or file link in a conversation to open it in CodeNomad. Ctrl+click (Cmd+click on Mac) or middle-click opens it outside. To swap the two, turn on **Settings → General → Open links outside CodeNomad by default**. Right-click or long-press to choose either destination or copy the link. On iPhone and iPad, a file opens outside through the share sheet.

In CodeNomad Web, the browser handles clicks and right-clicks on web links. The setting has no effect here.

`localhost` means the project's computer in the preview and your device in the browser. To reach the project computer, paste the address into **Preview URL**.

### Point at what to change {#preview-comments}

On desktop and in a browser, turn on **Comment mode**, select an element, write your note and choose **Add comment**. It is added to your draft.

### Change the screen size {#templates}

On desktop and in a browser, **Viewport size** offers:

- **Responsive viewport**: all the available space
- **Desktop viewport (1440 x 900)**
- **Tablet viewport (768 x 1024)** and **Tablet landscape (1024 x 768)**
- **Mobile viewport (390 x 844)** and **Mobile landscape (844 x 390)**

In the desktop app, the mobile sizes also make the page see a phone, and switching to or from them reloads it. In a browser, only the size changes. Phone keyboards and system bars are not simulated.

### Details and limits {#preview-details}

- If a CodeNomad notification hides the preview, dismiss it to see the page again.
- For a project on another server, `localhost` means that server, even over a forwarded port. Service workers are off there.
- In the desktop, Android, iPhone and iPad apps, public sites load directly on your device. The address bar follows links to other sites.
- On Android, iPhone and iPad, sign-in windows open full screen, one at a time. If you switch tabs before one opens, it can reply to the page even if its animations pause. You’ll see it when you return if it’s still open. The bar shows the site’s address or your project’s own address for its pages. Close the window to return. Ordinary new-tab links stay in the preview.
- In the desktop app, previews share sign-ins and site storage across projects and conversations. Signing out of a site in one signs you out in the others.
- From another device, the preview button opens the page the CodeNomad app shows for this conversation on the server's computer, if there is one. The page loads separately: what you type on one side does not appear on the other, and sign-ins do not follow.
- Addresses with a user name or password are refused. Camera, microphone, geolocation and notifications are blocked. Desktop downloads go to your Downloads folder without overwriting files.
- In a browser, a site that refuses to be shown inside another page has to be opened in its own tab.
- On Linux, the desktop preview needs an X11 window, not a Wayland one.
- From a paired device, previews work while **Web previews** is on under **Settings → Remote Access → Remote Control** on the host. It is on by default. Keep a preview's internal address private. When it is off, the preview says so and **Remote Access** opens the setting.

## What agents can do {#signins-automation}

Ask an agent to test your app, for example: "Open http://localhost:3000 and check the sign-up form." It uses the preview of its conversation, even while you work elsewhere. This needs the desktop, Android, iPhone or iPad app with the project open, and OpenCode's browser tools (2.6.7 or later).

| Agent action | Windows | macOS and Linux | Android, iPhone and iPad |
| --- | --- | --- | --- |
| Open pages, read them, choose in drop-down lists | Yes | Yes | Yes |
| Fill or clear text fields | Yes | Yes | Yes |
| Capture the preview at its current scroll position | Yes | Yes | Yes |
| Click, hover and scroll | Yes | Yes | Yes |
| Press keys | Yes | No | No |
| Read console and network messages | Yes | No | No |
| Attach files to a form | Yes | No | No |
| Run JavaScript | Yes, except on another server's own pages | No | No |

- On Android, iPhone and iPad, clicks and scrolling are simulated by script: menus that open only with CSS `:hover` stay closed, and some pages ignore simulated clicks. Frames from another site are out of reach.
- An attachment comes from the computer running OpenCode: up to 8 files and 5 MiB in total, with permission to read them.
- Ask the agent to show the preview without giving an address to keep the current page and form.
- You can keep typing in another tab while the agent clicks, scrolls or takes a screenshot. On a Mac, you can leave a floating window over CodeNomad. If a command times out, check the page before trying again: the action may have taken effect.
- Animations in a hidden preview can pause between agent actions. Keep the preview visible to watch them continuously. On a phone or tablet, switching apps can also pause the preview.
- On desktop, site popups and extra pages opened by an agent get their own windows, up to eight per conversation. In a project on another server, this also holds for public sites. On that server's own pages, a site can open a sign-in window, but the agent stays on the main page. SideCars stay in one view.
- A popup can reply to a hidden desktop preview without taking the keyboard. Return to the preview to see any window still open.
- On Windows and Linux, if a site asks you to confirm an agent’s action, return to that tab to answer in the preview.
- An agent uses the preview of the tab your last message came from. Otherwise it prefers the one in front of you, then the one it already uses, then the one on the computer running CodeNomad.
- You can ask for a page on another computer or phone, for example your PC while you write from your phone, or the reverse. That device needs the project open in CodeNomad. The page opens in this conversation's preview there, without switching the conversation on screen.

## Register a SideCar {#register-sidecar}

A SideCar is a web tool you run yourself, such as an editor or a terminal, that CodeNomad opens in a tab.

1. Start the tool on the computer running CodeNomad, listening on `127.0.0.1` and a port.
2. Open **Settings → SideCars**, or choose **SideCars** under **Browse** in an empty tab. Enter **Name** and **Port**.
3. Set **Protocol**: **HTTPS** is selected, so choose **HTTP** for a plain tool. Set **Prefix mode**.
4. Choose **Add SideCar**, then **Open preview**. Later, open it from the [new tab launcher](projects.md#new-instance-launcher) or **Recent tabs**.

Only add tools whose code you trust. A SideCar is not sandboxed: its page can use CodeNomad with your signed-in access. In the desktop app, a tool on the same computer with **HTTP** and **Strip prefix** opens at its own address, without that access.

| Prefix mode | What the tool receives for `/sidecars/<id>/path` |
| --- | --- |
| **Strip prefix** (default) | `/path` |
| **Preserve prefix** | `/sidecars/<id>/path`. Set the tool's base path to match. |

### Details and limits {#sidecar-details}

- CodeNomad does not start or stop the tool. Removing the SideCar or closing its tab leaves it running.
- If it cannot be reached, check the process and port. If the page loads without its styles or live updates, check the base path and prefix mode, then choose **Edit**.
- To use SideCars from other devices, turn on **Open SideCars over HTTPS** and use a [browser paired over direct HTTPS](remote-control.md#direct-https). [Remote Control](remote-control.md#remote-surface) blocks them.
- Use **Server** in **Settings → SideCars** to manage those of another server. They open in isolated tabs, without access to CodeNomad.
- CodeNomad never sends its own sign-in cookies to the tool. Previews and SideCars cannot point at CodeNomad's own ports.

## OpenVSCode Server recipe {#openvscode}

1. Run the editor on the computer running CodeNomad, in a Linux or macOS shell:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Add a SideCar with **Name** `VSCode`, **Port** `8000`, **HTTP** and **Preserve prefix**.

The base path must be `/sidecars/vscode`, as in the command. This command gives the editor your whole home folder; mount a smaller one if that is enough.

## ttyd terminal recipe {#ttyd}

1. Start a terminal on the computer running CodeNomad:

```sh
ttyd --interface 127.0.0.1 --writable --check-origin zsh
```

2. Add a SideCar with **Name** `Terminal`, **Port** `7681`, **HTTP** and **Strip prefix**.

The terminal has the rights of the account that started ttyd, and any program on that computer can connect to it. Keep `--check-origin`: without it, a web page open on that computer could connect too. Use another shell if you do not have `zsh`, and protect your access to CodeNomad.
