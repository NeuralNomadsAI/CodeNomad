# Remote Control

Remote Control lets a paired browser or desktop client use your running CodeNomad backend without opening an inbound network port. It does not require a server password, a non-loopback `--host`, or a VPN. It is a separate access path from [direct connections](remote-access.md).

## Headless server {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Use `codenomad-rs` as shown if it is on your `PATH`. If you extracted the server archive yourself, run from its directory with `./codenomad-rs` on macOS and Linux or `.\codenomad-rs.exe` in PowerShell instead.

When stdout is a terminal, startup prints a one-use pairing link and QR code. Otherwise it prints the command to run in a terminal. To issue a fresh link for each device, run `codenomad-rs pair` in a terminal on the server host as the server user, using the same executable and configuration as `serve`, including `--config <path>` or `CLI_CONFIG` if set.

For a headless server on a local network without a tunnel, see [Headless server on a local network](remote-access.md#headless-local-network). While a tunnel is running, `pair` uses the tunnel by default and `pair --address <address>` issues a direct HTTPS link instead. Invitations (`--invite`, `--invites`, `--revoke-invite`) require a running tunnel.

Run `./codenomad-rs pair --invite --name Ada` in a terminal to create a named invitation.

### Invite someone {#invite-someone}

An invitation pairs one device through the tunnel and lasts seven days by default (`--days N`: 1–30). Share the link privately, like a password. They can scan the QR code or paste the link into CodeNomad. If 32 devices are already paired, revoke one before using the invitation.

Use `pair --invites` to see which invitations have been used and when. Use `pair --revoke-invite Ada` to revoke an invitation; add `--with-devices` to also revoke the device it paired.

## Start and pair {#start-and-pair}

1. On the host, open **Settings → Remote Access**.
2. Choose **Start Remote Control**. Wait for **Ready for remote connections**; first use may take time to provision the tunnel identity and certificate. Choose **Stop Remote Control** while **Connecting…** is shown to cancel startup.
3. Under **Connect another device**, scan the QR code or choose **Copy link**, then open that one-use link on the intended device.
4. Keep the paired browser's site data. Reopen the tunnel address to reconnect while the backend is running.

The link is valid for **five minutes** and succeeds **once**. Treat it as a credential: anyone who consumes it can become a paired device. The code lives in the URL fragment, not the query string. **Create new pairing link** immediately invalidates the preceding unused link. Backend shutdown cancels an outstanding pairing link; Stop and tunnel failure cancel a tunnel link.

On another desktop running CodeNomad, paste the pairing link into **Settings → Servers → Server address or link**.

To pair again, paste the new link into the connection form on the server or project row.

## Add a device from a paired one {#add-device-from-paired-one}

1. On the new device, open the Remote Control address or a [verified direct HTTPS address](#direct-https) in a browser, or enter it in CodeNomad under **Browse → Server address or link**, then choose **Request access**. If CodeNomad is at its initial connection screen, use **Server address or link**.
2. To approve or refuse a request, use CodeNomad on the host (desktop app or local loopback web UI) or a paired device connected to the same address. Open **Settings → Remote Access → Paired devices**. Under **Device access request**, type the **Approval code** shown on the new device and choose **Approve**. Choose **Refuse** to decline. For a saved server, select it in **Browse** before opening Settings.

Only the host or a device paired on the same connection can approve: remote approvers must use the same tunnel or the same direct HTTPS address as the requesting device. Requests expire after three minutes. Choose **Cancel** on the pairing page or in CodeNomad to withdraw a waiting request. Keep CodeNomad open on the host or a paired device to see the in-app notice.

## Pair over direct HTTPS {#direct-https}

Devices can pair directly over LAN or Tailscale with the tunnel stopped. Paste the link into CodeNomad or scan the pairing QR in CodeNomad on Android or iOS. CodeNomad verifies the generated certificate using the link; pair again with a fresh link if the certificate changes. For a saved server, select it in **Browse** and paste the fresh link into **New pairing link**. Browsers show a warning unless the certificate is trusted. [Configured DNS aliases and reverse proxies](remote-access.md#upgrading) use [trusted TLS](remote-access.md#tls).

To keep multiple pairings in the same browser profile, use different hostnames. Cookies are shared across ports on the same hostname, so pairing on another port replaces that browser’s previous pairing cookie.

1. On the host, open **Settings → Remote Access → Remote Control**.
2. Under **Direct HTTPS pairing**, select the address in **HTTPS address**. The recommended network address is listed first when available. Choose **Create HTTPS pairing link**.
3. Under **Connect another device**, scan the pairing QR or open the link on the intended device.

On a headless server, run `codenomad-rs pair` (or `codenomad-rs pair --address <address>`) in a terminal on the host instead; see [Headless server on a local network](remote-access.md#headless-local-network).

The link follows the same five-minute, one-use rules and replaces any unused link; repeated wrong codes are rate-limited.

Such a device connects only through its HTTPS address, never through the tunnel, and **Paired devices** shows that address under its name. Stopping Remote Control neither cancels the link nor disconnects these devices; **Revoke**, 30 days without use, the 32-device limit or removing the address from the configuration ends their access. Direct HTTPS requires a paired device. If its credential expires, is revoked, or is cleared with the site's data, pair again with a new link.

See [available surfaces](#remote-surface), including the direct HTTPS exception for SideCar content. Pairing grants no loopback privileges, even through a proxy on the host.

## Manage paired devices {#paired-devices}

1. On the host, return to **Settings → Remote Access → Remote Control**.
2. Review **Paired devices** and their **Last seen** time. Native apps report the device or computer name, browsers use the platform and browser such as `iPhone · Safari`, and **Rename** edits any paired device name.
3. Choose **Revoke** for a device that should no longer connect. If it shows **Revocation pending**, retry **Revoke** before restarting the host.

Revocation ends that device's current HTTP/SSE connections as well as future access. Pair again with a new link to restore access. A device expires after **30 days without use**. At the **32-device limit**, a standard pairing link replaces the least recently seen device and closes its connections. Revoke a device before using an invitation or approving a new device.

Clearing site data, switching browser profiles or using private browsing can require pairing again.

Changing the local server password leaves device pairings in place. **Stop Remote Control** disconnects the tunnel but retains the paired-device list; use **Revoke** when you want to remove authorization.

### Re-pair without losing your place {#re-pair}

1. In a browser that shows **Pair this device again**, leave that page open. In a CodeNomad app, open the saved server's connection form from its server or project row.
2. On the host, choose **Create new pairing link** for the tunnel. For direct HTTPS, select the original **HTTPS address** under **Direct HTTPS pairing**, then choose **Create HTTPS pairing link**.
3. In the same browser profile, open the link, then return to the waiting page. It rechecks automatically when it regains focus or becomes visible; **Check connection** also checks manually. In the saved server's connection form, paste the link in **New pairing link** and choose **Connect**. If the Android or iOS app shows **Server address or link**, you can instead scan the new QR code with the button beside that field.

Recovery preserves the open page and drafts; it does not replay a failed action. Check whether a send, answer or delete took effect before retrying it.

## Availability and lifetime {#lifetime}

| Action/state | Effect |
| --- | --- |
| Start Remote Control | Connects this backend and remembers the choice for future launches. |
| Close the remote browser | Does not stop the host backend or revoke the device. |
| Stop Remote Control | Disconnects tunnel access and clears automatic launch-resume; keeps device records. |
| Backend shutdown, or **File → Quit Completely** on desktop | Remote Control goes offline. OpenCode's shared service can remain running, but cannot serve this UI through a stopped backend. |
| Launch after leaving Remote Control started | Reconnects in the background. For a headless server, use the [terminal pairing commands](#headless-server). |

Use one backend per configuration directory for automatic launch-resume. Closing the desktop windows keeps Remote Control available. To use it without the desktop app, run a separately managed [standalone server](server.md).

## Available and unavailable surfaces {#remote-surface}

Paired devices can use ordinary project/conversation APIs, send prompts, inspect files, and answer permissions/Forms subject to the same ownership checks. Pairing is powerful access, not a read-only sharing link. It never grants loopback privileges, even though the tunnel forwards traffic internally on the host.

| Surface | Through Remote Control |
| --- | --- |
| Normal authenticated UI, workspaces, conversations and SSE | Available to a paired device. |
| Password sign-in, password changes, local token bootstrap | Host loopback only. Devices authenticate by pairing. |
| Remote Control status | Paired devices can read the status and see paired devices and pending access requests for their tunnel or direct HTTPS address. Starting or stopping Remote Control, creating pairing links, and revoking devices require host access. |
| Saved servers and backend relay | Paired clients can use and manage host-saved servers when the feature and host capabilities allow it. See [saved servers](remote-access.md#saved-servers). |
| Paired server administration | From CodeNomad Desktop, select a paired server in **Settings → Info**, **Settings → OpenCode**, **Settings → Remote Access**, or **Settings → Config Files** to inspect OpenCode logs, manage paired devices (pairing links, rename, revoke, and previews, without stopping the tunnel), edit OpenCode config files, or run **Update server** on a standalone server. A paired browser can open **Settings → OpenCode** for its own server; the other controls remain blocked. |
| Restarting the server | From a phone, a browser or another PC signed in to the server, **Settings → Info → Restart server** restarts it and briefly disconnects every device. |
| Stopping the server | From a phone, a browser or another PC signed in to the server, **Settings → Info → Stop server**, once confirmed, stops it and disconnects every device. Start CodeNomad again on the server's own computer. |
| Desktop remote windows and window proxy | Host-only (`/api/remote-proxy/`). |
| SideCar pages and WebSockets (`/sidecars/`) | The tunnel blocks both. A browser paired over direct HTTPS can use them when the host turns on [**Open SideCars over HTTPS**](browser-sidecars.md#register-sidecar) in **Settings → SideCars**. |
| SideCar registration (`/api/sidecars`) | Available to paired devices and local clients. |
| Web preview content | [Open a session browser](browser-sidecars.md#session-browser) |
| Automation bridge | Use the host's loopback listener for `/api/opencode-plugin/`. |
| WebSocket upgrades | Available for web previews and, on paired devices, [live voice conversations](voice.md#conversation). |

## Relay and privacy {#relay-privacy}

CodeNomad uses [OpenTunnel](https://github.com/anomalyco/opentunnel) and claims one random route on the machine's shared default tunnel identity.

TLS terminates in the CodeNomad backend. The relay forwards ciphertext and cannot read application contents, but can observe hostnames, connection timing and traffic sizes. The tunnel certificate/private key remain on the host. Protect the host's tunnel storage and CodeNomad configuration as credentials; an unguessable address is not authorization.

`CODENOMAD_REMOTE_CONTROL_API` selects a self-hosted OpenTunnel API; unset uses the hosted service. This changes the tunnel deployment, not pairing requirements or the blocked surfaces. See [Security](security.md) for credential and diagnostic handling.

## Administrator policy {#administrator-policy}

Set `CODENOMAD_REMOTE_CONTROL=disabled` machine-wide and restart CodeNomad to turn off the tunnel and disable pairing and paired-device access on both the tunnel and direct HTTPS. Settings shows **Disabled by administrator**. Previously paired devices remain listed for revocation. An unset or empty value applies no policy. For a nonempty value, the backend trims surrounding whitespace and compares with `disabled` case-insensitively. Any value that fails that comparison, including whitespace alone, prevents the backend from starting. On desktop, restart with **File → Quit Completely**: closing the windows leaves the server running.

## Telegram bridge {#telegram-bridge}

The native Telegram bridge mirrors Direct channel threads bidirectionally between CodeNomad and paired Telegram chats.

Use **one dedicated Telegram bot per CodeNomad host**, separate from any other Telegram bot or relay: Telegram allows only one active `getUpdates` consumer per bot token, and keeping the Direct channel bot distinct avoids routing conflicts.

1. On the host or a paired device, open **Settings → Remote Access → Telegram**.
2. Choose **Open BotFather** to create a dedicated bot with `/newbot` (or reuse an existing dedicated bot), paste the token into **Bot token**, and choose **Verify and save**. CodeNomad verifies the token with Telegram before saving it (protected by Windows DPAPI on Windows, the user login Keychain on macOS, or owner-only `0600` file permissions on Linux) and clears the input immediately.
3. Choose **Create pairing code**, then scan the QR code, choose **Open in Telegram**, or send the generated `/pair <CODE>` command to your bot from a personal Telegram account. Each code expires after **ten minutes**, allows **ten attempts**, and succeeds **once**.
4. Under **Linked Direct threads**, pick a **Direct thread**, keep **Create dedicated Telegram topic** turned on to isolate each agent in its own named private Telegram topic, and choose **Link thread**. Use **Send test** to verify delivery and **Open topic** to jump straight to that topic in Telegram; the bridge shows **Ready** once linked and running.
5. Optional: open **Advanced** to pause or enable the bridge, turn on **Auto-mirror new Direct threads**, choose a **Default chat**, manage paired chats, **Replace token**, or remove the bot.

Each paired chat accepts replies only from the Telegram user who redeemed its pairing code. Replies in a dedicated topic, swipe-replies, and inline choice buttons route back to the owning session; cross-topic replies and ambiguous plain messages fail closed until you reply to a specific message.

Answer an agent's question from Telegram with its buttons or by typing a message; a question with a link or conditional fields asks you to open CodeNomad. Permissions and Wayfinder human gates stay inside CodeNomad and cannot be approved from Telegram. Open **Advanced** and choose **Unpair** on a chat or **Remove bot** to revoke access immediately.

## Discord bridge {#discord-bridge}

The native Discord bridge mirrors Direct channel threads bidirectionally between CodeNomad and paired Discord DMs or private channels through Discord Gateway v10 without any public webhook endpoint.

1. On the host or a paired device, open **Settings → Remote Access → Discord**.
2. Choose **Open Discord Developer Portal** to create a dedicated Discord bot, paste its token into **Bot token**, and choose **Verify and save**. CodeNomad verifies the token with Discord before saving it (Windows DPAPI, macOS user login Keychain, or `0600` file permissions on Linux) and clears the input immediately.
3. Choose **Create pairing code**, copy the generated `!pair <CODE>` command with **Copy command**, and send it in a DM or private channel with the bot. Each code expires after **ten minutes**, allows **ten attempts**, and succeeds **once**.
4. Under **Linked Direct threads**, pick a **Direct thread** and choose **Link thread**. Use **Send test** to verify delivery; the bridge shows **Ready** once linked and running.
5. Optional: open **Advanced** to pause or enable the bridge, turn on **Auto-mirror new Direct threads**, choose a **Default channel**, manage paired channels, **Replace token**, or choose **Remove bot**.

Answer an agent's question from Discord with its buttons or by typing a message; a question with a link or conditional fields asks you to open CodeNomad. Permissions and Wayfinder human gates stay inside CodeNomad and cannot be approved from Discord. Open **Advanced** and choose **Unpair** or **Remove bot** to revoke access immediately.

## Slack bridge {#slack-bridge}

The native Slack bridge mirrors Direct channel threads bidirectionally between CodeNomad and paired Slack direct messages over Socket Mode without any public webhook endpoint or exposed port.

1. On the host or a paired device, open **Settings → Remote Access → Slack**.
2. Choose **Open Slack Apps** to create a Slack app with Socket Mode enabled, paste its **Bot token (xoxb-)** and **App-level token (xapp-)**, and choose **Verify and save**. CodeNomad verifies both tokens with Slack before saving them (Windows DPAPI, macOS user login Keychain, or `0600` file permissions on Linux) and clears both inputs immediately.
3. Choose **Create pairing code**, copy the generated `pair <CODE>` command with **Copy command**, and send it in a DM with the Slack app. Each code expires after **ten minutes**, allows **ten attempts**, and succeeds **once**.
4. Under **Linked Direct threads**, pick a **Direct thread**, keep **Create dedicated Slack thread** turned on to isolate each agent in its own Slack thread, and choose **Link thread**. Use **Send test** to verify delivery; the bridge shows **Ready** once linked and running.
5. Optional: open **Advanced** to pause or enable the bridge, turn on **Auto-mirror new Direct threads**, choose a **Default DM**, manage paired Slack DMs, **Replace tokens**, or choose **Remove app**.

Answer an agent's question from Slack with its buttons or by typing a message; a question with a link or conditional fields asks you to open CodeNomad. Permissions and Wayfinder human gates stay inside CodeNomad and cannot be approved from Slack. Open **Advanced** and choose **Unpair** or **Remove app** to revoke access immediately.
