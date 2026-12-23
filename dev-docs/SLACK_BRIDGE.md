# Native Slack Bridge

The native Slack bridge mirrors [Direct channel](DIRECT_CHANNEL.md) threads bidirectionally with paired Slack direct messages (`im`) through a single centralized Socket Mode and Web API adapter in `packages/server-rs/src/slack/`. No public webhook endpoint or exposed port is required.

## Storage, secrets and host-only administration

- The [store](../packages/server-rs/src/slack/store/mod.rs) writes `<data>/slack-bridge.json` atomically through [private file I/O](../packages/server-rs/src/fs_util/private_io.rs). The 512 KiB limit includes the lookup tables for mirrored messages and Block Kit action tokens. Compaction discards the oldest records first.
- Both Slack credentials are protected by the operating system through the shared [Direct bridge credential store](../packages/server-rs/src/direct/secret.rs) via dedicated scopes in [secret.rs](../packages/server-rs/src/slack/secret.rs):
  - Bot User OAuth Token (`xoxb-...`, scope `SLACK_BOT_TOKEN_SCOPE`)
  - App-Level Socket Mode Token (`xapp-...`, `connections:write`, scope `SLACK_APP_TOKEN_SCOPE`)
  - **Windows**: Current-User DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`) with distinct per-token application entropy. Only base64 ciphertexts (`botTokenProtected`, `appTokenProtected`) are written to `slack-bridge.json`.
  - **macOS**: User login Keychain (`kSecClassGenericPassword`, service `ai.neuralnomads.codenomad.slack`, distinct account prefixes `bot-token:` and `app-token:`). Only `(service, account)` references are written to `slack-bridge.json`.
  - **Linux / other Unix**: Owner-only (`0600`) storage in `slack-bridge.json`.
  - **Locked-store recovery**: If either credential cannot be unlocked at load time, the bridge fails closed without clearing stored configuration (`GET /api/slack/status` reports `configured: true`, `running: false`, masked tokens, and the unlock detail in `lastError`; mutations other than replacing the locked credential(s) or deleting configuration return `503`) and retries automatically on subsequent accesses.
- Every `/api/slack/*` route is mounted strictly on the local loopback listener, marked host-only in [remote_admin.rs](../packages/server-rs/src/auth/remote_admin.rs), excluded from the remote catalog and paired-server admin routes, refused when `x-codenomad-server-request` is present, and served with `Cache-Control: no-store`.
- Saving tokens verifies `botToken` via `auth.test` and `appToken` via `apps.connections.open` before persisting. `SlackStatus` exposes `configured`, `enabled`, `running`, `teamId`, `teamName`, `botUserId`, `botId`, `maskedBotToken`, `maskedAppToken`, `autoMirrorNewThreads`, `defaultChannelId`, `activePairing`, `pairedChannels`, `bindings`, `lastError`, and `lastEventAt`; raw tokens are never returned and are scrubbed from error summaries.
- State mutations emit a minimal `slack.statusUpdated` SSE event (`configured`, `enabled`, `running`, `pairedCount`), routed through `WorkspaceEvent::SlackStatusUpdated` and `PreferencesWatch::take_slack_status_updated`.

## One-time pairing, authorization and revocation

- `POST /api/slack/pairing` mints a single-use code (`CN-XXXXX-XXXXX`, 10-minute TTL, 10-attempt cap) and persists only its per-challenge 16-byte random salt and salted SHA-256 hash. `GET /api/slack/status` returns only `{ expiresAt, remainingAttempts }`.
- Sending `pair <CODE>`, `/pair <CODE>`, or the code alone in a direct message (`channel_type == "im"`) with the Slack app consumes the challenge atomically and pairs `(channelId, pairedByUserId)` together with the verified workspace `teamId`.
- Every inbound `events_api` DM message and `interactive` `block_actions` payload requires matching workspace `teamId` (when both event and configured IDs are present), a paired `channelId`, and `userId == pairedByUserId`. Bot messages, message subtypes, and malformed `thread_ts` payloads are ignored.
- Each paired DM owns a revocable `Principal` linked to server shutdown. Unpairing a DM, disabling the bridge, rotating credentials, deleting config, or shutting down cancels the principal immediately so in-flight Direct reply deliveries abort before `POST /prompt`.

## Outbound mirroring, Slack threads and fail-closed routing

- Outbound mirroring runs sequentially via `SlackState::notify_direct_message` from `direct/routes.rs`, suppressing echoes and cross-bridge fan-out whenever `is_external_bridge_device(message.device_id)` is true.
- Agent questions and decisions with `choices` render Block Kit `actions` buttons carrying random 16-byte tokens (`action_id: "c:<token>"`, `value: "<token>"`). Clicking a button validates `(channelId, threadTs)` against the stored token, delivers once with `clientMessageId = "sl_choice_<token>"`, and strips the `actions` block via `chat.update`.
- `PUT /api/slack/bindings/{threadId}` binds a Direct thread to a paired DM or a dedicated Slack thread (`createThread: true` posts a root header message and binds its `ts`; or `threadTs` binds an existing thread).
- Inbound routing in [routing.rs](../packages/server-rs/src/slack/routing.rs) fails closed:
  - Replies inside a Slack thread (`thread_ts`) route strictly to a dedicated `(channelId, threadTs)` binding or mirrored message in that thread (including replies directly under an auto-mirrored root message, preserving `inReplyTo` and `sourceRef`).
  - Plain DM messages without `thread_ts` route only when `(channelId, None)` maps uniquely to one active Direct thread; otherwise the bot asks the user to reply inside the agent's Slack thread without prompting any session.

## Socket Mode transport and client contract

- [socket.rs](../packages/server-rs/src/slack/socket.rs) connects outbound to the WebSocket URL returned by `apps.connections.open` via `tokio-tungstenite` with a 1 MiB frame/message cap.
- [worker/mod.rs](../packages/server-rs/src/slack/worker/mod.rs) acknowledges every valid `envelope_id` immediately before forwarding events to the sequential inbound worker, reconnects cleanly on Slack `disconnect` (`refresh_requested`), backs off on transient failures, and halts until config changes on unauthorized app tokens.
- [crates/codenomad-client/src/slack.rs](../crates/codenomad-client/src/slack.rs) exposes the typed `/api/slack/*` client shared across desktop, mobile, and WebAssembly targets.
- `packages/rune-app/src/settings/remote/slack.rs` (and `slack/{sync,view,channels_view,threads_view}.rs`) renders the host-only **Settings → Remote Access → Slack** disclosure (dual-token setup and partial rotation, Socket Mode pairing command copy, dedicated Slack thread linking, per-destination test receipt reconciled on `slack.statusUpdated` SSE, and collapsed **Advanced** controls).
