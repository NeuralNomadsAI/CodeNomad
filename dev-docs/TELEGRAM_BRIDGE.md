# Native Telegram Bridge

The native Telegram bridge mirrors [Direct channel](DIRECT_CHANNEL.md) threads bidirectionally with paired Telegram private chats or forum topics through a single centralized Bot API adapter in `packages/server-rs/src/telegram/`.

## Storage, secrets and host-only administration

- State is persisted atomically under `<data>/telegram-bridge.json` (`packages/server-rs/src/telegram/store.rs`) using owner-only permissions (`fs_util::private_io`) and a 512 KiB store ceiling with automatic FIFO compaction of mirrored-message and callback lookup rings.
- The bot token (`<digits>:<secret>`) is verified live via `getMe` before persistence, stays server-side, and is sanitized out of transport and API error descriptions. Status responses expose only `maskedToken` (`<bot_id>:***`), `botId`, and `botUsername`.
- HTTP administration routes (`/api/telegram/*` in `packages/server-rs/src/telegram/routes.rs`) mount strictly on the local loopback listener, carry `Cache-Control: no-store` across local, preview-host, and remote middlewares (`auth_types::is_telegram_path`), and remain host-only (`LOCAL_ONLY_PREFIXES` in `auth/remote_admin.rs`):
  - `GET /api/telegram/status`: current configuration mask, runtime state, paired chats, active pairing preview (`expiresAt`, `remainingAttempts`), and thread bindings.
  - `PUT /api/telegram/config`: validates and verifies a new `botToken`, toggles `enabled` / `autoMirrorNewThreads`, or sets/clears `defaultChatId`. Switching to a different `botId` clears existing paired chats, bindings, and `defaultChatId` so the new bot must pair freshly.
  - `DELETE /api/telegram/config`: wipes the stored token, disables the bridge, revokes all active Telegram chat principals, and clears pairings and bindings.
  - `POST /api/telegram/pairing` / `DELETE /api/telegram/pairing`: creates (returns the plaintext `CN-XXXXX-XXXXX` code once; stores only its SHA-256 hash, 10-minute TTL, and 10-attempt budget) or cancels the one-time pairing challenge.
  - `DELETE /api/telegram/chats/{chatId}`: unpairs a chat, revokes its `Principal` immediately, and clears its thread bindings and lookup rings.
  - `PUT /api/telegram/bindings/{threadId}` / `DELETE /api/telegram/bindings/{threadId}`: binds or unbinds an existing Direct thread to a paired `(chatId, optional messageThreadId)` topic.
- `crates/codenomad-client/src/telegram.rs` provides the typed cross-platform client contract (desktop, mobile, `wasm32`).
- State mutations emit a minimal `telegram.statusUpdated` SSE event (`configured`, `enabled`, `running`, `pairedCount`).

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
