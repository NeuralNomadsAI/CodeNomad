# Direct Channel (`Fil direct`)

Direct threads provide a short, human-facing messaging layer above raw session transcripts and Mission trees, with round-trip delivery back to the owning OpenCode session.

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

## Thread voice

A microphone beside a thread's reply field ([`shell/direct/talk.rs`](../packages/rune-app/src/shell/direct/talk.rs)) takes what the user says to the thread's agent as said and reads the agent's new messages aloud, with no voice model in between. It stands beside the [voice call](#voice-call): only one of the two runs at a time. Starting it also stops dictation, read-aloud and the composer's conversation.

- **Who listens.** The [shared rule](DESKTOP_SPEECH.md#who-listens-and-who-reads-aloud). Here **System** is Android's recorded [recognizer](DESKTOP_SPEECH_DICTATION.md#android-recognizer) (Android 13+) or Windows voice typing. It is applied at the tap when the server's transcription support is already known (or not needed), else once the capabilities are read, and the talk keeps that engine. When nothing can listen, Voice settings open.
- **Listening.** Except with voice typing, one live stream (16 kHz in, 24 kHz out) stays open with echo cancellation. [`listen.rs`](../packages/rune-app/src/shell/direct/listen.rs) cuts it into utterances: adaptive noise floor, 200 ms of voice to start (220 ms while reading), 600 ms of pre-roll, 1.4 s of quiet to end, parts of 45 s. They are transcribed in order, and transcripts without a letter or digit are dropped. Once nobody speaks, nothing is being transcribed and no reply is in flight, the words are sent alone: the field keeps its typed text and its files. When the request fails, the words join the field after what it holds, under the `clientMessageId` they were sent with, so sending them again alone never delivers them twice. A delivery recorded as `failed` stays on its message, with its Retry button.
- **Windows voice typing.** The talk opens no microphone. The tap, in whichever window shows the thread, notes that window and focuses the reply field; Win+H then follows the composer's [voice typing](DESKTOP_SPEECH_DICTATION.md#windows-voice-typing) rule, and only goes to that window while it is in front. After two seconds without it, the talk ends with an error. Ending the talk first calls the shortcut off. Windows types into the field and the user sends with Enter.
- **Reading.** [`sync::poll`](../packages/rune-app/src/shell/direct/sync.rs) applies completed thread fetches and reply deliveries before `talk::poll`. In that poll, [`Reading::advance`](../packages/rune-app/src/shell/direct/read.rs) can play buffered audio or request [synthesis](DESKTOP_SPEECH.md#who-listens-and-who-reads-aloud) for a new message. It strips Markdown, includes choice labels and splits the text into pieces of about 300 characters. Live playback starts with 400 ms of audio or the end of the piece, whichever comes first. The separate player waits for the whole piece. With no output, voice typing skips synthesis. A synthesis failure keeps the audio received and drops the remaining pieces of that message.
- **Interruptions.** Speech pauses live playback. A transcript containing a letter or digit skips the rest of the message. Otherwise playback resumes at the [estimated pause position](../packages/rune-app/src/shell/direct/talk_tests.rs) in the buffered audio. Speech, transcription, unsent words and pending reply delivery all delay the start or resumption of playback.
- **Reading with voice typing.** Pieces go to the player. CodeNomad cannot close Win+H before reading, so voice typing may type what a loudspeaker says into the field; no piece starts while the field holds unsent text.
- **Spoken replies.** While the microphone is on, replies are posted with `?spoken=true`: the prompt's one-line header asks for a short answer to be read aloud. Older servers ignore the query.
- **End.** A second tap, leaving the thread, closing Direct, a backend change, a device failure or another voice feature. Words transcribed and not sent stay in their thread's draft (a backend change clears drafts). A delivery takes out its own text only, also when the talk wrote words beside it. `Escape` first drops the words not sent yet, then stops the reading. On touch devices, thread voice, Direct calls and composer dictation leave the prompt unfocused until the user taps it.

## Voice call

A call covers the whole channel and, on a server that reports `directCallConversations` in the speech capabilities, any [ordinary conversation](#ordinary-conversations). Its first message is `{ "type": "start", "scope": "direct" }` on the [live voice upgrade](DESKTOP_SPEECH_LIVE_HEX.md#live-voice-conversation), and the server runs its thread tools in [`direct/voice.rs`](../packages/server-rs/src/direct/voice.rs): `list_direct_threads`, `read_direct_thread` (which marks the thread read) and `reply_direct_thread`, a normal [reply](#did-the-reply-reach-the-session), and `answer_question_form`, which turns the spoken labels into the values of a [native question](#answering-a-native-question) ([`voice_form.rs`](../packages/server-rs/src/direct/voice_form.rs)) and answers it like Direct does. The client never receives those tool calls, so the call needs no open conversation. Forms with conditions, hidden or external fields stay on screen.

The assistant also speaks first: when the call starts, then at each agent message, it announces the threads that still wait ([`live/news.rs`](../packages/server-rs/src/speech/live/news.rs)). With `liveVoiceUpdates`, the live event bridge feeds `SessionWatcher` so both Session calls and Direct calls that follow ordinary conversations also announce owned conversation finish, failure, and permission requests (plus question forms in Session calls; Direct already receives question cards as threads), deduplicated over 30 seconds by `(root_session_id, kind, summary)`. `VoiceProviderProtocol::pause` holds an announcement while anyone speaks or a tool runs; it leaves after 3 seconds of silence, or 10 when the user still expects an answer. Threads or conversations read or answered meanwhile are dropped. While a tracked agent works, the 2-minute silence timeout pauses up to the 15-minute ceiling without human speech, and the call reports `{ "type": "waiting", "active": true }`. Announcements quote dynamic text as JSON data: agents' words reach the model through its tools, whose results it treats as data.

[`shell/direct/call.rs`](../packages/rune-app/src/shell/direct/call.rs) owns the call in Rune. It ends with a backend change, unlike the composer's session call, which also ends with its session, tab or engine. `live_voice::Owner` selects the one a shared function acts on, and at most one runs. While Direct is open the call shows as a strip in it; once closed, as the live voice window.

### Ordinary conversations

Ask the call to "run the tests" while `ses_orion_a` is open, then open `ses_orion_b` and ask again. Each request reaches the conversation on screen when it is made.

The app adds `"conversation": <sessionId or null>` to `start`, then sends `{ "type": "conversation", "sessionId": … }` on each change, and again at `ready`. Only a conversation of the call's own server is named. Without the `conversation` key the call keeps the thread tools alone, and the app sends it only to a server that reports the capability: the gateway refuses unknown keys.

[`direct/voice_conversation.rs`](../packages/server-rs/src/direct/voice_conversation.rs) runs `list_conversations` (recent root conversations, optionally by title), `read_conversation` (title, status, last visible reply, recent errors) and `send_to_conversation`. An omitted `sessionId` means the open one; one that is not a string is refused.

The server also tells the model what is on screen, at the start of each connection and on each change: a `[CodeNomad]` message with the title and ID it read after the access check, or that no conversation is open. It asks for no response and counts as no activity. OpenAI takes it as a system item. Gemini takes `clientContent` with `turnComplete: false`, which [cuts a running generation](https://ai.google.dev/api/live#BidiGenerateContentClientContent), so the server holds it until audio has started and the floor is free. Read and send pass `verify_owned_session_at`, like a Direct reply, and the list keeps the folders this server owns. A request goes through [`send_guarded`](../packages/server-rs/src/direct/delivery.rs) as a plain user message: the words alone, queued or steering a running turn as the composer's `followUpBehavior` setting says, under the conversation's permission mode. Once the POST may have left, a failure is reported as uncertain and the model is told not to repeat it.

The user's agreement is separate for this scope: `direct-conversations-<engine>` on the host (`consent-<key>.yaml`), or the `<origin>#direct-conversations` entry kept by the app.

## Rune shell UI

- `packages/rune-app/src/shell/direct.rs` (`view.rs`) and `crates/rune-theme-codenomad/src/shell/direct.rs` mount **Direct** (`Fil direct`) between Notifications and Remote Control in the tab strip (`shell/tab_strip.rs`), launcher header (`shell/mod.rs`), and narrow-viewport overflow menu (`shell/tab_strip_menu.rs`, where Direct becomes `last_item_key` when Remote Control is absent and keeps its own unread counter while the collapsed trigger sums unread counts).
- On desktop (Windows, macOS, Linux), Direct opens centered in a single-column native shared OS window (`packages/rune-app/src/shell/direct/window.rs`, `SharedWindowSpec`, default `440 × 620`, min `320 × 400`) sharing the main window's `State`, non-modal so the main window keeps shortcuts and interaction active while Direct stays open, and closing cleanly when the main window shuts down (`lifecycle.rs`). On narrow viewports (`<= 720 px`) and short touch landscape screens (`<= 500 px` high), Direct opens as a full-screen in-app messenger that keeps outside taps from closing it, scales touch icon targets to `TouchTarget`, and flexes between the header and reply footer as the viewport shrinks for the on-screen keyboard. On wider non-phone web viewports, Direct renders as a floating draggable/resizable `WindowFrame`.
- The inbox shows the number of threads waiting for a reply inside the **Needs reply** filter (`direct.filter.needsReplyCount`) and a search bar (`direct-inbox-search`) matching thread title, agent label, project folder basename, and latest preview. `Escape` clears a non-empty search before closing the overlay.
- From the inbox, selecting a thread opens the conversation view where Back or `Escape` returns to the inbox, a compact badge beside Back counts unread messages in other threads (`direct-back-unread-badge`), and a header action (`direct-open-conversation`) closes Direct and opens the thread's conversation through `push_conversation`. Each thread keeps its draft and attached files across view switches, window closes, and verified same-server connection renewals (`same_server`, local or remote). `bound_active_backend` refuses replies, choices, forms, file picks, and voice sends if `launcher.connection` diverges from `direct.bound` before `poll()` runs. When switching to another or untrusted server, `reset_for_backend` clears the inbox query and keeps drafts and attached files keyed by verified `server_identity()`, restoring them only when returning to that verified server. See [reply identity](#is-the-second-ok-a-retry) and [read receipts](#a-new-message-arrives-before-the-read-receipt).
- Thread headers display the agent label as plain text in the agent color (`message-assistant-border`, deduplicated when identical to the title). Each message card marks authorship with a colored user/agent icon (`message-user-border` vs `message-assistant-border`, carrying the localized speaker name as its accessible label) before the badges and timestamp, renders a delivery badge only when delivery fails (`direct.delivery.failed`), uses `surface-canvas` for agent messages and `message-user-bg` blended at 50% over `surface-canvas` for user messages, and separates cards with a bottom hairline divider.
- Message text, a settled question's included, is the transcript's Markdown ([`card.rs`](../packages/rune-app/src/shell/direct/card.rs)): selectable, code blocks with their copy button, images as their alternative text. [Link gestures](FILES_PANEL_READER.md#where-a-link-opens) use the thread's conversation. For a file or a web preview, [navigation](../packages/rune-app/src/shell/direct/push_conversation.rs) waits for that folder and session before resolving the destination. A header button copies the source of the text shown. Each message is memoized, so a poll or a keystroke parses none of them again.
- The reply prompt ([`prompt.rs`](../packages/rune-app/src/shell/direct/prompt.rs)) is the composer's field, edge to edge, with its `prompt-send` and `prompt-newline` shortcuts (`promptSubmitOnEnter` applies). It grows with its lines, then scrolls.

### Is the second OK a retry?

In the [reply fixture](../packages/rune-app/src/shell/direct/sync_tests.rs),
send `OK` to Q1 and lose the HTTP response. While that attempt is unresolved,
[`submit_draft_reply`](../packages/rune-app/src/shell/direct/reply.rs) reuses its
`clientMessageId` only for the same thread, trimmed text, files, `inReplyTo` and
`sourceRef`. If Q2 arrives, sending `OK` to Q2 gets a fresh ID. A quick
choice tracks retries by thread, question and choice ID.

After a transport error, find the user message with the attempted ID in the
refreshed thread. Once the local send finishes, `reconcile_pending_with_cached_thread`
uses the recorded delivery status:

| Status | Draft and retry behavior |
|---|---|
| `pending` | Keep the draft, error and retry IDs. |
| `failed` | Retire the draft retry ID and clear matching text. The [message's Retry button](../packages/rune-app/src/shell/direct/card.rs) reuses its saved payload and ID. Keep the error and the choice retry ID. |
| `delivered` | Retire the matching retry ID. For a draft reply, clear matching text and the thread's send error. A later identical free-form message gets a fresh ID. |

Preserve edits whose trimmed text differs from the submitted text. On
`409 Conflict`, [send handling](../packages/rune-app/src/shell/direct/sync.rs)
retires the conflicting ID and requests a refresh on the active backend.
For the check before another native prompt, follow [server delivery](#did-the-reply-reach-the-session).

### Switching threads during a read

In the [single-slot fixture](../packages/rune-app/src/shell/direct/sync_tests.rs),
`dth_a` takes the only shared read slot and the server holds its response.
Select `dth_b`. [`open_thread`](../packages/rune-app/src/shell/direct.rs)
drops A's pending request. The [cancellable read](../packages/rune-app/src/shell/direct/sync.rs)
releases the slot so B can load while the server still holds A's response.
Returning to the inbox, closing the panel or changing backends also
cancels the detail read.

Compare that switch with a [`DirectThreadUpdated` event](../crates/codenomad-client/src/stream/routing.rs).
Follow the thread ID through the [settings watch](../crates/codenomad-client/src/settings/watch.rs)
or [launcher stream](../packages/rune-app/src/launcher/stream.rs).
[Preferences](../packages/rune-app/src/settings/preferences/mod.rs) groups
updates by backend connection.

- **B changes while A is open.** Refresh the inbox and clear B's
  `last_read_sent`. A keeps its detail and read position.
- **A changes during its own read.** Let the read finish. `thread_dirty`
  requests one follow-up for A.
- **Full invalidation on this connection.** Clear all `last_read_sent`
  entries and refresh the open thread. A full invalidation for another
  connection leaves this inbox alone.

The list uses [visible or background reads](../packages/rune-app/src/platform/reads.rs)
according to whether the panel is open. A [push click](WEB_PUSH.md#following-a-push-alert-into-direct)
can select a thread before its summary reaches the list.

### A new message arrives before the read receipt

Open thread B with `dmsg_b1` unread. While the read request is pending,
the thread receives `dmsg_b2`. In the [panel fixture](../packages/rune-app/src/shell/direct/tests.rs),
the older response contains only B1. Both messages remain in the panel.

1. [`render_thread`](../packages/rune-app/src/shell/direct/view.rs) records
   the thread ID and the last message ID in the detail it renders.
   [`maybe_wake_for_read`](../packages/rune-app/src/shell/direct.rs) wakes
   the loop once for that pair. The read boundary follows the rendered
   detail, even when the thread extends beyond the viewport.
2. [`poll`](../packages/rune-app/src/shell/direct/sync.rs) checks the active
   thread and looks for an agent message after the previous read position
   through B1 inclusive. It captures the backend generation and thread revision
   and [posts the ID of B1](../crates/codenomad-client/src/direct.rs).
   The [server](../packages/server-rs/src/direct/store.rs) counts agent
   messages after that position. If B2 is already present, it stays unread.
3. Applying the newer detail advances the revision. When the old response
   arrives, the client requests fresh detail if B is still selected.
   If the user switched to A, the client refreshes the list and preserves
   A's pending detail request.

For a failed read, check `last_read_sent`. An `Unavailable` error leaves
the ID there to prevent an immediate retry. Explicit reload clears it.
For the effect on pending alerts, see [partial reads](WEB_PUSH.md#reading-a-direct-thread-while-an-alert-is-queued).
