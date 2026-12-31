# Remote access: direct HTTPS devices and local HTTP checks

Part of [REMOTE_ACCESS_ADMISSION.md](REMOTE_ACCESS_ADMISSION.md).

## Direct HTTPS devices

Direct pairing supports eligible HTTPS IP origins and configured HTTPS hostname aliases. Listener addresses come from the explicit bind or startup interface discovery for a wildcard bind. Explicit TLS binds accept loopback, private IPv4 or unique-local IPv6 addresses (`packages/server-rs/src/auth/tls.rs`, `packages/server-rs/src/host/addresses.rs`). The pairing check (`direct_origin` in `packages/server-rs/src/auth/devices/mod.rs`) excludes loopback and unspecified addresses, including their IPv4-mapped forms, `localhost` and `*.localhost` names, and hosts starting with `0.`.

`CODENOMAD_ALLOWED_ORIGINS` is parsed at startup as comma-separated canonical HTTP(S) origins, for example `https://code.example.test,https://vpn.example.test:8443`. Whitespace around entries and empty entries are ignored. Invalid entries stop startup, including paths, trailing slashes, explicit default ports, credentials and wildcards (`packages/server-rs/src/config.rs`). The direct TLS listener adds HTTPS entries to its accepted origin set and exposes eligible entries for pairing. Only entries that extend the listener's own origin set get the per-request proxy admission described above; HTTP entries grant no listener or pairing authority (`packages/server-rs/src/auth/tls.rs`).

Use HTTPS from the proxy to the backend and preserve the public `Host` and any `Origin`. The gate selects the configured origin from `Host`; a non-default port must match, while `:443` is equivalent to an omitted port. The matched origin governs device scope, source checks, credentialed CORS and the SideCar opt-in. Removing an alias and restarting ends its devices' authority unless that origin remains among the listener's own origins (`packages/server-rs/src/auth/remote.rs`, `packages/server-rs/src/auth/devices/mod.rs`).

With standard TLS trust, the backend certificate must cover the name or IP used by its TLS client, whether a device or a reverse proxy. Generated certificate names come from `localhost`, `127.0.0.1`, the explicit bind name (or `0.0.0.0` for an IPv4 wildcard and `::1` for an IPv6 wildcard), and extra names from `--tlsSANs` (`CLI_TLS_SANS`). A supplied certificate provides its own names. These inputs establish certificate identity; pairing authority comes from the listener's eligible origins and configured HTTPS aliases (`packages/server-rs/src/auth/tls.rs`).

Generate a direct pairing link from the local **Direct HTTPS pairing** control or `POST /api/remote-control/pairings` with `{ "origin": "https://…" }`. The response contains `url`, `expiresAt` and an opaque UUID `id` generated independently of the code. Browser pairing requires the channel's exact `Origin` and code; server pairing redeems the code with `Origin` absent (`packages/server-rs/src/auth/remote.rs`). Stopping the tunnel preserves an unused direct link, but issuing any new standard link, including a tunnel link, replaces it in the shared pairing slot. Already paired direct devices keep their credentials through tunnel Stop and link issuance while their origin remains advertised (`packages/server-rs/src/auth/devices/mod.rs`, `packages/server-rs/src/remote_control/mod.rs`).

Management status (`GET /api/remote-control/status` and mutation status snapshots) includes the installation's `serverId` when available, eligible `directOrigins` and `directPairingId` even with the tunnel stopped. `directPairingId` is the current direct link's `id` or `null` after consumption, expiry or replacement by a tunnel link. `tunnelPairingId` appears only for an enabled, permitted tunnel with a live standard tunnel link. Keep codes and pairing URLs out of all status responses.

For eligible listener-owned origins using the generated certificate, the link and QR carry `#<code>&tlsPin=<64 lowercase hex digits>`. Supplied certificates, proxy-only aliases and tunnel links use standard certificate trust. Browsers extract the code and use browser certificate trust. Native Rune and the host relay accept the leaf with that SHA-256, or a leaf with the same public key, and verify the TLS handshake signature; the date is not checked. They learn the key (SHA-256 of the SubjectPublicKeyInfo) from a connection that presented the pinned leaf, which also replaces a stored key that differs, and keep it as `tlsKey` beside the pin: in `paired-device.json` for native Rune, in the stored relay credential for the host. A pin mismatch requires a fresh pairing link.

The server keeps the leaf key and the authority key whenever it makes a certificate again. A client that sends no ALPN protocol (the apps) is shown `server-cert-first.pem`, the first leaf of that key, whatever its date; a client that sends one (browsers) is shown the current leaf, valid 820 days. Deleting `server-key.pem` replaces the server's identity (`packages/server-rs/src/auth/tls.rs`, `tls_material.rs`, `devices/mod.rs`, `crates/codenomad-tls-pin/src/native.rs`, `packages/rune-app/src/platform/paired_device.rs`).

**Request access** reuses the saved pairing's certificate pin when its normalized HTTPS origin matches exactly, falling back to the current connection's pin if there is no matching saved record. Native Rune keeps pinned device cookies in the pin-enforcing HTTP client and excludes them from WebView cookie seeding (`packages/rune-app/src/launcher/access_request.rs`, `packages/rune-app/src/platform/paired_device.rs`, `crates/codenomad-client/src/http/auth.rs`).

### Why did the local port change?

The server prints its loopback HTTP address (`127.0.0.1`) as **Local
Connection URL**. The desktop [Port field](../packages/rune-app/src/settings/remote/direct/port.rs)
sets the HTTPS preference for the next launch. If the browser shows
different settings on these two addresses, check
[`localRequest` and the OpenCode section](OPENCODE_SETUP_RECOVERY.md#reload-opencode-configuration-is-missing).

| Launch | How the HTTP port is chosen |
|---|---|
| Standalone `codenomad-rs serve` with defaults | The OS assigns a private port. |
| Standalone `serve --http=true` | Prefer 9899. |
| Standalone `serve --http-port=4100` | HTTP turns on and requires 4100, unless `--http=false` is set. An explicit `0` requests an OS-assigned port. |
| [Desktop launch](../packages/rune-app/src/platform/host/tests/desktop_launch.rs) | The app enables both listeners. Its [launcher](../packages/rune-app/src/platform/host/config.rs) strips inherited `CLI_HOST`, `CLI_HTTP`, `CLI_HTTPS`, `CLI_HTTP_PORT` and `CLI_HTTPS_PORT`. HTTP normally prefers 9899. |

Compare the two cases in `desktop_launch_prefers_the_saved_https_port_without_losing_fallback`
in the [server tests](../packages/server-rs/src/host/cli.rs). With
`server.httpsPort` set to 10443, HTTP still prefers 9899. With HTTPS set to 9899,
[`yield_http_port`](../packages/server-rs/src/host/listen_config.rs) changes
the preferred HTTP port to zero before binding. This happens for both
`local` (`127.0.0.1`) and `all` (`0.0.0.0`), since both include loopback.

For a different result, check the launch inputs in order:

1. The [desktop client](../crates/codenomad-client/src/settings/remote/direct_setting.rs)
   sends either `listeningMode` or `httpsPort` to
   [`PATCH /api/storage/config/server`](../packages/server-rs/src/settings/routes.rs).
   Paired devices write both fields too.
   The port field accepts 1024–65535 or a blank value to reset it (`null`).
2. The desktop starts its server with `--desktop-daemon`. Reading the saved
   choices requires that flag or `CODENOMAD_NATIVE_PARENT=1`, plus
   `--host-from-config`, HTTPS enabled
   and no host override. `CODENOMAD_LOCKED_HOST` takes precedence over
   `--host` and `CLI_HOST`. An invalid saved port leaves the default at 9898.
   The server reads them only at startup, and closing the windows leaves it
   running: **Restart server**, offered under the
   changed setting, applies it.
3. Explicit `--https-port` or `CLI_HTTPS_PORT` overrides the HTTPS preference.
   [Startup](../packages/server-rs/src/main.rs) binds a fixed nonzero HTTPS
   port first. Otherwise it binds HTTP first.
4. For a preferred port, [`Bind`](../packages/server-rs/src/host/mod.rs)
   retries with port zero on `AddrInUse` and, on Windows, `PermissionDenied`.
   A failed bind on an explicit nonzero port stops startup.

## Local HTTP source checks and password sessions

Before password-session admission, `packages/server-rs/src/auth/mod.rs` requires exactly one `Host`, `localhost:<port>` or `127.0.0.1:<port>` for the local listener. A supplied `Origin`, or the parsed `Referer` origin if Origin is absent, must equal `http://<Host>`; duplicate source headers fail. Local clients can omit both. A password cookie combined with `Sec-Fetch-Site: cross-site` or `same-site` is refused even when both source headers are absent. These source checks apply with `--dangerously-skip-auth`.

The local gate rejects the forwarding and authority headers listed under [Admission](REMOTE_ACCESS_ADMISSION.md#admission), with `X-CodeNomad-Backend-Authority` reserved for `/api/backends/`. Only the [saved-profile relay](REMOTE_RELAY.md#saved-profile-relay) accepts the query form on its designated GET routes.

A reverse proxy in front of loopback HTTP must enforce its own access boundary if it presents requests as local. A loopback `Host` with neither `Origin` nor `Referer` passes the local source check; with `--dangerously-skip-auth`, the backend also skips password authentication.

The default server-side session expiry is 24 hours idle and seven days absolute; `CODENOMAD_SESSION_IDLE_SECONDS` and `CODENOMAD_SESSION_ABSOLUTE_SECONDS` override these limits. The password-session cookie has a fixed seven-day `Max-Age`, independent of the server-side deadlines. A successful password save replaces the credential and revokes that user's local sessions. A failed save returns HTTP 409 and preserves the current credential and sessions (`packages/server-rs/src/auth/mod.rs`).

`POST /api/auth/logout` on the local listener revokes the current server-side session and clears its cookie. For paired browsers on either HTTPS channel it clears the device cookie and revokes that device's preview capabilities while keeping its paired-device registration (`packages/server-rs/src/auth/mod.rs`, `packages/server-rs/src/auth/remote.rs`). Remote HTTPS and the tunnel require pairing independently of local password or skipped-auth settings.

### Isolated remote preview capabilities

Ordinary session preview tokens admit `/previews/<token>/…` content without a device cookie on both HTTPS channels when **Web previews** is enabled and source checks pass. A live token accepts an absent `Origin`, the opaque `null` value, or the exact channel origin. Established ingress transfers, including WebSockets, are tied to the preview's lifetime, the ingress socket and the remote-preview cutoff signal. Ordinary direct HTTPS transfers follow the preview's own lifetime (`packages/server-rs/src/previews/mod.rs`).

**Web previews** is enabled by default (`packages/server-rs/src/auth/devices/mod.rs`, `packages/server-rs/src/auth/devices/routes.rs`). The local `PUT /api/remote-control/previews` controls new admission on both channels. Disabling it cuts ingress preview transfers and revokes device-owned preview capabilities on both channels. `/api/meta` reports `previewsUnavailable` to remote views. Live voice follows the [separate gateway and relay lifetimes](#live-voice-upgrades).

The local listener handles preview capabilities before password authentication. Per-token `*.preview.localhost` hosts serve only preview content and reject application routes. An exact live `/previews/<token>/…` path on `127.0.0.1:<port>` or `localhost:<port>` goes directly to the content handler after source checks, without granting an application principal (`packages/server-rs/src/main.rs`, `packages/server-rs/src/previews/mod.rs`).

The separate preview asset fallback exists only on the local router. It requires a principal from local authentication and a same-origin `Referer` naming a live preview. `/` and the `/api`, `/workspaces`, `/sidecars`, `/auth`, `/login` and `/previews` route families are excluded.

`packages/server-rs/src/previews/proxy.rs` rejects preview capability hosts and the isolated listener's port. On backend and ingress ports, localhost names and loopback or unspecified addresses count as local, including IPv4-mapped aliases of those addresses. The proxy rejects the destination if any resolved address is protected; host interface addresses also count on the remote HTTPS port. Eligible addresses are pinned for the HTTP or WebSocket connection. Saved-server relay previews use a separate content capability scoped to the saved destination generation; private credentialed calls create and delete the remote token. Pinned HTTPS previews and embedded SideCars use a certificate-checking content relay for HTTP and WebSocket traffic. See [remote preview transport](BROWSER_REMOTE_PREVIEW.md#remote-preview-content-transport).

The SideCar proxy checks its loopback destination port against the host's HTTP, HTTPS and ingress listeners before dialing. On HTTP requests and WebSocket handshakes it removes the configured session cookie, `codenomad_session`, the `codenomad_session_` namespace and `__Host-codenomad_device` from the upstream request, and filters those same names out of response `Set-Cookie` (`packages/server-rs/src/sidecars/proxy.rs`).

Local SideCars shown through the proxy are trusted application-origin content; the desktop app opens some [at their own address](BROWSER_NATIVE_HOSTS.md), outside that origin. Rune's Web client allows both scripts and same-origin access for their frames (`packages/rune-app/src/preview/web.rs`). Cookie filtering protects the upstream exchange; served scripts retain application-origin access. Open only trusted local SideCars.

Both remote HTTPS channels admit authenticated paired callers to SideCar registration: `GET` and `POST /api/sidecars`, and `PUT` and `DELETE /api/sidecars/:id` (`packages/server-rs/src/sidecars/mod.rs`). For `/sidecars/` content, the local listener uses its ordinary gate. Direct HTTPS admits paired browsers and sets `/api/meta.sidecarsAllowed` when the current `server.sidecarsOverDirectHttps` flag is explicitly `true`. **Settings → SideCars → Open SideCars over HTTPS** sets this flag (`packages/rune-app/src/settings/sidecars/view.rs`). A direct WebSocket upgrade requires a matching channel `Origin` or `Referer` and retains the device principal's cancellation signal (`packages/server-rs/src/auth/remote.rs`, `packages/server-rs/src/meta.rs`, `packages/server-rs/src/sidecars/proxy.rs`). Paired devices can set the flag too.

### Live voice upgrades

The voice gateway accepts `GET /api/speech/conversation/live` with a raw query of exactly `engine=gemini-live`, `engine=openai-realtime` or `engine=dictation` ([live dictation](DESKTOP_SPEECH_DICTATION.md#live-dictation)) and rejects `Sec-WebSocket-Protocol` (`packages/server-rs/src/speech/live/contract.rs`, `packages/server-rs/src/speech/live/mod.rs`). It requires an exact secure-context `Origin` and rejects preview capability hosts (`*.preview.localhost`) in either `Host` or `Origin`, even over HTTPS. The local listener accepts a loopback `Origin`. For password-authenticated local voice, the gateway retains the session principal and ends the stream when logout, session expiry or successful password replacement cancels it (`packages/server-rs/src/auth/mod.rs`).

Both remote channels require their exact HTTPS Origin and a paired device. An upgrade carrying `X-CodeNomad-Server-Request: 1` requires a paired server device (`packages/server-rs/src/auth/remote.rs`). The gateway ties that stream to the device principal across the HTTP-to-WebSocket handoff. Paired-browser voice also tracks the accepting socket on the tunnel and listener-owned HTTPS origins; proxy aliases use the device principal for that lifetime. Device revocation or expiry cancels the device principal, and backend shutdown ends all voice streams.

On the browser-facing HTTPS hop, `GET /api/backends/:id/api/speech/conversation/live` requires a paired browser, enabled `multiBackend`, and the exact channel `Origin`. The relay guard rejects `X-CodeNomad-Server-Request` on this hop (`packages/server-rs/src/previews/backend.rs`, `packages/server-rs/src/auth/remote.rs`).

Before forwarding the upgrade, the relay verifies the proof and strips it from the query if present. On the upstream hop it sends the destination's `Origin` and attaches its private cookie when present. It adds `X-CodeNomad-Server-Request: 1` only for a server-device credential. When SSH reaches a password-backed server's loopback HTTP listener, the cookie authenticates the upgrade as a local session and the voice gateway uses that session's principal (`packages/server-rs/src/previews/backend/relay.rs`, `packages/server-rs/src/speech/live/mod.rs`).

The relay tunnel ends when either side closes, the caller's principal is cancelled or the saved destination generation retires. The target backend supplies the provider settings and keys. In a saved-server session, desktop Rune reads the engine preference from the local host and falls back to the app's saved choice if the host has none. Rune Web reads the browser-local choice directly. Both local stores key the choice by the local host's origin and default to Classic when the choice or origin is missing. Before connecting, Rune checks local consent for the saved destination and engine (`packages/rune-app/src/composer/live_voice.rs`, `packages/rune-app/src/settings/speech/conversation.rs`, `crates/codenomad-client/src/backend.rs`). Read [desktop speech](DESKTOP_SPEECH.md#remote-server-windows) for local device dictation.
