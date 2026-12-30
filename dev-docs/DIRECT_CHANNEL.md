# Direct Channel (`Fil direct`)

Direct threads provide a short, human-facing messaging layer above raw session transcripts and Mission trees, with round-trip delivery back to the owning OpenCode session.

| Guide | Contents |
| --- | --- |
| [DIRECT_CHANNEL_VOICE_UI.md](DIRECT_CHANNEL_VOICE_UI.md) | Thread voice playback/recording, live voice calls, and Rune shell UI |

## Ownership and identity

- Every thread (`dth_<hex>`) is persisted atomically under `<data>/direct-threads.json` (`packages/server-rs/src/direct/store.rs`) with owner-only permissions (`fs_util::private_io`) and bounded capacity (128 threads, 200 messages per thread, 4 MiB store ceiling with automatic byte-budget compaction preserving headroom for delivery and read updates).
- `target.sessionId` fixes the destination. A new agent publication updates
  `target.directory` in the [store](../packages/server-rs/src/direct/store.rs).
  Delivery reads the session's current location and uses
  [`resolve_session_target`](../packages/server-rs/src/worktrees/ownership/session.rs)
  to find the canonical directory, checkout root and owning workspace when that project is open; when no open project owns the folder, ownership resolves directly from the existing folder and its checkout root within the server's authorized root (`App::scope`) without registering a workspace. A conversation on a network share still needs its project open when the authorized root is unrestricted. `missionId`, `title`
  and `label` are display metadata.
- Schedule carrier sessions (`opencode_wire::is_carrier_session`) and unowned locations are refused.
- Agents act through [`tools.codenomad.direct`](#the-agent-tool). An agent can publish to or read only threads bound to its own canonical `sessionID`. A probe attaches to a running OpenCode and never starts one. When the CodeNomad backend is unreachable, the tool fails cleanly without blocking OpenCode or Missions autonomy.

## The agent tool

The server gives `tools.codenomad.direct` over `client-mcp`, on the [link it shares with memory](AGENT_MEMORY.md#native-tool), with the definition in [`tool.json`](../packages/server-rs/src/direct/tool.json). [`direct/tool.rs`](../packages/server-rs/src/direct/tool.rs) checks the input and calls the `bridge` (`direct-publish`, `direct-read`); a publication first checks that this server takes the conversation. A call OpenCode cancels before the message is written writes nothing. A result stays within 512 KiB: a longer read is refused, and a publication answers without the thread's earlier messages. No setting turns Direct off.

## Why is a conversation missing from Direct?

Open **Direct** and select **All**. The inbox lists threads on the active
backend. A session gets its first thread when the agent publishes a Direct
message or asks a [native question](#answering-a-native-question). The [publish route](../packages/server-rs/src/direct/routes.rs)
saves each new message, emits `direct.threadUpdated`, then notifies Web Push and the
[optional Telegram bridge](TELEGRAM_BRIDGE.md).

Follow `ses_orion_a` and `ses_orion_b` in the
[routing fixture](../packages/server-rs/src/direct/tests.rs). Both publish
under the label `Orion`. They get different thread IDs. Without a `threadId`,
[`publish_agent_message`](../packages/server-rs/src/direct/store.rs) reuses
the thread for the same session, so B's second message goes to B. If B
explicitly supplies A's thread ID, the server refuses the publication.
Replying to A sends one prompt to `ses_orion_a`.

If a thread appears only under **All**, check its summary in
`GET /api/direct/threads`. The [inbox](../packages/rune-app/src/shell/direct/view.rs)
filters on `needsReply` alone.

| Field | What changes it |
|---|---|
| `unreadCount` | Counts agent messages after `lastReadMessageId`. A read receipt advances this position. Saving a new user reply moves it to that reply, even while delivery is pending. A settled question form never counts. |
| `needsReply` | The latest [question or decision](../packages/server-rs/src/direct/model.rs) in the retained messages keeps the thread in **Needs reply** until a subsequent user reply has status `delivered`. A pending question form keeps it there until the form itself is settled. |

An unread status update alone appears only under **All**. A question can
still need a reply after the unread count drops to zero. In the
[lost-response case](#did-the-reply-reach-the-session), the question stays
in **Needs reply** until the retry confirms delivery.

## User HTTP and SSE contract

Authenticated local callers and paired remote clients (`auth_types::paired_server_path`) consume:

- `GET /api/direct/threads`: returns thread summaries sorted by `needsReply`, unread state, and `updatedAt`.
- `GET /api/direct/threads/{id}`: returns the thread and its bounded messages.
- `POST /api/direct/threads/{id}/replies`: records and delivers a human reply (`clientMessageId`, `text`, optional [`files`](#files-in-a-reply), `inReplyTo`, `choiceId`, `sourceRef`).
- `POST /api/direct/threads/{id}/forms/{formId}/reply` (`{ "answer": { … } }`) and `DELETE /api/direct/threads/{id}/forms/{formId}`: answer or dismiss a [native question](#answering-a-native-question). HTTP 409 means it was already settled.
- `POST /api/direct/threads/{id}/read`: advances `lastReadMessageId` monotonically and recomputes `unreadCount`.

All `/api/direct/*` responses carry `Cache-Control: no-store`. Mutations publish `direct.threadUpdated` on `/api/events`. `crates/codenomad-client/src/direct.rs` provides the typed client contract shared across desktop, mobile, and `wasm32`.

## Idempotency, delivery, and authority boundaries

- Agent `publish` accepts an optional `clientMessageId` and deduplicates retries within the thread.
- Human replies require `clientMessageId`. Reuse it for retries of the same
  reply. The [route](../packages/server-rs/src/direct/routes.rs) serializes
  requests by `(threadId, clientMessageId)`. Its detached task holds the lock
  through delivery and settlement even if the caller disconnects.
- Direct replies use `delivery: "steer"` outside the [composer queue](PROMPT_DELIVERY.md).
  After a fresh prompt POST succeeds, [`deliver_reply`](../packages/server-rs/src/direct/delivery.rs)
  sends a best-effort empty `POST /api/session/{sessionId}/background` under the same guards
  (with `x-opencode-directory` and a 2 s timeout, never failing delivery) so compatible foreground
  tools move to the background without cancellation or replay. `format_session_prompt` asks the
  agent to reply in Direct first before continuing (adding the read-aloud note when `spoken=true`).
  They count like the user's messages in the conversation. Native permission
  requests and Forms are still answered in their own controls.
- Agent messages and human replies accept a typed `sourceRef` (`kind`, `id`, optional `version`) so downstream approval workflows can reference exact artifact versions without conflating conversational replies with formal approvals.

### Did the reply reach the session?

Check `message.delivery.status` even on HTTP 200. In the
[reconnect fixture](../packages/server-rs/src/direct/tests.rs), the simulated
service records the prompt for `clientMessageId: "drop-after-save"` before
the delivery request fails. The reply returns `failed`
and the question still needs an answer. Retrying resolves it with one native
prompt POST across both requests.

[`prepare_user_reply`](../packages/server-rs/src/direct/store.rs) persists a
pending reply with a stable `opencodeMessageId` before dispatch. While the
reply remains in the thread, the same client ID retrieves that stored reply
only when `(text, files, inReplyTo, choiceId, sourceRef)` match; reusing an existing
client ID for a different reply payload returns HTTP `409 Conflict`.
An already delivered reply returns immediately. After a recorded attempt,
[`deliver_reply`](../packages/server-rs/src/direct/delivery.rs) checks
`GET /api/session/{sessionId}/message/{messageId}` on the pinned endpoint:

| Evidence | Decision |
|---|---|
| Matching user message ID and matching `sessionID` if supplied | Mark delivered and return `deduplicated: true`. |
| 404 with `MessageNotFoundError` matching both IDs | Run the send checks again and reuse the OpenCode ID. |
| Generic 404, malformed success or transport failure | Keep delivery failed and skip the POST. |

Before the send, delivery waits for OpenCode to list this server's tools on the
session's folder, at most five seconds
([agent tools](AGENT_MEMORY.md#native-tool)), so the turn starts with
`tools.codenomad.*`; the reply is then sent and marked `delivered` either way.
Telegram, Discord and Slack each handle their inbound messages in order, so the
next message of the same bridge waits behind this one.

For a fresh attempt, [`deliver_reply`](../packages/server-rs/src/direct/delivery.rs)
acquires the same session-cleanup (`app.session_cleanup.enter_mutation`) and
worktree/session mutation (`worktrees::fence::admit`) guards as the OpenCode
proxy, re-verifying the caller, endpoint, directory, checkout identity and
session target under those guards before writing the
[session environment](SESSION_ENVIRONMENT.md) and refreshing Supervised
permissions if needed, and again before recording the attempt and sending
`POST /api/session/{sessionId}/prompt`. Both guards stay held through the
upstream prompt POST so concurrent blank-session cleanup, worktree deletion
or session moves cannot race with delivery; opening or closing the project's
workspace record mid-delivery keeps delivery alive and sends once. In the
fixture, moving the session outside the authorized root after the environment
PUT stops that POST.

## Files in a reply

A reply holds text, files or both:

```json
{ "clientMessageId": "…", "text": "", "files": [{ "name": "clipboard.png", "uri": "data:image/png;base64,…" }] }
```

`files` is the composer's [prompt field](../crates/codenomad-client/src/prompt.rs),
sent on unchanged to `POST /api/session/{sessionId}/prompt`. Any type is
accepted, under the composer's [attachment limits](PROMPT_DELIVERY.md#which-attachment-limit-applies):
ten files, 20 MiB of decoded bytes, a 32 MiB request. Names and types hold up to
255 characters. The server advertises `direct-attachments` in `/api/meta`; an
app offers files only to a server that lists it
([`ATTACHMENTS_CAPABILITY`](../crates/codenomad-client/src/direct.rs)). A server
without it refuses a reply that carries `files`.

The thread keeps `name`, `mime`, `size` and `sha256` per file. Contents live in
memory for one request, and a **retry sends them again**: an app that no longer
holds them cannot retry, and a retry with other or no files returns
`409 Conflict`. The reply stays `failed` until the same files come back.

`sha256` and `size` describe the bytes as sent. OpenCode stores other files
unchanged and may re-encode an image (by default above 2000 px or 5 MiB of
base64, and for an opaque PNG above 384 KiB of base64 and 256×256 when JPEG is
smaller). The [session attachment](../packages/server-rs/src/sessions/history/attachment.rs)
of message `delivery.opencodeMessageId` at the file's index is addressed by the
digest of the stored bytes.

A reply made of files alone reads as its file names in Telegram, Discord, Slack,
the voice call, the app's card and its inbox preview.

In Rune, [`shell/direct/files.rs`](../packages/rune-app/src/shell/direct/files.rs)
takes files pasted, dropped on the reply field or picked with its paperclip,
under the composer's limits, chips and refusal notices. They belong to their
thread like its text draft, and a reply waits for those still being read. A
thread's files leave its field once the server records the reply carrying them;
files added meanwhile stay. The app keeps them under the reply's
`clientMessageId` until delivery, so a failed message offers **Retry** only
while it holds them. Choices and spoken words are sent without them.

Cards show each file's name and type, and show a sent image as the picture
itself, at most 200 px high with its ratio kept, opening in the viewer
([`shell/direct/images.rs`](../packages/rune-app/src/shell/direct/images.rs),
over its own instance of the transcript's picture cache). The bytes are those the
app still holds from sending, else those of the message OpenCode stored, read
once when its card shows, through the open project serving the thread's directory
(folder or worktree) and matched by message ID, file index and name. OpenCode
answers that read once it has taken the message from its queue. Without the
project or the bytes, the card keeps the file row; opening the thread again
retries. Encoded images are bounded to 48 MiB, other threads' first to go.

## System alerts

[`shell/direct/alerts.rs`](../packages/rune-app/src/shell/direct/alerts.rs)
posts a system alert for a new unread agent message, under this device's
**Direct messages** notification route (System by default), and removes it once
the thread is read, answered or gone, except on Linux, where the
desktop decides how long it stays. The alert names the thread and never
carries the message text. The first whole list read from a server is its
baseline: nothing in it alerts.

- **Source.** Alerts come from the app's own connection, without a relay, so
  Android and iOS post them only while connected. A suspended device gets Web
  Push alone, and a browser with a Direct push subscription posts no second
  alert.
- **One per thread.** On macOS, Android and iOS the identifier comes from the
  server and the thread: a later alert replaces the earlier one, also after a
  restart, and an unread one outlives the app. Only the running app's own alerts
  are removed: an earlier run's stays until tapped or cleared.
- **Tap.** `DirectTap` names the thread and its server (server ID, URL, saved
  profile). The thread opens on that server only: the app waits up to 30 seconds
  for the connection and its server identity, switches to the home or saved
  server if needed, and drops a tap for a forgotten server. Navigating elsewhere
  once the app has settled gives the tap up.

## Answering a native question

OpenCode's question tool creates a native Form and waits for its answer.
[`direct/forms.rs`](../packages/server-rs/src/direct/forms.rs) follows
`form.created`, `form.replied`, `form.cancelled` and `session.deleted` on the
server's own OpenCode connection, with or without an open window, and keeps
one card per Form (`message.form`, deduplicated by `form:<id>`) in the
session's thread. Only session Forms with `metadata.kind == "question"` in an
owned location, up to 128 KiB, become cards. Permissions, provider Forms and
project Forms stay in the [dock](NATIVE_INTERRUPTION_UX.md).

OpenCode owns the state. The server reads the Form back before publishing,
right after publishing, before answering and after a failed send, and rechecks
every pending card when it reconnects. A Form created while the server was
disconnected stays in the dock. An answer goes through the same guards as a
[reply](#did-the-reply-reach-the-session) to
`POST /api/session/{sessionId}/form/{formId}/reply`; it never becomes a prompt,
and a Direct message never settles a Form.

Web Push announces a card like any agent message. Telegram, Discord and Slack
show it as one message, one question at a time, with buttons.
[`direct/form_chat.rs`](../packages/server-rs/src/direct/form_chat.rs) owns this
dialogue and each bridge's `forms.rs` draws it. A typed message answers when it
replies to the question's message, after **Other answer…**, or when the current
question has no options; any other message stays a prompt. Drafts are saved in
`direct-form-drafts.json`, and a step whose next question could not be shown is
taken back: the chat always shows the question being answered. Forms with
conditional, hidden or external fields, or more than 21 options, say to open CodeNomad. Settling the
Form anywhere redraws the message with the answer and without buttons.

What the three bridges write themselves follows the app's saved language
(`ui.settings.locale`, English when unset or unknown), read at each use:
[`direct/bridge_text.rs`](../packages/server-rs/src/direct/bridge_text.rs) serves
the catalogues' `bridges.` messages and the few app messages they reuse, listed
in [`build.rs`](../packages/server-rs/build.rs). A message already sent keeps its
language until it is redrawn.

In Rune, [`shell/direct/forms.rs`](../packages/rune-app/src/shell/direct/forms.rs)
holds the drafts and renders the fields through the dock's
[`form_view`](../packages/rune-app/src/agent/form_view.rs). `FormHost` selects
which drafts a control edits and prefixes element keys, since the dock and
Direct can show the same Form together. A settled card shows the chosen
answers, or its question when the answer is unknown.
