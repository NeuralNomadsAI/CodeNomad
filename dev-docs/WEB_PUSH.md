# Web Push (VAPID)

CodeNomad delivers minimal, principal-bound Web Push alerts directly from `packages/server-rs/src/push/` using VAPID (RFC 8292, ES256) and `aes128gcm` content encryption (RFC 8291) implemented on `ring`.

## Principal binding, privacy, and revocation

- VAPID keys, active subscriptions (max 64), and short-lived route tokens (max 512, 24 h TTL) persist atomically under `<data>/web-push.json` with owner-only permissions (`fs_util::private_io`, 256 KiB ceiling).
- Paired browser/PWA clients bind subscriptions to `(deviceId, origin)` verified by the remote HTTPS/tunnel gate; authenticated local callers require a secure origin (`https://` or `http://localhost` / `http://127.0.0.1`) and are refused when authentication is disabled (`auth.skip`). Paired server devices and `x-codenomad-server-request` calls are refused (`404`).
- Revoking, logging out (`auth/mod.rs`), or evicting a paired device (`auth/devices/{routes,storage,invitations}.rs`) immediately removes its subscriptions and route tokens (`app.push.revoke_device`), and concurrent subscription writes or route resolutions are fenced against `logout_epoch`. Toggling Remote Previews policy preserves Web Push subscriptions. Rotating the local server password via `POST /api/auth/password` clears local-origin subscriptions (`app.push.revoke_local`).
- Push payloads carry only `{ v: 1, kind, tag, routeToken, ts }`. Message text, command output, failure details, thread IDs, and session IDs never leave the server in push relays; the authenticated client resolves `routeToken` via `GET /api/push/routes/{token}` (strictly scoped to its owning principal) and reads the thread over `/api/direct/*`.

## Reading a Direct thread while an alert is queued

Publish two agent messages, M2 and M3, then mark the thread read through M2.
The [Direct fixture](../packages/server-rs/src/direct/tests.rs) checks that
`unreadCount` is one. M3 remains eligible even if both timestamps match.
[`has_unhandled_message`](../packages/server-rs/src/direct/store.rs) compares
positions in the thread. A later [delivered reply](DIRECT_CHANNEL.md#did-the-reply-reach-the-session)
also suppresses an alert for an earlier message. Reading a question can
suppress its alert while `needsReply` stays true.

To investigate a missing alert, follow the message ID:

1. A new [agent publication](../packages/server-rs/src/direct/routes.rs)
   emits `direct.threadUpdated` and calls `notify_direct_message`. A
   deduplicated publication skips both.
2. [`prepare_dispatches`](../packages/server-rs/src/push/store.rs) selects
   subscriptions with `directMessages` enabled. It persists route tokens
   and records the owner and event key in memory before network delivery.
   The event key includes both thread and message IDs; the topic groups
   alerts by thread.
3. After acquiring a dispatch slot, [`dispatch_one`](../packages/server-rs/src/push/routes.rs)
   rechecks the message and subscription. A read through M2 at this point
   can suppress M2. A read after the check can race with the outbound send.

The [push fixture](../packages/server-rs/src/push/tests.rs) captures the
outbound request with a test sender. It checks that device A can resolve
its token and that device B receives 404. Actual notification display
requires a separate check on the receiving device.

## HTTP contract and delivery safeguards

All `/api/push/*` responses (including errors, fallbacks, auth/remote refusals, and preview-capability host refusals) carry `Cache-Control: no-store`.

- `GET /api/push/status`: returns `{ enabled, vapidPublicKey, subscribed, preferences }`.
- `PUT /api/push/subscription`: validates a canonical HTTPS port-443 non-local endpoint URL (no credentials, fragments, or leading/trailing/empty-label dots) and P-256 `p256dh`/`auth` keys, then stores the subscription and preferences (`directMessages`, `needsInput`, `sessionDone`).
- `DELETE /api/push/subscription`: removes the caller's subscription and route tokens (`204`).
- `GET /api/push/routes/{token}`: resolves an unexpired route token for its owning principal (`404` otherwise).

Outbound delivery (`packages/server-rs/src/push/transport.rs`) resolves DNS with a bounded timeout, rejects non-public IPs (loopback, private, link-local, CGNAT, ULA, 6to4 `2002::/16`, `2001::/23`, documentation `2001:db8::/32` and `3fff::/20`, IPv4-mapped private), pins the verified addresses through a fail-closed resolver with HTTPS-only, redirects, retries, and proxies disabled, and automatically prunes subscriptions on `404`/`410 Gone`. Direct-message dispatch deduplicates per `(owner, eventKey)` and suppresses delivery whenever `direct.has_unhandled_message` reports the message is already read or superseded by a delivered human reply. `crates/codenomad-client/src/push.rs` exposes the typed client contract across desktop, mobile, and `wasm32`.
