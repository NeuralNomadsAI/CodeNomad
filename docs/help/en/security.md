# Authentication and security

Access to CodeNomad can execute work on the backend host through OpenCode. Treat server passwords, browser sessions and paired devices as powerful credentials. CodeNomad is not a multi-tenant execution sandbox.

## Choose how the server authenticates {#authentication}

| Method | Lifetime and scope |
| --- | --- |
| `--password` or `CODENOMAD_SERVER_PASSWORD` | Runtime override for that backend process. Required again on each start; not persisted. Overrides the managed password file. |
| Password set in Settings | Persists a salted scrypt hash in `auth.json` beside the active configuration YAML. Used on subsequent starts without a runtime override. |
| `--generate-token` | Enables local, one-time bootstrap; the printed token lasts 60 seconds. It is not a reusable API token or a Remote Control link. |
| Remote Control pairing | Separate device-cookie authentication, managed from the host; see [Remote Control](remote-control.md). |

The default username is `codenomad`. A stored auth file retains its username; changing only `--username` does not rename that stored identity. Without a configured password, bootstrap mode or explicitly skipped authentication, the server refuses startup.

Prefer a protected environment/service secret over embedding a password in command arguments or shell history. Anyone who can inspect your process environment or configuration directory may still be able to compromise the deployment.

## Bootstrap a persistent password {#bootstrap}

1. Start locally without a runtime password override. To bootstrap on loopback without a certificate setup first, use `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token`.
2. On the backend machine, open `/auth/token` at the printed **Local Connection URL**, and submit the value printed after `CODENOMAD_BOOTSTRAP_TOKEN:`. Do not share that output.
3. Open **Settings → Remote Access → Direct access (local network, advanced) → Server password**.
4. Choose **Set password**, fill **New password** and **Confirm password** with at least eight characters, then choose **Save password**.
5. On the next launch, omit `--generate-token` and use the saved password on loopback. For remote access, configure [trusted HTTPS](remote-access.md) and pair the device.

Bootstrap is accepted only from the host's own loopback listener, not from a LAN client or Remote Control ingress. Keep the default loopback binding for setup. An expired or consumed token requires a fresh bootstrap start. If a persistent password already exists, the bootstrap session lets you choose **Change password** instead.

`auth.json` is app-managed; do not hand-edit a hash or publish the file. If the password came from CLI/environment, Settings refuses to replace it: restart without that override to use an existing managed password, or use local bootstrap to set one. An unreadable or unwritable auth file needs an OS permission/path repair, not disabled authentication.

## Browser sessions and revocation {#sessions}

When the desktop app launched the local server without a password, the app renews an expired session in place. Drafts stay open and failed actions are not replayed. Signing out or revoking the session prevents renewal.

Password sign-in creates an opaque in-memory backend session and a `codenomad_session` cookie (or the configured cookie name). Cookies are `HttpOnly`, `SameSite=Lax` and scoped to `/`. The cookie lasts seven days across browser restarts; backend restart invalidates the in-memory sessions. Reauthenticate in place when asked rather than resending failed mutations.

Logout revokes the current direct session. A successful password change on the host revokes all that user's direct sessions, including the caller; sign in again. Sessions expire after 24 hours without authenticated requests or seven days from creation. Set `CODENOMAD_SESSION_IDLE_SECONDS` and `CODENOMAD_SESSION_ABSOLUTE_SECONDS` to positive integer seconds before starting the backend to adjust these limits. Remote Control devices are revoked separately.

The HTTPS listener requires a paired device. Browser mutations require an `Origin` matching the requested HTTPS host and port; any supplied `Referer` on a mutation must also match. [Allowed origins](remote-access.md#upgrading) adds HTTPS hostnames for reverse proxies and DNS aliases. The same device authentication and host-only restrictions apply on each of them. Forwarding headers confer no authority.

For suspected compromise:

1. Restrict network exposure and set a new password on the host, or change your runtime secret and restart.
2. Restart the backend to invalidate its existing direct sessions.
3. Under **Remote Control → Paired devices**, **Revoke** unknown devices separately. Stop Remote Control if you need to cut off its entire access path immediately.
4. Review affected files, provider accounts and native OpenCode activity. Stopping access is not a rollback of work already admitted.

See [Remote Control](remote-control.md) for its distinct 30-day inactivity expiry and five-minute pairing links. A password change is not device revocation, and stopping a tunnel is not device deletion.

## Protect transport and listener exposure {#transport}

Use trusted HTTPS for direct remote access. The Rust server binds HTTP to `127.0.0.1`. If TLS terminates at a reverse proxy, [use HTTPS for the upstream hop too](remote-access.md#upgrading).

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` disables password authentication on the local listener. The HTTPS listener and Remote Control still require a paired device. Any proxy to the local listener also exposes that access to its clients.

See the [TLS procedures](remote-access.md#tls). If verification fails, check the certificate name, expiry and CA trust.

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
| `auth.json`, TLS private keys, tunnel identity, configuration secrets | Protect with OS permissions and encrypted backups; do not upload complete directories for support. |
| Conversation text, attachments, workspace paths and remote addresses | Review/redact before sharing; they can identify people, projects or infrastructure. |
| Provider keys and speech credentials | Enter only in the intended settings/credential owner; check which provider receives data. See [Voice](voice.md). |
| Debug/trace logs and network captures | Collect only what is needed, inspect locally and redact before reporting. Do not assume every downstream tool's output is secret-free. |

**Settings → Info → Report a bug** prepares bounded diagnostics without prefilling listeners, addresses, paths, credentials or conversation content. Review anything you add yourself before submitting. See [Bug reports and source builds](support.md#report-a-bug).
