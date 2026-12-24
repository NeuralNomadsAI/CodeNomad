# Authentication and security

Access to CodeNomad can execute work on the backend host through OpenCode. Treat server passwords, browser sessions and paired devices as powerful credentials. CodeNomad is not a multi-tenant execution sandbox.

## Choose how the server authenticates {#authentication}

| Method | Lifetime and scope |
| --- | --- |
| `--password` or `CODENOMAD_SERVER_PASSWORD` | Local sign-in override for that backend process. Required again on each start; not persisted. Overrides the managed password file. |
| Password set in Settings | Local sign-in. Persists a salted scrypt hash in `auth.json` beside the active configuration YAML. Used on subsequent starts without a runtime override. |
| `--generate-token` | Enables local, one-time bootstrap; the printed token lasts 60 seconds. It is not a reusable API token or a Remote Control link. |
| Device pairing | Required from other devices, via direct HTTPS or [Remote Control](remote-control.md). |

The default username is `codenomad`. A stored auth file retains its username. Standalone startup requires a password, bootstrap mode, `--remote-control`, or explicitly skipped local authentication. With passwordless `serve --remote-control`, pair a device to use the tunnel. To administer the host through the loopback UI, also request `--generate-token` and use the token there.

Prefer a protected environment/service secret over embedding a password in command arguments or shell history. Anyone who can inspect your process environment or configuration directory may still be able to compromise the deployment.

## Bootstrap a persistent password {#bootstrap}

1. Start locally without a runtime password override. To bootstrap on loopback without a certificate setup first, use `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token`.
2. On the backend machine, open `<Local Connection URL>/auth/token#<token>` in a browser. Use the printed **Local Connection URL** and replace `<token>` with the value printed after `CODENOMAD_BOOTSTRAP_TOKEN:`. The token is valid for 60 seconds. Do not share that output.
3. Open **Settings → Remote Access → Direct access (local network, advanced) → Server password (this machine only)**.
4. Choose **Set password**, fill **New password** and **Confirm password** with at least eight characters, then choose **Save password**.
5. On the next launch, omit `--generate-token` and use the saved password on the loopback HTTP listener. For remote HTTPS, configure [trusted TLS and device pairing](remote-access.md).

Bootstrap is accepted only from the host's own loopback listener, not from a LAN client or Remote Control ingress. Keep the default loopback binding for setup. An expired or consumed token requires a fresh bootstrap start. If a persistent password already exists, the bootstrap session lets you choose **Change password** instead.

`auth.json` is app-managed; do not hand-edit a hash or publish the file. If the password came from CLI/environment, Settings refuses to replace it: restart without that override to use an existing managed password, or use local bootstrap to set one. An unreadable or unwritable auth file needs an OS permission/path repair, not disabled authentication.

## Browser sessions and revocation {#sessions}

The desktop app opens and renews its session on its own local server without asking, even when a server password is set. Drafts stay open. Check the outcome of an action before retrying it. If that server stops unexpectedly, the window starts it again and takes the conversation back up.

Local sign-in creates an opaque in-memory backend session and a `codenomad_session` cookie (or the configured cookie name) with `HttpOnly`, `SameSite=Lax` and `Path=/`. The separate paired-device cookie also has `Secure`. The local cookie lasts seven days across browser restarts; restarting the backend invalidates the in-memory sessions. Reauthenticate in place when asked rather than resending failed mutations.

Deliberately signing out revokes the current local session. A successful password change on the host revokes all that user's local sessions, including the caller: browsers must sign in again, and the desktop window reopens its session by itself. Sessions expire after 24 hours without authenticated requests or seven days from creation. Set `CODENOMAD_SESSION_IDLE_SECONDS` and `CODENOMAD_SESSION_ABSOLUTE_SECONDS` to positive integer seconds before starting the backend to adjust these limits. Paired devices are revoked separately.

Direct HTTPS requires a [paired browser](remote-control.md#direct-https), and browser writes require the matching HTTPS `Origin`. Use host loopback for password changes, Remote Control management and desktop-window proxy tools. SideCar pages and WebSockets also use loopback by default. **Open SideCars over HTTPS** in **Settings → SideCars** on the host grants paired direct HTTPS browsers access to both; enable it only if those users may use your SideCar services. The tunnel blocks SideCar pages and WebSockets. [Connect reverse proxies to the HTTPS listener](remote-access.md#upgrading) to keep the pairing and origin checks. A proxy that reaches the loopback HTTP listener has host privileges and needs its own access controls. For server management and secure credential entry, see [Save a remote server](remote-access.md#saved-servers).

For suspected compromise:

1. Restrict network exposure and set a new password on the host, or change your runtime secret and restart.
2. Restart the backend to invalidate its existing local sessions. On desktop, restart with **File → Quit Completely**: closing the windows leaves the server running.
3. Under **Remote Control → Paired devices**, **Revoke** unknown devices separately. Stop Remote Control if you need to cut off its entire access path immediately.
4. Review affected files, provider accounts and native OpenCode activity. Check for changes from work admitted before access was cut off.

See [Remote Control](remote-control.md) for its distinct 30-day inactivity expiry and five-minute pairing links. The paired-device list remains after a password change or tunnel stop.

## Protect transport and listener exposure {#transport}

Use trusted HTTPS for direct remote access. Plain HTTP is limited to loopback; clients on a LAN or VPN pair over HTTPS.

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` bypasses password authentication on loopback HTTP only. Anyone who can reach that listener, including through a reverse proxy, can use it without a password. Keep password authentication enabled unless every access path is protected. Direct HTTPS and OpenTunnel still require a paired device.

See [Configure trusted TLS](remote-access.md#tls). Never solve certificate errors by disabling verification.

**`CODENOMAD_SKIP_AUTH=false` keeps authentication enabled unless `--dangerously-skip-auth` is passed.** `1`, `true`, `yes` or `on` enable the auth bypass, ignoring case and surrounding whitespace; `0`, `false`, `no`, `off`, empty/whitespace-only values or an unset variable leave it off. Any other value prevents server startup, even with the CLI flag. The flag overrides a valid off value; see the [CLI reference](server.md#cli-reference).

## Understand the host boundary {#host-boundary}

`--workspace-root` restricts which workspaces can be opened, and `--unrestricted-root` relaxes browsing. Neither is an OS jail, container, filesystem sandbox or restriction on what an authorized native tool can do. Agents, shell commands, plugins and MCP tools act with the execution host's permissions and their own configured credentials.

[SideCars](browser-sidecars.md) are trusted additions. CodeNomad withholds its sign-in and paired-device cookies from the SideCar service, but the SideCar page loads in the same origin as CodeNomad and its scripts can act with your signed-in session. Register only services you trust as much as CodeNomad itself.

Use OS accounts, containers/VMs and upstream permission configuration where actual isolation is required. Do not grant a device access merely because you expect it to see only one tab. Server configuration and the shared OpenCode service can affect other conversations/projects; see [OpenCode setup](opencode.md), [Permissions](permissions.md) and [Extensions](extensions.md) for their separate boundaries.

## Keep credentials and diagnostics private {#privacy}

OpenCode owns provider connections and its global conversation storage. CodeNomad reads connection metadata and selected credentials server-side for supported usage integrations; browser APIs do not return provider secret values. See [Providers](providers.md).

| Material | Handling |
| --- | --- |
| Passwords, bootstrap tokens, pairing links, cookies | Never paste into issues, screenshots, shell transcripts or shared logs. |
| `auth.json`, `runtime.json`, TLS private keys, tunnel identity, configuration secrets | Protect with OS permissions and encrypted backups; do not upload complete directories for support. |
| Conversation text, attachments, workspace paths and remote addresses | Review/redact before sharing; they can identify people, projects or infrastructure. |
| Provider keys and speech credentials | Enter only in the intended settings/credential owner; check which provider receives data. See [Voice](voice.md). |
| Debug/trace logs and network captures | Collect only what is needed, inspect locally and redact before reporting. Do not assume every downstream tool's output is secret-free. |

**Settings → Info → Report a bug** prepares bounded diagnostics without prefilling listeners, addresses, paths, credentials or conversation content. Review anything you add yourself before submitting. See [Bug reports and source builds](support.md#report-a-bug).
