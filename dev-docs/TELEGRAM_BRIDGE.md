# Native Telegram Bridge

The native Telegram bridge mirrors [Direct channel](DIRECT_CHANNEL.md) threads bidirectionally with paired Telegram private chats or forum topics through a single centralized Bot API adapter in `packages/server-rs/src/telegram/`.

## Storage, secrets and administration

- The [store](../packages/server-rs/src/telegram/store/mod.rs) writes `<data>/telegram-bridge.json` atomically through [private file I/O](../packages/server-rs/src/fs_util/private_io.rs). The 512 KiB limit includes the lookup tables for mirrored messages and callbacks. Compaction discards the oldest records first.
- Bot token storage is protected by the operating system through the shared [Direct bridge credential store](../packages/server-rs/src/direct/secret.rs) via the Telegram scope in [secret.rs](../packages/server-rs/src/telegram/secret.rs):
  - **Windows**: Current-User DPAPI (`CryptProtectData` / `CryptUnprotectData` with `CRYPTPROTECT_UI_FORBIDDEN` and application-scoped entropy). Only the base64 ciphertext (`botTokenProtected: { scheme: "windows-dpapi", ciphertext }`) is written to `telegram-bridge.json`; no plaintext token is persisted.
  - **macOS**: User login Keychain (`kSecClassGenericPassword`, service `ai.neuralnomads.codenomad.telegram`, per-write unique account key). Only the `(service, account)` reference (`botTokenProtected: { scheme: "macos-keychain", service, account }`) is written to `telegram-bridge.json`. Headless sessions or locked keychains return an explicit unlock error (`OSStatus -25308`) until the login keychain is unlocked, and unsigned ad-hoc rebuilds may prompt for Keychain access.
  - **Linux / other Unix**: Standalone `server-rs` does not bundle a D-Bus/Secret Service client and supports headless servers without a desktop keyring. On Linux, the token stays in the owner-only `0600` file inside the `0700` private data directory; rely on filesystem permissions and disk encryption, and protect backups as credentials.
  - **Migration and fail-closed recovery**: On Windows and macOS, loading a legacy `telegram-bridge.json` with a plaintext `botToken` validates the token, protects it through the OS store, and atomically rewrites the file without `botToken` while preserving paired chats, bindings, default chat, and poll offset. If protection or decryption fails (or if a file carries a foreign OS scheme), `server-rs` returns an explicit `503` error without falling back to plaintext and without modifying or losing the file on disk. A locked protected store surfaces its error in `GET /api/telegram/status`, blocks polling and non-token mutations, retries unlocking on refresh, and allows explicit recovery via token replacement or `DELETE /api/telegram/config`.
- The client sends the entered bot token to its server, which verifies it via `getMe` before persistence and sanitizes transport and API error descriptions. Status responses expose only `maskedToken` (`<bot_id>:***`), `botId`, and `botUsername` for bot identification.
- HTTP administration routes (`/api/telegram/*` in `packages/server-rs/src/telegram/routes.rs`) serve the host and paired devices, and carry `Cache-Control: no-store` across local, preview-host, and remote middlewares (`auth_types::is_telegram_path`):
  - `GET /api/telegram/status`: current configuration mask, runtime state, `botTopicsEnabled`, paired chats, active pairing preview (`expiresAt`, `remainingAttempts`), and thread bindings (including `topicName`).
  - `PUT /api/telegram/config`: validates and verifies a new `botToken` (recording `BotFullInfo.has_topics_enabled`), toggles `enabled` / `autoMirrorNewThreads` (default `false` on new configs so only explicitly bound threads mirror unless global auto-mirror is enabled), or sets/clears `defaultChatId`. Switching to a different `botId` clears existing paired chats, bindings, and `defaultChatId` so the new bot must pair freshly.
  - `DELETE /api/telegram/config`: wipes the stored token, disables the bridge, revokes all active Telegram chat principals, and clears pairings and bindings.
  - `POST /api/telegram/pairing` / `DELETE /api/telegram/pairing`: creates (returns the plaintext `CN-XXXXX-XXXXX` code once; stores only its SHA-256 hash, 10-minute TTL, and 10-attempt budget) or cancels the one-time pairing challenge.
  - `DELETE /api/telegram/chats/{chatId}`: unpairs a chat, revokes its `Principal` immediately, and clears its thread bindings and lookup rings.
  - `PUT /api/telegram/bindings/{threadId}` / `DELETE /api/telegram/bindings/{threadId}`: bind or unbind a Direct thread. For a paired `chatId`, omit `messageThreadId` and `createTopic` for the root. Choose either `messageThreadId` for an existing topic or `createTopic: true` to [create and bind a topic](#did-the-topic-bind-to-the-intended-thread).
  - `POST /api/telegram/test`: send a connectivity message to the explicit binding for `threadId`. Omitting `threadId` tests the selected or default paired chat at its root.
- Cross-bridge isolation (`packages/server-rs/src/direct/bridge_common.rs`): human replies originating from any external bridge (`telegram:`, `discord:`, `slack:`) are never mirrored out to another external bridge. Inbound Telegram explicit replies (`reply_to_message`) require matching `(chat_id, message_thread_id, telegram_message_id)` so cross-topic replies fail closed without leaking prompts across threads.
- `crates/codenomad-client/src/telegram.rs` provides the typed cross-platform client contract (desktop, mobile, `wasm32`).
- State mutations emit a minimal `telegram.statusUpdated` SSE event (`configured`, `enabled`, `running`, `pairedCount`), routed through `WorkspaceEvent::TelegramStatusUpdated` and `PreferencesWatch::take_telegram_status_updated` to refresh the UI live. For a saved server selected in Settings, which sends the window no events, a Telegram, Discord or Slack card rechecks every three seconds while its pairing code is active (`poll_bridges` in `packages/rune-app/src/settings/remote/poll.rs`).
- **Settings → Chat → Telegram** opens automatically when configured or enabled. The [card](../packages/rune-app/src/settings/remote/telegram/view.rs) stays hidden when status returns `404` or `403`. The [save handler](../packages/rune-app/src/settings/remote/bridge/sync.rs) clears the token field after a successful token update. The [form test](../packages/rune-app/src/settings/remote/tests/telegram.rs) checks the submitted value and the empty field after confirmation.
- Any connected client can issue or cancel a pairing code ([chats_view.rs](../packages/rune-app/src/settings/remote/telegram/chats_view.rs)), link Direct threads to dedicated private Telegram topics and send test messages ([threads_view.rs](../packages/rune-app/src/settings/remote/telegram/threads_view.rs)), and manage optional controls (enable/pause, auto-mirror, default chat, paired chats, replace token, remove bot) inside **Advanced**. Removing the bot or unpairing a chat requires confirmation.

## Did the topic bind to the intended thread?

In the [simulated Bot API tests](../packages/server-rs/src/telegram/topics_tests.rs),
one private chat hosts a root conversation and two named topics. Check three
results separately:

1. **Telegram created the topic.** The [route](../packages/server-rs/src/telegram/routes.rs)
   captures the configuration epoch before contacting Telegram. If private
   topics are disabled, it enables topics and the sidebar via `setMySettings`.
   `createForumTopic` uses the requested name, falling back to the Direct
   label, title or `CodeNomad`. A successful call supplies the topic ID.
2. **CodeNomad saved the destination.** Check `GET /api/telegram/status`
   for the Direct `threadId` and its exact `(chatId, messageThreadId)`.
   [Saving the binding](../packages/server-rs/src/telegram/store/mirror.rs)
   requires the same configuration epoch and a still-paired chat. In the
   stale-epoch test, removing the bot invalidates both the topic setting
   update and the binding. If the response was lost, check status and the
   remote topic before retrying creation: a second call can create another topic.
   With a known topic ID, the private link is `https://t.me/<bot_username>/<message_thread_id>`.
3. **Telegram accepted the test message.** With the bridge enabled,
   pass `threadId` to the test route and compare the returned chat and topic
   IDs with the binding. If [target lookup](../packages/server-rs/src/telegram/store/mod.rs)
   fails, the route returns 404 for an unbound thread and 400 for a conflicting `chatId`.
   For the return path, check [how replies select a thread](#why-did-the-bot-ask-for-a-direct-reply).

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

### Which update will the next poll request?

Compare two cases in the [bridge tests](../packages/server-rs/src/telegram/bridge_tests.rs).
`update_id` controls the polling offset. For a text reply, the chat and
message IDs identify the reply within its Direct thread.

**The same reply arrives twice.** Updates 12 and 13 both carry message
501 from chat 4242, replying to the same mirrored question. The
[worker](../packages/server-rs/src/telegram/worker.rs) uses
`tg_msg_4242_501` for both. The simulated OpenCode service receives one
prompt for “Ship it” with `visa:V-43@v1`. Including the earlier button
choice, the count stays at two after the [fake Bot API](../packages/server-rs/src/telegram/tests.rs)
observes an offset past 13. For a lost prompt response, follow
[Direct delivery reconciliation](DIRECT_CHANNEL.md#did-the-reply-reach-the-session).

**The host stops during delivery.** In the shutdown fixture:

1. The worker ignores a bot message in update 39. After the handler
   returns, the [store](../packages/server-rs/src/telegram/store/mirror.rs)
   records 39 and the next `getUpdates` requests offset 40.
2. Update 40 carries message 700. Stop the worker while the session
   environment PUT is blocked, then release the PUT. The chat loses
   authorization and [delivery](../packages/server-rs/src/direct/delivery.rs)
   stops before the prompt POST.
3. Check both sides. The last observed HTTP offset is 40. Reopening
   `TelegramState` from the fixture's data directory still yields
   `last_update_id = 39`, so polling resumes at 40.

`advance_update_offset` skips stale configuration epochs, shutdown and
IDs at or below the saved value. For delivery success, inspect the Direct
message's `delivery.status`: even an ignored update can advance polling.

## One-time pairing and sender authorization

- Pairing requires redeeming an active one-time code via `/pair <CODE>` or `/start <CODE>` from a human Telegram account (`from.is_bot == false`). Code comparison is constant-time against the stored SHA-256 digest and consumes the code atomically on match. Invalid or unsolicited codes receive no reply.
- Every paired chat records `pairedByUserId` (the canonical Telegram user ID who redeemed the pairing code). Inbound messages and inline button callbacks are admitted only when the bridge is enabled, the chat is paired, and `from.id == pairedByUserId`.
- Each paired chat owns a dedicated revocable `Principal`. Unpairing a chat, disabling the bridge, rotating or deleting the bot token, or shutting down the server cancels its `Principal` immediately so any in-flight OpenCode delivery aborts before `POST /prompt`.

### Why is the code active but the copy button gone?

In the [pairing test](../packages/rune-app/src/settings/remote/tests/telegram.rs),
choose **Create pairing code**. The POST returns the command's code and
expiry. A later status read can supply the expiry and remaining attempts
only. Follow `telegram_pairing_code_create_cancel_and_sse_refresh` through
these two updates:

1. Another request replaces the challenge. The test simulates the
   [Preferences invalidation](../packages/rune-app/src/settings/preferences/sync.rs)
   from `telegram.statusUpdated`. On the next status read,
   [`apply_status`](../packages/rune-app/src/settings/remote/bridge/sync.rs)
   sees a different `expiresAt` and drops the local code. The
   [card](../packages/rune-app/src/settings/remote/telegram/chats_view.rs)
   shows **Remaining attempts** instead of the copyable `/pair` command.
2. The user redeems the new code. The next status contains the paired chat
   and no active challenge. The card offers to unpair that chat.

## Native Settings UI (`Settings -> Chat -> Telegram`)

The disclosure renders a compact status badge (`Ready`, `Error`, `Paused`, `Connecting`, or `Connected`) even while collapsed so broken or paused bridges remain visible. Inside the disclosure, setup follows three steps:

1. **Bot**: Unconfigured hosts show **Open BotFather** (`https://t.me/BotFather`) and the masked **Bot token** form directly, with terse BotFather instructions behind the `i` button.
2. **Pair**: Generates a one-time pairing code with a scannable QR code, **Open in Telegram** (`https://t.me/<bot_username>?start=<CODE>`), **Copy link**, and **Copy command** (`/pair <CODE>`).
3. **Linked Direct threads**: Choose an unbound thread and select **Link thread**. Private chats default to **Create dedicated Telegram topic**. Bound rows offer **Send test** and **Unlink**, plus **Open topic** for a private topic with a valid bot username.

Optional controls (**Enable Telegram bridge**, **Auto-mirror new Direct threads**, **Default chat**, paired chat management, **Replace token**, and **Remove bot**) live inside the collapsed **Advanced** disclosure.

### Which chat receives a linked thread?

Compare two cases in the [Settings fixtures](../packages/rune-app/src/settings/remote/tests/telegram.rs).
When `GET /api/direct/threads` fails, `GET /api/telegram/status` can still
supply existing bindings. The test button for `dth_bound_1` remains available.
Once the list loads, `dth_dup_a` and `dth_dup_b` share the title `Shared Title`.
The [picker](../packages/rune-app/src/settings/remote/telegram/threads_view.rs)
appends the ID to duplicate names. **Link thread** sends the selected ID in
the binding URL. On refresh, [selection](../packages/rune-app/src/settings/remote/bridge/sync.rs)
stays with that ID while it remains listed and unbound, otherwise it moves
to the first available thread.

| Action | How the destination is chosen |
|---|---|
| **Link thread** | Use the default chat if still paired, otherwise the first paired chat. In the private-topic fixture, the PUT for `dth_orion_1` carries `chatId: 99001` and `createTopic: true`. |
| **Send test** on a bound row | The POST supplies `threadId`. The [server resolves the binding](#did-the-topic-bind-to-the-intended-thread), which in this fixture points to chat `99001`, topic `101`. |
| **Send test** for automatic mirroring | With no bindings, automatic mirroring enabled and a default chat set, this action targets the default chat root. |

After **Unlink**, the thread becomes eligible for selection again. A missing
picker can mean every listed thread already has a binding. Check the thread
list and the paired chats before creating another pairing code.

## Why did the bot ask for a direct reply?

Pairing identifies the sender. Choosing the destination also requires a
Direct thread. Compare these cases in the [simulated bridge](../packages/server-rs/src/telegram/bridge_tests.rs):

1. **Unknown reply.** Only one thread has been mirrored. Message `800`
   replies to unknown message `99999`. The [router](../packages/server-rs/src/telegram/routing.rs)
   returns `Ambiguous`. Even a single candidate cannot replace an explicit
   reply target. A reply to the forum topic root itself can use topic routing.
2. **Thread moved to topic 42.** Message `801` is plain text at the chat
   root. The old mirror still points to the thread, but the
   [worker](../packages/server-rs/src/telegram/worker.rs) checks where active
   threads would send a message now. The thread points to topic 42, so the
   root message also gets a request for a direct reply.
3. **Two dedicated topics.** In the separate two-thread test, both threads
   initially share the chat root. Message `600` there is ambiguous. Bind A
   to topic 10 and B to topic 20. Message `601` in topic 20 reaches
   `ses_tg_route_b`.

If the bot instead reports “Could not deliver reply”, follow message `602`.
The test unpairs the chat while `PUT /environment` is pending. The
[delivery](../packages/server-rs/src/direct/delivery.rs) stops before the
prompt POST. Only the earlier message to B reached OpenCode.

## Bidirectional mirroring and fail-closed routing

- **Outbound (Direct -> Telegram)**: [Direct routes](../packages/server-rs/src/direct/routes.rs) notify Telegram asynchronously for new agent publications and delivered human replies originating outside the external bridges. Both the route for human replies and the [worker](../packages/server-rs/src/telegram/worker.rs) check the [external device prefixes](../packages/server-rs/src/direct/bridge_common.rs) to prevent echoes and forwarding between messengers. The worker mirrors sequentially to the explicit binding or, with `autoMirrorNewThreads` enabled, the default paired chat. It truncates plain text to 4000 UTF-16 code units and adds inline buttons (`c:<random_token>`, <= 64 bytes) for `question` / `decision` choices.
- **Inbound (Telegram -> Direct -> OpenCode)**:
  - Inline choice taps (`callback_query`) verify the chat binding of the callback token and submit through `direct::submit_user_reply` with deterministic `clientMessageId = tg_choice_<token>`, preserving `inReplyTo`, `choiceId`, and `sourceRef`. Replayed taps deduplicate cleanly; once delivered, the inline keyboard is cleared.
  - Swipe-replies (`reply_to_message`) resolve the mirrored Telegram message to its canonical Direct `threadId` (and agent `inReplyTo` + `sourceRef`) with deterministic `clientMessageId = tg_msg_<chatId>_<messageId>`.
  - Plain text without `reply_to_message` routes only when `(chatId, messageThreadId)` maps uniquely to one Direct thread (dedicated forum topic binding or sole mirrored thread). Ambiguous chats fail closed and ask the user to reply directly to a specific message.
  - Replies go through `direct::submit_user_reply` and `direct::delivery::deliver_reply` as [user messages](DIRECT_CHANNEL.md#idempotency-delivery-and-authority-boundaries) (`session_cleanup`, `worktrees::fence`, `exact_root_supported`, `DirectoryProof`, `ensure_delivery_live`, and `delivery: "steer"` framing). [Question cards](DIRECT_CHANNEL.md#answering-a-native-question) answer the native Form. Permissions and other Forms stay in the dock.
- Production transport targets `https://api.telegram.org` with redirects disabled, explicit timeouts, and a 1 MiB response ceiling. Tests inject a local loopback fake Bot API server (`#[cfg(test)]`) with synthetic credentials only.
