# Web Push (VAPID)

CodeNomad delivers minimal, principal-bound Web Push alerts directly from `packages/server-rs/src/push/` using VAPID (RFC 8292, ES256) and `aes128gcm` content encryption (RFC 8291) implemented on `ring`.

## Principal binding, privacy, and revocation

- VAPID keys, active subscriptions (max 64), and short-lived route tokens (max 512, 24 h TTL) persist atomically under `<data>/web-push.json` with owner-only permissions (`fs_util::private_io`, 256 KiB ceiling).
- Paired browser/PWA clients bind subscriptions to `(deviceId, origin)` verified by the remote HTTPS/tunnel gate; authenticated local callers require a secure origin (`https://` or `http://localhost` / `http://127.0.0.1`) and are refused when authentication is disabled (`auth.skip`). Paired server devices and `x-codenomad-server-request` calls are refused (`404`).
- Revoking, logging out (`auth/mod.rs`), or evicting a paired device (`auth/devices/{routes,storage,invitations}.rs`) immediately removes its subscriptions and route tokens (`app.push.revoke_device`), and concurrent subscription writes or route resolutions are fenced against `logout_epoch`. Toggling Remote Previews policy preserves Web Push subscriptions. Rotating the local server password via `POST /api/auth/password` clears local-origin subscriptions (`app.push.revoke_local`).
- Push payloads carry only `{ v: 1, kind, tag, routeToken, ts }`. Message text, command output, failure details, thread IDs, and session IDs never leave the server in push relays; the authenticated client resolves `routeToken` via `GET /api/push/routes/{token}` (strictly scoped to its owning principal) into a Direct thread or a conversation.

## Needs input and Session done

[`push/attention.rs`](../packages/server-rs/src/push/attention.rs) sends both from the server's OpenCode events, with or without an open window or project, once the server is connected to OpenCode: the desktop's server connects at startup, a standalone server once a project has been opened.

| Alert | Sent | Silent |
| --- | --- | --- |
| Needs input | OpenCode still lists a `permission.asked` request 3 s later. A subagent's request names the conversation that started it. | The request was answered, refused or withdrawn, including by an automatic permission mode. |
| Session done | 3 s after `session.execution.succeeded`, `failed` or `interrupted` for `inactivity`, OpenCode reports the conversation idle (the desktop notification rule). | Subagents, other interruptions, and turns followed by another one (queued message, continuation, retry, compaction). |

Mission schedule carriers ring neither. A question rings as its [Direct card](DIRECT_CHANNEL.md).

Only live events ring: a request already waiting when the server starts or reconnects stays in the dock, so it never rings twice, and a reconnection drops the alerts still in their 3 s. An alert replaces the earlier one of the same conversation and kind. Each phone follows its own preferences, whatever any screen shows.

The route names the conversation and the folder of the open project that owns it. The app selects that folder's tab, opening the folder when no tab has it, then the conversation ([`push_conversation.rs`](../packages/rune-app/src/shell/direct/push_conversation.rs)); any other navigation drops the jump, and a refused step (tab limit, failed opening) shows Notification History instead. While the app is still connecting or restoring, the jump waits up to 30 s after the tap, then is forgotten.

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

## Browser and PWA client integration

- `scripts/rune/bundle-web.mjs` packages a push-only Service Worker (`push-sw.js` from `scripts/rune/web-push-sw.mjs`), a PWA manifest (`manifest.webmanifest`, linked with `crossorigin="use-credentials"`), and `icon-192.png`/`icon-512.png`; `packages/server-rs/src/host/ui.rs` (`rune_asset_path`) serves these assets to paired browsers alongside the Rune bundle.
- `scripts/rune/web-bootstrap.mjs` lists `./push-sw.js` in `OWN_SERVICE_WORKERS` so legacy 1.x `./sw.js` self-heal preserves the push worker. `push-sw.js` registers no `fetch` listener and renders only static localized alert labels from the embedded catalogue.
- On `wasm32`, `packages/rune-app/src/platform/push_web.rs` and `packages/rune-app/src/settings/web/push.rs` expose the Web Push card in Settings -> Notifications (synchronous `Notification.requestPermission()` in the Enable click, VAPID key comparison/re-subscription, preference toggles without destructive browser unsubscribe on transient errors, disable/unsubscribe, iOS Home Screen prompt, `pushsubscriptionchange` re-sync even before Settings opens, and browser unsubscribe on pairing loss via `chat::events::on_pairing_lost`).

### Following a push alert into Direct

Click an alert while the pairing page is the only window open. The
[worker](../scripts/rune/web-push-sw.mjs) skips `remote-pair` and opens
`./#push=<routeToken>`. The fragment stays out of the HTTP request.
With an existing app window in scope, the [worker tests](../scripts/rune/web-push-sw.test.mjs)
show the other path: focus that window and send `codenomad.push.open`
by `postMessage`.

The [browser bridge](../packages/rune-app/src/platform/push_web.rs) queues
the token. Once authentication and pairing allow it, [Direct polling](../packages/rune-app/src/shell/direct/sync.rs)
asks the server to [resolve the token](../crates/codenomad-client/src/push.rs).
A 404 leaves the current view in place. Losing the pairing clears queued
and in-flight routes.

In the [navigation fixture](../packages/rune-app/src/shell/direct/push_tests.rs),
`dth_uncached` starts both inbox and detail reads in the same poll.
For an alert without a thread ID,
[`open_from_push`](../packages/rune-app/src/shell/direct.rs) closes Direct
and goes to the conversation, or opens Notification History when the route
names none. In both cases the request to close Settings
passes through the [draft and save checks](../packages/rune-app/src/settings/web/close.rs).
If a previous thread is still loading, follow
[the change of thread](DIRECT_CHANNEL_VOICE_UI.md#switching-threads-during-a-read).
