# Web Push (VAPID)

CodeNomad delivers minimal, principal-bound Web Push alerts directly from `packages/server-rs/src/push/` using VAPID (RFC 8292, ES256) and `aes128gcm` content encryption (RFC 8291) implemented on `ring`.

## Principal binding, privacy, and revocation

- VAPID keys, active subscriptions (max 64), and short-lived route tokens (max 512, 24 h TTL) persist atomically under `<data>/web-push.json` with owner-only permissions (`fs_util::private_io`, 256 KiB ceiling).
- Paired browser/PWA clients bind subscriptions to `(deviceId, origin)` verified by the remote HTTPS/tunnel gate; authenticated local callers require a secure origin (`https://` or `http://localhost` / `http://127.0.0.1`) and are refused when authentication is disabled (`auth.skip`). Paired server devices and `x-codenomad-server-request` calls are refused (`404`).
- Revoking, logging out (`auth/mod.rs`), or evicting a paired device (`auth/devices/{routes,storage,invitations}.rs`) immediately removes its subscriptions and route tokens (`app.push.revoke_device`), and concurrent subscription writes or route resolutions are fenced against `logout_epoch`. Toggling Remote Previews policy preserves Web Push subscriptions. Rotating the local server password via `POST /api/auth/password` clears local-origin subscriptions (`app.push.revoke_local`).
- Push payloads carry only `{ v: 1, kind, tag, routeToken, ts }`. Message text, command output, failure details, thread IDs, and session IDs never leave the server in push relays; the authenticated client resolves `routeToken` via `GET /api/push/routes/{token}` (strictly scoped to its owning principal) and reads the thread over `/api/direct/*`.

## HTTP contract and delivery safeguards

All `/api/push/*` responses (including errors, fallbacks, auth/remote refusals, and preview-capability host refusals) carry `Cache-Control: no-store`.

- `GET /api/push/status`: returns `{ enabled, vapidPublicKey, subscribed, preferences }`.
- `PUT /api/push/subscription`: validates a canonical HTTPS port-443 non-local endpoint URL (no credentials, fragments, or leading/trailing/empty-label dots) and P-256 `p256dh`/`auth` keys, then stores the subscription and preferences (`directMessages`, `needsInput`, `sessionDone`).
- `DELETE /api/push/subscription`: removes the caller's subscription and route tokens (`204`).
- `GET /api/push/routes/{token}`: resolves an unexpired route token for its owning principal (`404` otherwise).

Outbound delivery (`packages/server-rs/src/push/transport.rs`) resolves DNS with a bounded timeout, rejects non-public IPs (loopback, private, link-local, CGNAT, ULA, 6to4 `2002::/16`, `2001::/23`, documentation `2001:db8::/32` and `3fff::/20`, IPv4-mapped private), pins the verified addresses through a fail-closed resolver with HTTPS-only, redirects, retries, and proxies disabled, and automatically prunes subscriptions on `404`/`410 Gone`. Direct-message dispatch deduplicates per `(owner, eventKey)` and suppresses delivery whenever `direct.has_unhandled_message` reports the message is already read or superseded by a delivered human reply. `crates/codenomad-client/src/push.rs` exposes the typed client contract across desktop, mobile, and `wasm32`.
