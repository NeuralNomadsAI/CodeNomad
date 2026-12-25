# Remote Control

Use CodeNomad from your phone or another computer, from anywhere. No open port, password or VPN is needed: you pair each device with a link. Your computer must stay on with CodeNomad running; its window can be closed.

To connect over your own network without the relay, use [direct HTTPS](#direct-https).

## Start and pair {#start-and-pair}

1. On your computer, open **Settings → Remote Access** and choose **Start Remote Control**. Wait for **Ready for remote connections**. The first time may take a while.
2. Under **Connect another device**, scan the QR code, or choose **Copy link** and open it on the other device.

The link works once, for five minutes. Treat it like a password: whoever uses it gets access. **Create new pairing link** cancels the previous one.

On another computer running CodeNomad, paste the link into **Settings → Servers → Server address or link**. Keep the browser's site data to stay paired.

## Add a device from a paired one {#add-device-from-paired-one}

Approve a new device without copying a link to it. At least one device must already be paired the same way (tunnel or direct address).

1. On the new device, open the CodeNomad address in a browser, or enter it under **Browse → Server address or link**, then choose **Request access**.
2. On your computer or a paired device using that same address, open **Settings → Remote Access → Paired devices**. Under **Device access request**, type the **Approval code** shown on the new device and choose **Approve**, or choose **Refuse**.

A request expires after three minutes. Only one can wait at a time.

## Pair over direct HTTPS {#direct-https}

Use this on your own network or VPN, such as Tailscale, with no relay. First [enable direct access](remote-access.md#enable-direct-access). Then:

1. Open **Settings → Remote Access → Remote Control**.
2. Under **Direct HTTPS pairing**, pick an **HTTPS address** and choose **Create HTTPS pairing link**.
3. Scan the QR code or open the link on the other device.

On a server without a screen, run `codenomad-rs pair` instead: see [Headless server on a local network](remote-access.md#headless-local-network).

### Details and limits {#direct-https-details}

- The link follows the same one-use, five-minute rule and replaces any unused link.
- The CodeNomad apps check a generated certificate using the link. If the certificate changes, pair again. Browsers need a [trusted certificate](remote-access.md#tls) or show a warning.
- These devices use only their HTTPS address. **Stop Remote Control** does not disconnect them.
- One browser keeps one pairing per host name: pairing another port on the same name replaces it.

## Manage paired devices {#paired-devices}

**Settings → Remote Access → Remote Control** lists **Paired devices** with their **Last seen** time. Choose **Rename**, or **Revoke** to cut off a lost phone or any other device at once.

- A device expires after 30 days without use.
- At most 32 devices can be paired. A new pairing link then replaces the device unused for the longest time. Invitations and access requests need you to revoke one first.
- If a device shows **Revocation pending**, choose **Revoke** again before restarting.
- Changing the server password or stopping Remote Control does not remove a device: choose **Revoke**.

### Re-pair without losing your place {#re-pair}

1. If a browser shows **Pair this device again**, leave the page open: it keeps your drafts.
2. On your computer, create a new link (for direct HTTPS, on the same address).
3. Open the link in the same browser, then return to the page. **Check connection** checks at once.

In a CodeNomad app, open the server's connection form and paste the link in **New pairing link**, or scan it. A failed action is not replayed: check whether it happened before you repeat it.

## Availability and lifetime {#lifetime}

- Remote Control stays on, and starts again with CodeNomad, until you choose **Stop Remote Control**.
- Closing a remote browser changes nothing. Closing the desktop window keeps access.
- [Quitting completely](desktop.md#windows-tabs) or stopping the server takes it offline until the next launch.
- To run it without the desktop app, use a [standalone server](server.md).

## Available and unavailable surfaces {#remote-surface}

A paired device has wide access, not read-only access: it can send prompts, read files and approve permissions.

| From a paired device | |
| --- | --- |
| Projects, conversations, files, permissions, questions | Yes |
| [Web previews](browser-sidecars.md#session-browser) | While **Web previews** is on |
| [Live voice](voice.md#conversation) | Yes |
| [Saved servers](remote-access.md#saved-servers) | Yes, when the host allows it |
| **Restart server** and **Stop server** in **Settings → Info** | Yes. They disconnect every device. After a stop, start CodeNomad again on its computer. |
| [SideCar](browser-sidecars.md#register-sidecar) pages | Not through Remote Control. A browser paired over direct HTTPS can, with **Open SideCars over HTTPS**. |
| Password sign-in, starting or stopping Remote Control, pairing links, revoking | Only on the computer, except as below |

From the desktop app, you can also manage a server it is paired with: OpenCode logs, paired devices and their links, config files and, for a standalone server, updates.

## Headless server {#headless-server}

```sh
codenomad-rs serve --remote-control
```

In a terminal, this prints a pairing link and QR code. For a new link, run `codenomad-rs pair` on the server, as the same user and with the same `--config` or `CLI_CONFIG` as `serve`. If `codenomad-rs` is not on your `PATH`, run it from its folder as `./codenomad-rs` (`.\codenomad-rs.exe` in PowerShell).

While the tunnel runs, `pair` gives a tunnel link; `pair --address <address>` gives a direct HTTPS link.

### Invite someone {#invite-someone}

An invitation is a link for one device that stays valid for days: `codenomad-rs pair --invite --name Ada`. It lasts seven days, or 1 to 30 with `--days`. Share it privately.

- `pair --invites` lists invitations and their use.
- `pair --revoke-invite Ada` revokes one; add `--with-devices` to also revoke the paired device.

These commands need a running tunnel.

## Relay and privacy {#relay-privacy}

Remote Control uses [OpenTunnel](https://github.com/anomalyco/opentunnel) with a random address. Traffic is encrypted up to your computer, so the relay cannot read it. It can see host names, timing and sizes. An unguessable address does not replace pairing.

`CODENOMAD_REMOTE_CONTROL_API` selects a self-hosted OpenTunnel. Protect CodeNomad's configuration like a password: see [Security](security.md).

## Administrator policy {#administrator-policy}

To forbid Remote Control on a computer, set `CODENOMAD_REMOTE_CONTROL=disabled` for the whole machine, then [quit completely](desktop.md#windows-tabs) and restart. This also blocks pairing and paired devices over direct HTTPS. Settings shows **Disabled by administrator**, and you can still revoke devices.

An unset or empty value does nothing. Any other value than `disabled` (case and surrounding spaces are ignored) stops the server from starting.

## Telegram bridge {#telegram-bridge}

See [Answer from Telegram](direct.md#telegram).

## Discord bridge {#discord-bridge}

See [Answer from Discord](direct.md#discord).

## Slack bridge {#slack-bridge}

See [Answer from Slack](direct.md#slack).
