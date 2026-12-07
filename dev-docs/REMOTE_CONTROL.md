# Remote Control

Remote Control reaches CodeNomad without an inbound port. The OpenTunnel relay forwards TLS traffic to the backend's OpenTunnel client; it terminates TLS there and passes HTTP to a dedicated loopback ingress. Direct HTTPS uses the backend's own TLS listener and its own paired devices.

## Transport

`packages/server-rs/src/remote_control/tunnel.rs` uses the Rust OpenTunnel client and the device's shared `default` identity. CodeNomad persists its own random `codenomad-<hex>` route. Keep per-route PROXY protocol off. Start allows five minutes for identity, certificate and attachment; Stop closes the bridge and preserves the shared identity.

`packages/server-rs/src/remote_control/mod.rs` persists launch resume in the device registry. Automatic resume requires the private data directory's live-PID `remote-control.owner` lease (`lease.rs`) and exits if another backend holds it. An explicit Start request from the UI can proceed while another backend holds the lease. A background resume from the saved choice issues no pairing code. Explicit Stop clears the launch choice; tunnel failure or backend shutdown leaves it available for a later launch. Rune Preferences → Remote Access (`packages/rune-app/src/settings/remote.rs`) polls while connecting, shows devices even when the tunnel is off and offers Stop after a failed resume with launch still enabled. Start and its cancellation carry the same `X-CodeNomad-Remote-Start` UUID; a late receipt is reconciled by `tunnelPairingId`. Whole-tunnel Stop uses DELETE or a POST Stop without a Start UUID.

## Administrator policy

`packages/server-rs/src/host/cli.rs` validates the inherited policy:

- `CODENOMAD_REMOTE_CONTROL=disabled` disables tunnel start/resume, pairing and device authorization. The host can still list and revoke devices. Settings follows `disabledByAdministrator`.
- `CODENOMAD_LOCKED_HOST=<address>` overrides the launch address, `--host` and saved listening mode. `/api/meta` reports `listeningLocked`; Rune disables the listening switch.

## Rust server CLI

- `codenomad-rs serve --remote-control` (`CLI_REMOTE_CONTROL`) starts the tunnel in the background. After acquiring `remote-control.owner`, it saves the launch-resume choice and connects. If another backend owns the lease or the tunnel fails to connect, the local server keeps running. `CODENOMAD_REMOTE_CONTROL=disabled` rejects the switch at startup (`packages/server-rs/src/host/cli.rs`, `packages/server-rs/src/main.rs`, `packages/server-rs/src/remote_control/mod.rs`).
- The switch permits startup without a configured password. With local authentication enabled and no password, protected loopback routes require a session obtained by exchanging a token requested with `--generate-token` (`packages/server-rs/src/auth/mod.rs`).
- On successful CLI startup, a terminal on stdout gets a five-minute, single-use pairing link and its QR code; redirected stdout gets a command hint. Run `codenomad-rs pair [--config <path>]` in a terminal as the server user with the same configuration (`CLI_CONFIG`) to request a fresh link from the connected tunnel. `pair` requires terminal stdout before requesting a link (`packages/server-rs/src/remote_control/cli_pair.rs`).
- The standalone loopback HTTP listener mounts `POST /api/remote-control/local-pair` outside the UI session gate. It requires a loopback peer and the exact registered `Host` and rejects `Cookie`, `X-CodeNomad-Server-Request`, `Origin`, `Referer` and `Sec-Fetch-Site` before checking the request HMAC. The CLI authenticates the reply with the same secret and nonce. The connected tunnel's lease owner publishes the port and per-registration secret in private `remote-control-cli.json` in the configuration directory (Unix mode `0600`; private directory ACL on Windows). Tunnel teardown removes the registration before releasing the lease (`packages/server-rs/src/main.rs`, `packages/server-rs/src/remote_control/cli_pair.rs`, `packages/server-rs/src/remote_control/mod.rs`, `packages/server-rs/src/remote_control/lease.rs`).
- Fixture launches with `CNRS_FIXTURE_URL` ignore `CLI_REMOTE_CONTROL`, reject an explicit `--remote-control` or `pair`, and omit the local pairing route (`packages/server-rs/src/bench.rs`, `packages/server-rs/src/host/cli.rs`, `packages/server-rs/src/main.rs`).

## Admission

The ingress attaches its remote channel at socket acceptance (`packages/server-rs/src/remote_control/ingress.rs`); that membership is authoritative even though the peer is on loopback. `packages/server-rs/src/auth/remote.rs` matches `Host` to an admitted HTTPS origin. The gate validates origin-form paths before routing: it rejects absolute targets, malformed escapes and ambiguous decoded segments, with narrow encoded-segment allowances for instance storage keys and session media IDs. Static route matching uses the original segment spelling. Standard gate refusals, such as malformed paths or a mismatched `Host`, send `Connection: close` to prevent an unread body carrying over to the next request.

Ordinary browser mutations require the exact channel `Origin`. Whenever a browser sends an `Origin` on an ordinary route, it must match, including on `GET`/`HEAD` to `/` and `/remote-pair`. Those entry navigations alone may carry a foreign `Referer`. The device principal and its cancellation signal guard dispatch and the response stream. Keep host-only APIs, `/sidecars/` and the private automation bridge on the local channel. `/api/meta` exposes the host's UI capabilities; local password administration and global OpenCode log snapshots stay local.

Before dispatching a paired-device request to the application, the remote gate strips `Forwarded`, `X-Forwarded-For`, `X-Forwarded-Host`, `X-Forwarded-Proto`, `X-Real-IP`, `X-CodeNomad-Remote-Control` and `X-CodeNomad-Backend-Authority`. It preserves the last header only for the reviewed paired-browser relay and preview control routes (`packages/server-rs/src/auth/remote.rs`, `packages/server-rs/src/auth/mod.rs`).

The unpaired bundle path serves only assets classified public by `packages/server-rs/src/host/ui.rs`. On Rune, the pairing page is public and the app HTML and runtime assets require a paired device. Unpaired root HTML navigation redirects to `/remote-pair`; `/api/auth/status` reports `pairingRequired`.

`packages/server-rs/src/auth/devices.rs` issues one five-minute, single-use pairing code at a time for the requested channel, and puts it in the link fragment. Both the code and resulting device credential are scoped to that channel. The private registry stores SHA-256 credential hashes. Browsers receive a `Secure; HttpOnly; SameSite=Lax` `__Host-codenomad_device` cookie. Idle devices expire after 30 days; revocation, least-recent eviction at the 32-device limit and expiry cancel the affected principal and its streams. Stopping the tunnel or losing an active tunnel cancels its pending pairing and device principals, revokes its preview capabilities and closes its ingress. Direct HTTPS devices retain their authority (`packages/server-rs/src/remote_control/mod.rs`).

`POST /api/remote-control/pair` requires the exact channel `Origin` on direct HTTPS. On the tunnel, the same route also accepts a native exchange with `Origin`, `Referer` and `Sec-Fetch-Site` all absent (`packages/server-rs/src/auth/remote.rs`).

Server-to-server pairing uses `POST /api/remote-control/server-pair` with `X-CodeNomad-Server-Pairing: 1` and a strict JSON exchange on the ingress or an admitted direct HTTPS origin. Before redeeming the code, `packages/server-rs/src/auth/remote.rs` rejects `Cookie`, `Cookie2`, `Authorization`, `Proxy-Authorization`, `Origin`, `Referer`, and all `Sec-*` and `Access-Control-Request-*` headers, including empty values. Success delivers `{ device, credential }` as `Cache-Control: no-store` JSON without a `Set-Cookie` header (`packages/server-rs/src/auth/devices.rs`).

Routes requiring a paired device derive authority exclusively from a valid device credential for their channel. Missing, expired, revoked or wrong-channel credentials fail device admission; local password cookies and skipped-auth settings apply to the local listener (`packages/server-rs/src/auth/remote.rs`, `packages/server-rs/src/auth/devices.rs`).

The closed method/path catalog applies to stored server devices even when they omit `X-CodeNomad-Server-Request`. With a valid paired credential, ordinary mutations without an `Origin` require `X-CodeNomad-Server-Request: 1` and the absence of browser metadata. Relayed live voice requires that header, a paired server device and the exact channel `Origin`. Direct HTTPS rejects explicit server requests with browser metadata, allowing the voice handshake headers and its `Origin`. On the tunnel, an explicit request with the exact channel `Origin` can still pass the source and catalog checks with browser metadata. Direct HTTPS server devices using the header may also call `POST /api/memory` and `GET`, `HEAD` or `PUT /api/memory/settings` (`packages/server-rs/src/auth/remote.rs`).

The host can create pairing links and revoke devices through `/api/remote-control/`. Authenticated remote callers can read status with management disabled. The failure bucket covers server-to-server pairing on both channels and browser pairing on direct HTTPS; tunnel browser pairing is outside that bucket. A valid code is checked before the failure bucket.

The registry removes the revoked credential in memory before persisting the change. A failed revocation write locks authorization for all paired devices, cancels their active principals and revokes their preview capabilities; the device row remains pending for a host retry (`packages/server-rs/src/auth/devices.rs`).

## Saved-profile relay

Rune Preferences → Servers and the launcher use the host's `/api/remote-servers/` and `/api/backends/` routes (`packages/server-rs/src/previews/backend.rs` and `packages/server-rs/src/previews/backend/endpoints.rs`). The local guard requires a live principal. It accepts an `Origin` equal to `http://<Host>`. With Origin absent, a same-origin `Referer` is accepted only on `GET`/`HEAD` with `Sec-Fetch-Site: same-origin`. Local requests with neither header require a single 43-character base64url-shaped `X-CodeNomad-Backend-Authority` header on `/api/backends/`; the handler checks it against the current destination generation. The literal `bootstrap` requires the ordinary Origin or applicable Referer path.

`ui.settings.multiBackend` is enabled by default. It gates the reviewed relay operations for paired browsers on Remote Control or direct HTTPS, and also gates local Browse and Connect. Existing relay proofs are unusable while it is disabled. The same live-principal rule covers changes to `ui.remoteServers`, including a whole-owner patch that removes the list (`packages/server-rs/src/settings/mod.rs`). The browser-device admission for the memory routes additionally requires that flag to be explicitly `true`, independently of the direct HTTPS server-device rule above. See [Agent memory](AGENT_MEMORY.md).

Connect takes the destination from the saved profile. When the caller supplies `expected`, the host compares its normalized `baseUrl`, `skipTlsVerify` and optional `ssh.host` to that destination. A mismatch returns HTTP 404 `unknown_server` before sending credentials (`packages/server-rs/src/previews/backend/endpoints.rs`).

When adding a saved server from a pairing link, Rune clears the one-use link from the launcher field before dispatch. It probes and stores the normalized origin in the profile, then passes the link to Connect for the pairing exchange (`packages/rune-app/src/launcher/server_add.rs`).

`POST /api/remote-servers/probe` accepts only a bare HTTP(S) origin with an optional trailing `/`. Userinfo, other paths, queries and fragments fail before DNS or dialing, with HTTP 400 and a fixed `invalid` error that omits the supplied URL (`packages/server-rs/src/previews/backend/credentials.rs`, `packages/server-rs/src/previews/backend/endpoints.rs`).

Pairing requires verified TLS. Where the profile permits the saved TLS exception (`skipTlsVerify`), it disables certificate verification (`packages/server-rs/src/previews/proxy.rs`). Stored credentials match the exact origin, optional SSH host and TLS policy; an omitted TLS flag means verified TLS. Credentials live in `remote-server-credentials.json` beside the host configuration (`packages/server-rs/src/previews/backend/credentials.rs`), written atomically with Unix mode `0600` (`packages/server-rs/src/auth/tls.rs`). DNS checks pin the dial and redirects are refused.

Pre-admission uses dedicated, source-checked handlers (`packages/server-rs/src/previews/backend/endpoints.rs`): `GET /api/backends/:id/api/meta` accepts `X-CodeNomad-Backend-Authority: bootstrap`; `POST /api/backends/:id/api/auth/login` and the saved-profile Connect route accept that marker or an absent proof. A supplied proof other than `bootstrap` must match the current generation. Metadata returns the proof after verifying the destination. Connect and relay login return the proof header when the request supplied `expected` and destination metadata was verified and a generation published; other successful branches return only `{ "ok": true }` as the result.

For a current, non-legacy password profile, metadata can restore the session after a credential refusal. For a known direct destination it attests the installation identity before sending the saved password, then retries metadata after login. Connect can restore the saved password session after a negative auth-status result when called without fresh credentials or a pairing link (`packages/server-rs/src/previews/backend/endpoints.rs`).

The host binds a relay proof to the destination generation and server identity. The business relay requires the exact live generation proof before upstream I/O: `X-CodeNomad-Backend-Authority`, or `__codenomad_authority` for EventSource and the live voice WebSocket. `packages/server-rs/src/previews/backend/relay.rs` restricts destination method/path pairs to the closed catalog in `packages/server-rs/src/auth/remote.rs`. Nested `/api/backends/` relays, `/api/remote-servers/` management, destination pairing and password administration are outside that catalog.

For ordinary HTTP the relay forwards only allowlisted caller headers. Caller cookies, authorization, Origin, forwarding headers and relay proofs stay local. The relay attaches the destination's private cookie when present, sends the exact saved destination Origin for password-backed writes and uses the server-device header for device requests. It dispatches the request once and returns the upstream status, including credential refusals. Response headers are allowlisted; the relay sets `Cache-Control: no-store`, `Content-Security-Policy: default-src 'none'; sandbox` and `X-Content-Type-Options: nosniff`.

Address, SSH or TLS changes immediately invalidate the old relay generation. Reconciliation cancels it and removes stale credentials from disk on a best-effort basis; a credential still on disk is usable only for its matching destination and TLS policy (`packages/server-rs/src/previews/backend.rs`, `packages/server-rs/src/previews/backend/credentials.rs`). Forget reports success only after erasing the stored credential. Identity replacement and backend shutdown retire the corresponding authority. Forget and backend shutdown each wait up to five seconds for the owned SSH forwards to close. Read mutation receipts on their original backend and Location; see [Missions creation recovery](MISSIONS.md#mission-profile-selection-and-creation-recovery).

A name-only rename preserves the proof. A successful reconnect reuses the live generation only when the destination, installation ID and credential digest all match. Renewing a cookie for the same saved username and password leaves the digest unchanged. A new credential with a different digest can replace the generation for the same installation, invalidating the old proof and cancelling its transfers (`packages/server-rs/src/previews/backend/credentials.rs`, `packages/server-rs/src/previews/backend/endpoints.rs`).

A saved `ssh.host` selects an OpenSSH forward (`packages/server-rs/src/previews/ssh.rs`). The backend's HTTP client reaches the forward over a Unix socket or Windows named pipe. The listener accepts only the backend's own process ID, checked through OS peer credentials, and relays the connection over OpenSSH's standard I/O (`packages/server-rs/src/previews/ssh/pipe.rs`). The forward retains the destination HTTP Host and TLS identity and uses strict known-host checks and batch authentication.

A replacement forward normally attests the same remote installation through an identity challenge or public metadata before sending credentials (`packages/server-rs/src/previews/backend/upstream.rs`). A key mismatch against the previous forward returns `ssh_host_key` before attestation and leaves the generation intact. The metadata check for a protected legacy peer uses only the existing session cookie bound to the expected installation, with the replacement's host key matching the recorded SSH host key. `verify_forward` retires the generation if the attestation step fails for a reason other than credential refusal. If attestation succeeds but the subsequent metadata has a missing, invalid or mismatched `serverId`, it retires the generation and attempts to erase the saved credential whose digest matches it. Connect and browse can report `ssh_unavailable`, `ssh_host_key` and `ssh_auth`; `GET /api/remote-servers/ssh-hosts` suggests concrete aliases from the backend user's SSH configuration.

### Remote UI operation lifetime

- Relay dispatch carries the captured request principal and exact destination generation through upstream I/O and response streaming. Closing or revoking that authority ends its transfers. A mutation already dispatched may complete remotely; reconcile before retrying.
- Browse, Connect and Forget use the same local/paired-browser guard. Browse returns HTTP 409 `needs_credentials` before requesting a folder listing if the destination reports that it is unauthenticated (`packages/server-rs/src/previews/backend/relay.rs`). Check the profile again at credential or result publication. A background SSH forward is owned by its destination generation, independently of any one waiting request.
- Memory and preview grants retain their own ownership checks; see [remote-client path capabilities](BROWSER_AUTOMATION.md#remote-client-path-capabilities) for content and revocation. Relayed live voice is the only supported business WebSocket upgrade.

## Direct HTTPS devices

Pairing targets an advertised origin accepted by the Rust TLS listener (`packages/server-rs/src/auth/tls.rs`, `auth/devices.rs`). Loopback and unspecified addresses are ineligible. Generate a direct pairing link from the local **Direct HTTPS pairing** control or `POST /api/remote-control/pairings` with `{ "origin": "https://…" }`. Exchange requires that channel's exact Origin and code. Its paired devices survive tunnel Stop and refresh. `/api/remote-control/status` exposes direct pairing origins to local management.

The desktop listening switch selects Local or All and saves `server.listeningMode` for the next launch (`packages/rune-app/src/settings/remote/direct.rs`). On desktop startup with `--host-from-config`, Local binds HTTPS to `127.0.0.1`; All binds HTTPS to `0.0.0.0` (all IPv4 interfaces). An explicit host via `--host` or `CLI_HOST` takes precedence over that setting, and `CODENOMAD_LOCKED_HOST` takes precedence over both. HTTP stays on `127.0.0.1` (`packages/server-rs/src/host/cli.rs`).

## Local HTTP source checks and password sessions

Before password-session admission, `packages/server-rs/src/auth/mod.rs` requires exactly one `Host`, `localhost:<port>` or `127.0.0.1:<port>` for the local listener. A supplied `Origin`, or the parsed `Referer` origin if Origin is absent, must equal `http://<Host>`; duplicate source headers fail. Local clients can omit both. A password cookie combined with `Sec-Fetch-Site: cross-site` or `same-site` is refused even when both source headers are absent. These source checks apply with `--dangerously-skip-auth`.

The local gate rejects the forwarding and authority headers listed under [Admission](#admission), with `X-CodeNomad-Backend-Authority` reserved for `/api/backends/`. The `__codenomad_authority` query carrier is reserved for the relay's exact EventSource and live voice GET routes.

The default server-side session expiry is 24 hours idle and seven days absolute; `CODENOMAD_SESSION_IDLE_SECONDS` and `CODENOMAD_SESSION_ABSOLUTE_SECONDS` override these limits. The password-session cookie has a fixed seven-day `Max-Age`, independent of the server-side deadlines. A successful password change revokes that user's local sessions.

`POST /api/auth/logout` on the local listener revokes the current server-side session and clears its cookie. For paired browsers on either HTTPS channel it clears the device cookie and revokes that device's preview capabilities while keeping its paired-device registration (`packages/server-rs/src/auth/mod.rs`, `packages/server-rs/src/auth/remote.rs`). Remote HTTPS and the tunnel require pairing independently of local password or skipped-auth settings.

### Isolated remote preview capabilities

See [remote preview transport](BROWSER_AUTOMATION.md#remote-preview-content-transport). Content admission is capability-scoped and cookie-free; the local `PUT /api/remote-control/previews` controls admission on both remote HTTPS channels. Disabling **Web previews** cancels ingress preview streams and revokes device-owned capabilities on both channels (`packages/server-rs/src/previews/mod.rs`). `/api/meta` reports `previewsUnavailable` to remote views.

`packages/server-rs/src/previews/proxy.rs` rejects preview capability hosts and the isolated listener's port, and checks all resolved answers against local backend and ingress listeners before dialing. Eligible addresses are pinned for the HTTP or WebSocket connection. Saved-profile preview content uses its generation's pinned transport with a content capability; private credentialed calls create and delete the remote token.

The local SideCar proxy checks its loopback destination port against the host's HTTP, HTTPS and ingress listeners before dialing. On HTTP requests and WebSocket handshakes it removes the configured session cookie, `codenomad_session`, the `codenomad_session_` namespace and `__Host-codenomad_device` from the upstream request, and filters those same names out of response `Set-Cookie` (`packages/server-rs/src/sidecars/proxy.rs`).

Local SideCars are trusted application-origin content. Rune's Web client allows both scripts and same-origin access for their frames (`packages/rune-app/src/preview/web.rs`). Cookie filtering protects the upstream exchange; served scripts retain application-origin access. Open only trusted local SideCars.

The Rust backend mounts the SideCar proxy only on the local router and rejects `/sidecars/` on both remote channels regardless of `server.sidecarsOverDirectHttps` (`packages/server-rs/src/main.rs`, `packages/server-rs/src/auth/remote.rs`). The flag remains host-only: remote writes are checked against the authoritative before and after documents, including removal of an enabled flag in a whole-owner patch (`packages/server-rs/src/settings/mod.rs`, `packages/server-rs/src/settings/normalize.rs`).

### Live voice upgrades

`/api/speech/conversation/live?engine=…` (`packages/server-rs/src/speech/live/mod.rs`) requires a recognized realtime engine and exact secure-context Origin. The local listener accepts a loopback Origin. For password-authenticated local voice, the gateway retains the session principal and ends the stream when logout, session expiry or successful password replacement cancels it (`packages/server-rs/src/auth/mod.rs`).

Both remote channels require their exact HTTPS Origin and a paired device. An upgrade carrying `X-CodeNomad-Server-Request: 1` requires a paired server device (`packages/server-rs/src/auth/remote.rs`). The gateway ties that stream to the device principal across the HTTP-to-WebSocket handoff. Paired-browser voice also tracks the accepting socket. Device revocation or expiry cancels the device principal, and backend shutdown ends all voice streams.

The saved-profile relay recognizes this exact upgrade path, verifies its relay proof and sends the destination's Origin and private credential (`packages/server-rs/src/previews/backend/relay.rs`). Its tunnel ends when either side closes, the caller's principal is cancelled or the saved destination generation retires. The target backend supplies the provider settings and keys. Rune selects the engine using its local host preference and checks local consent for that saved destination and engine before connecting (`packages/rune-app/src/composer/live_voice.rs`). Read [desktop speech](DESKTOP_SPEECH.md#remote-server-windows) for local device dictation.

## Validation

- `packages/server-rs/src/remote_control/tests.rs` covers launch resume, cancellation, ownership and tunnel lifecycle with simulated transport.
- `packages/server-rs/src/auth/remote_tests.rs`, `packages/server-rs/src/auth/devices.rs` and `packages/server-rs/src/auth/logout_tests.rs` cover pairing, channel admission and revocation.
- Relay, preview and SSH coverage lives in `packages/server-rs/src/previews/backend/tests.rs`, `packages/server-rs/src/previews/direct_tests.rs` and `packages/server-rs/src/previews/ssh/tests.rs`. Voice coverage lives in `packages/server-rs/src/speech/live_tests.rs`.

## Agent conventions

- Keep Remote Control first in Remote Access. Direct listening, password and addresses live in the separate disclosure; direct HTTPS pairing stays in the Remote Control card.
- Keep ingress membership authoritative. Never grant local authority from a forwarding header or substitute direct access for a stopped tunnel.
