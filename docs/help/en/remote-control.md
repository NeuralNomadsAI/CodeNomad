# Remote Control

Remote Control lets a paired browser or desktop client use your running CodeNomad backend without opening an inbound network port. It does not require a server password, a non-loopback `--host`, or a VPN. It is a separate access path from [direct connections](remote-access.md).

## Headless server {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Use `codenomad-rs` as shown if it is on your `PATH`. If you extracted the server archive yourself, run from its directory with `./codenomad-rs` on macOS and Linux or `.\codenomad-rs.exe` in PowerShell instead.

When stdout is a terminal, startup prints a one-use pairing link and QR code. Otherwise it prints the command to run in a terminal. To issue a fresh link for each device, run `codenomad-rs pair` in a terminal on the server host as the server user, using the same executable and configuration as `serve`, including `--config <path>` or `CLI_CONFIG` if set.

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

## Pair over direct HTTPS {#direct-https}

Pair a browser directly using one of the server's advertised non-loopback HTTPS IP addresses. Establish [certificate trust](remote-access.md#tls) in that browser first. You can create this link with the tunnel stopped.

1. On the host, open **Settings → Remote Access → Remote Control**.
2. Under **Direct HTTPS pairing**, choose **Create HTTPS pairing link** on the row for the address you want to use.
3. Open the link on the device, as for a tunnel link. You can click it from another page.

The link follows the same five-minute, one-use rules and replaces any unused link; repeated wrong codes are rate-limited.

The device connects through the HTTPS address shown under its name in **Paired devices**, independently of the tunnel. If its credential expires, you revoke it or the pairing address changes, pair again. See [available surfaces](#remote-surface).

## Manage paired devices {#paired-devices}

1. On the host, return to **Settings → Remote Access → Remote Control**.
2. Review **Paired devices** and their **Last seen** time. Each device is named after the platform and browser that paired it, such as `iPhone · Safari`.
3. Choose **Revoke** for a device that should no longer connect. If it shows **Revocation pending**, retry **Revoke** before restarting the host.

Revocation ends that device's current HTTP/SSE connections as well as future access. Pair again with a new link to restore access. A device expires after **30 days without use**. At the **32-device limit**, a standard pairing link replaces the least recently seen device and closes its connections. Invitation redemption is refused until you revoke a device.

Clearing site data, switching browser profiles or using private browsing can require pairing again.

Changing the direct-access password does **not** revoke devices. **Stop Remote Control** disconnects the tunnel but retains the paired-device list; use **Revoke** when you want to remove authorization.

### Re-pair without losing your place {#re-pair}

1. In a browser that shows **Pair this device again**, leave that page open. In a CodeNomad app, open the saved server's connection form from its server or project row.
2. On the host, choose **Create new pairing link** for the tunnel. For direct HTTPS, go to **Direct HTTPS pairing** and choose **Create HTTPS pairing link** on the original address's row.
3. In the same browser profile, open the link, then return to the waiting page and choose **Check connection**. In the saved server’s connection form, paste the link in **New pairing link** and choose **Connect**. If the Android app shows **Server address or link**, you can instead scan the new QR code with the button beside that field.

Recovery preserves the open page and drafts; it does not replay a failed action. Check whether a send, answer or delete took effect before retrying it. A direct-access password cannot recover Remote Control pairing.

## Availability and lifetime {#lifetime}

| Action/state | Effect |
| --- | --- |
| Start Remote Control | Connects this backend and remembers the choice for future launches. |
| Close the remote browser | Does not stop the host backend or revoke the device. |
| Stop Remote Control | Disconnects tunnel access and clears automatic launch-resume; keeps device records. |
| Backend shutdown / last desktop window closes and the app quits | Remote Control goes offline. OpenCode's shared service can remain running, but cannot serve this UI through a stopped backend. |
| Launch after leaving Remote Control started | Reconnects in the background. For a headless server, use the [terminal pairing commands](#headless-server). |

Use one backend per configuration directory for automatic launch-resume. To keep Remote Control available after the desktop app exits, run a separately managed [standalone server](server.md) and keep it running.

## Available and unavailable surfaces {#remote-surface}

Paired devices can use ordinary project/conversation APIs, send prompts, inspect files, and answer permissions/Forms subject to the same ownership checks. Pairing is powerful access, not a read-only sharing link. It never grants loopback privileges, even though the tunnel forwards traffic internally on the host.

| Surface | Through Remote Control |
| --- | --- |
| Normal authenticated UI, workspaces, conversations and SSE | Available to a paired device. |
| Device access | Pair to connect. Use **Revoke** on the host to remove the device's access. Clear this browser's site data to remove its local pairing credential. Password administration and token bootstrap use the loopback HTTP listener. |
| Remote Control status | Readable by a paired device; management is unavailable. Start/Stop, pairing creation, device list and revocation stay on the host access path. |
| Saved servers and backend relay | Paired browsers can use or manage host-saved servers when enabled. See [saved servers](remote-access.md#saved-servers). |
| SideCar content and WebSockets (`/sidecars/`) | Require the host's loopback HTTP listener. A saved server's SideCar can open as a [web preview](browser-sidecars.md#register-sidecar) when supported. |
| SideCar registration (`/api/sidecars`) | Available to paired devices. |
| Web preview content | [Open a session browser](browser-sidecars.md#session-browser) |
| Automation bridge | Use the host's loopback listener for `/api/opencode-plugin/`. |
| WebSocket upgrades | Available for web previews and, on paired devices, [live voice conversations](voice.md#conversation). |

The direct HTTPS listener enforces the same host-only boundaries for passwords, SideCar content and Remote Control management.

## Relay and privacy {#relay-privacy}

CodeNomad uses [OpenTunnel](https://github.com/anomalyco/opentunnel) and claims one random route on the machine's shared default tunnel identity.

TLS terminates in the CodeNomad backend. The relay forwards ciphertext and cannot read application contents, but can observe hostnames, connection timing and traffic sizes. The tunnel certificate/private key remain on the host. Protect the host's tunnel storage and CodeNomad configuration as credentials; an unguessable address is not authorization.

`CODENOMAD_REMOTE_CONTROL_API` selects a self-hosted OpenTunnel API; unset uses the hosted service. This changes the tunnel deployment, not pairing requirements or the blocked surfaces. See [Security](security.md) for credential and diagnostic handling.

## Administrator policy {#administrator-policy}

Set `CODENOMAD_REMOTE_CONTROL=disabled` machine-wide and restart CodeNomad to turn off the tunnel and disable pairing and paired-device access on both the tunnel and direct HTTPS. Settings shows **Disabled by administrator**. Previously paired devices remain listed for revocation. An unset or empty value applies no policy. For a nonempty value, the backend trims surrounding whitespace and compares with `disabled` case-insensitively. Any value that fails that comparison, including whitespace alone, prevents the backend from starting.
