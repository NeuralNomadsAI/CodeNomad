# Native Telegram Bridge

The native Telegram bridge mirrors [Direct channel](DIRECT_CHANNEL.md) threads bidirectionally with paired Telegram private chats or forum topics through a single centralized Bot API adapter in `packages/server-rs/src/telegram/`.

## Storage, secrets and host-only administration

- The [store](../packages/server-rs/src/telegram/store/mod.rs) writes `<data>/telegram-bridge.json` atomically through [private file I/O](../packages/server-rs/src/fs_util/private_io.rs). The 512 KiB limit includes the lookup tables for mirrored messages and callbacks. Compaction discards the oldest records first. The JSON contains the bot token in plaintext. Protect the file and its backups as credentials.
- The bot token (`<digits>:<secret>`) is verified live via `getMe` before persistence, stays server-side, and is sanitized out of transport and API error descriptions. Status responses expose only `maskedToken` (`<bot_id>:***`), `botId`, and `botUsername`.
- HTTP administration routes (`/api/telegram/*` in `packages/server-rs/src/telegram/routes.rs`) mount strictly on the local loopback listener, carry `Cache-Control: no-store` across local, preview-host, and remote middlewares (`auth_types::is_telegram_path`), and remain host-only (`LOCAL_ONLY_PREFIXES` in `auth/remote_admin.rs`):
  - `GET /api/telegram/status`: current configuration mask, runtime state, paired chats, active pairing preview (`expiresAt`, `remainingAttempts`), and thread bindings.
  - `PUT /api/telegram/config`: validates and verifies a new `botToken`, toggles `enabled` / `autoMirrorNewThreads`, or sets/clears `defaultChatId`. Switching to a different `botId` clears existing paired chats, bindings, and `defaultChatId` so the new bot must pair freshly.
  - `DELETE /api/telegram/config`: wipes the stored token, disables the bridge, revokes all active Telegram chat principals, and clears pairings and bindings.
  - `POST /api/telegram/pairing` / `DELETE /api/telegram/pairing`: creates (returns the plaintext `CN-XXXXX-XXXXX` code once; stores only its SHA-256 hash, 10-minute TTL, and 10-attempt budget) or cancels the one-time pairing challenge.
  - `DELETE /api/telegram/chats/{chatId}`: unpairs a chat, revokes its `Principal` immediately, and clears its thread bindings and lookup rings.
  - `PUT /api/telegram/bindings/{threadId}` / `DELETE /api/telegram/bindings/{threadId}`: binds or unbinds an existing Direct thread to a paired `(chatId, optional messageThreadId)` topic.
- `crates/codenomad-client/src/telegram.rs` provides the typed cross-platform client contract (desktop, mobile, `wasm32`).
- State mutations emit a minimal `telegram.statusUpdated` SSE event (`configured`, `enabled`, `running`, `pairedCount`), routed through `WorkspaceEvent::TelegramStatusUpdated` and `PreferencesWatch::take_telegram_status_updated` to refresh the host UI live.
- **Settings UI** (`packages/rune-app/src/settings/remote/telegram.rs`, `telegram/sync.rs`, `telegram/view.rs`, `telegram/chats_view.rs`): renders a collapsed-by-default **Telegram** disclosure inside **Settings → Remote Access** on the local host (opening automatically when configured or enabled, and staying hidden without flashing on paired remote clients or backends without the endpoint when `/api/telegram/status` returns `404` or `403`). It verifies and saves bot tokens without keeping the secret in memory, displays only `@botUsername` and `maskedToken`, toggles `enabled` / `autoMirrorNewThreads` and `defaultChatId`, issues or cancels one-time `/pair <CODE>` challenges, and requires inline confirmation before unpairing a chat or removing the bot configuration.

## The bot stopped receiving messages

Check `running` and `lastError` in the local status response. The
[worker](../packages/server-rs/src/telegram/worker.rs) keeps a `getUpdates`
request open for up to 25 seconds on Telegram's side. Telegram can answer
as soon as an update arrives. Most transport failures delay the next attempt
by 1, 2, 5, 15 and then 30 seconds. An unauthorized response pauses polling
until configuration changes or the worker stops.

In the [bot switch test](../packages/server-rs/src/telegram/bridge_tests.rs),
the first bot receives a 401. Configuring a different bot wakes the worker
and clears the pairings, thread bindings and default chat. The store ignores
an offset from the old configuration. The new bot processes update 50 and reports
`running: true`, but the sender needs to pair again before a prompt can
reach the session.

## One-time pairing and sender authorization

- Pairing requires redeeming an active one-time code via `/pair <CODE>` or `/start <CODE>` from a human Telegram account (`from.is_bot == false`). Code comparison is constant-time against the stored SHA-256 digest and consumes the code atomically on match. Invalid or unsolicited codes receive no reply.
- Every paired chat records `pairedByUserId` (the canonical Telegram user ID who redeemed the pairing code). Inbound messages and inline button callbacks are admitted only when the bridge is enabled, the chat is paired, and `from.id == pairedByUserId`.
- Each paired chat owns a dedicated revocable `Principal`. Unpairing a chat, disabling the bridge, rotating or deleting the bot token, or shutting down the server cancels its `Principal` immediately so any in-flight OpenCode delivery aborts before `POST /prompt`.

## Bidirectional mirroring and fail-closed routing

- **Outbound (Direct -> Telegram)**: `direct::routes` notifies `app.telegram.notify_direct_message` non-blockingly on newly published agent messages and delivered non-Telegram human replies. `telegram/worker.rs` mirrors sequentially to the thread's explicit binding (or `defaultChatId` when `autoMirrorNewThreads` is enabled), suppresses echo loops for `deviceId` starting with `telegram:`, truncates plain text cleanly to 4000 UTF-16 code units, and attaches inline keyboard buttons (`c:<random_token>`, <= 64 bytes) for `question` / `decision` choices.
- **Inbound (Telegram -> Direct -> OpenCode)**:
  - Inline choice taps (`callback_query`) verify the chat binding of the callback token and submit through `direct::submit_user_reply` with deterministic `clientMessageId = tg_choice_<token>`, preserving `inReplyTo`, `choiceId`, and `sourceRef`. Replayed taps deduplicate cleanly; once delivered, the inline keyboard is cleared.
  - Swipe-replies (`reply_to_message`) resolve the mirrored Telegram message to its canonical Direct `threadId` (and agent `inReplyTo` + `sourceRef`) with deterministic `clientMessageId = tg_msg_<chatId>_<messageId>`.
  - Plain text without `reply_to_message` routes only when `(chatId, messageThreadId)` maps uniquely to one Direct thread (dedicated forum topic binding or sole mirrored thread). Ambiguous chats fail closed and ask the user to reply directly to a specific message.
  - Inbound replies execute the full `direct::submit_user_reply` and `direct::delivery::deliver_reply` path (`session_cleanup`, `worktrees::fence`, `exact_root_supported`, `DirectoryProof`, `ensure_delivery_live`, and `delivery: "steer"` framing). Permissions, native Forms, and Wayfinder gates remain strictly isolated to their dedicated controls.
- Production transport targets `https://api.telegram.org` with redirects disabled, explicit timeouts, and a 1 MiB response ceiling. Tests inject a local loopback fake Bot API server (`#[cfg(test)]`) with synthetic credentials only.
