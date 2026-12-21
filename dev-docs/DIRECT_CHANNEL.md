# Direct Channel (`Fil direct`)

Direct threads provide a short, human-facing messaging layer above raw session transcripts and Mission trees, with round-trip delivery back to the owning OpenCode session.

## Ownership and identity

- Every thread (`dth_<hex>`) is persisted atomically under `<data>/direct-threads.json` (`packages/server-rs/src/direct/store.rs`) with owner-only permissions (`fs_util::private_io`) and bounded capacity (128 threads, 200 messages per thread, 4 MiB store ceiling with automatic byte-budget compaction preserving headroom for delivery and read updates).
- Every thread binds server-side to an immutable canonical `target.sessionId` and its resolved workspace directory (`worktrees::ownership::resolve_session_directory`), plus optional `missionId` display metadata. Display `title` and `label` fields never control routing or authorization.
- Schedule carrier sessions (`opencode_wire::is_carrier_session`) and unowned locations are refused.
- Agents act only through the loopback automation bridge (`direct-probe`, `direct-publish`, `direct-read` in `packages/server-rs/src/automation/mod.rs`), passing OpenCode's `ctx.sessionID` via `tools.codenomad.direct` (`packages/opencode-plugins/src/opencode/direct/desktop-plugin.ts`). An agent can publish to or read only threads bound to its own canonical `sessionID`. When the CodeNomad backend is unreachable, the tool fails cleanly without blocking OpenCode or Missions autonomy.

## User HTTP and SSE contract

Authenticated local callers and paired remote clients (`auth_types::in_catalog`) consume:

- `GET /api/direct/threads`: returns thread summaries sorted by `needsReply`, unread state, and `updatedAt`.
- `GET /api/direct/threads/{id}`: returns the thread and its bounded messages.
- `POST /api/direct/threads/{id}/replies`: records and delivers a human reply (`clientMessageId`, `text`, optional `inReplyTo`, `choiceId`, `sourceRef`).
- `POST /api/direct/threads/{id}/read`: advances `lastReadMessageId` monotonically and recomputes `unreadCount`.

All `/api/direct/*` responses carry `Cache-Control: no-store`. Mutations publish `direct.threadUpdated` on `/api/events`. `crates/codenomad-client/src/direct.rs` provides the typed client contract shared across desktop, mobile, and `wasm32`.

## Idempotency, delivery, and authority boundaries

- Agent `publish` accepts an optional `clientMessageId` and deduplicates retries within the thread.
- Human replies require `clientMessageId`. The server serializes concurrent retries per `(threadId, clientMessageId)`, holds the owned lock inside the detached delivery task so mid-flight disconnects cannot overlap retries, and persists the reply as `Pending` with one ascending OpenCode `msg_...` ID before dispatching upstream.
- Before retrying a previous unconfirmed attempt, `packages/server-rs/src/direct/delivery.rs` pins one daemon endpoint and inspects `GET /api/session/{sessionId}/message/{messageId}`: if the persisted `opencodeMessageId` is confirmed present (`type: "user"`), the reply settles as `Delivered` without a second `POST /api/session/{sessionId}/prompt`; it re-sends once with the same ID only on OpenCode's structured `MessageNotFoundError` matching `(sessionID, messageID)`, and fails closed on unmarked 404 or transport errors.
- Before `POST /api/session/{sessionId}/prompt` (`delivery: "steer"`, separate from CodeNomad's composer prompt queue), `delivery.rs` synchronizes the profile environment (`PUT /api/session/{sessionId}/environment`, fail-closed), refreshes Supervised session permissions when needed (`sessions::permission_mode::refresh_before_send_with_budget`), and re-verifies caller principal liveness and endpoint identity. Each prompt carries explicit framing stating that a direct-thread message does not grant permission approval, answer a native form, or record a Wayfinder human gate.
- Agent messages and human replies accept a typed `sourceRef` (`kind`, `id`, optional `version`) so downstream approval workflows can reference exact artifact versions without conflating conversational replies with formal approvals.
