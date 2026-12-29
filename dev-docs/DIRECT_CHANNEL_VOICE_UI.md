# Direct channel voice and Rune UI

Part of [DIRECT_CHANNEL.md](DIRECT_CHANNEL.md).

## Thread voice

A microphone beside a thread's reply field ([`shell/direct/talk.rs`](../packages/rune-app/src/shell/direct/talk.rs)) takes what the user says to the thread's agent as said and reads the agent's new messages aloud, with no voice model in between. It stands beside the [voice call](#voice-call): only one of the two runs at a time. Starting it also stops dictation, read-aloud and the composer's conversation.

- **Who listens.** The [shared rule](DESKTOP_SPEECH.md#who-listens-and-who-reads-aloud). Here **System** is Android's recorded [recognizer](DESKTOP_SPEECH_DICTATION.md#android-recognizer) (Android 13+) or Windows voice typing. It is applied at the tap when the server's transcription support is already known (or not needed), else once the capabilities are read, and the talk keeps that engine. When nothing can listen, Voice settings open.
- **Listening.** Except with voice typing, one live stream (16 kHz in, 24 kHz out) stays open with echo cancellation. [`listen.rs`](../packages/rune-app/src/shell/direct/listen.rs) cuts it into utterances: adaptive noise floor, 200 ms of voice to start (220 ms while reading), 600 ms of pre-roll, 1.4 s of quiet to end, parts of 45 s. They are transcribed in order, and transcripts without a letter or digit are dropped. Once nobody speaks, nothing is being transcribed and no reply is in flight, the words are sent alone: the field keeps its typed text and its files. When the request fails, the words join the field after what it holds, under the `clientMessageId` they were sent with, so sending them again alone never delivers them twice. A delivery recorded as `failed` stays on its message, with its Retry button.
- **Windows voice typing.** The talk opens no microphone. The tap, in whichever window shows the thread, notes that window and focuses the reply field; Win+H then follows the composer's [voice typing](DESKTOP_SPEECH_DICTATION.md#windows-voice-typing) rule, and only goes to that window while it is in front. After two seconds without it, the talk ends with an error. Ending the talk first calls the shortcut off. Windows types into the field and the user sends with Enter.
- **Reading.** [`sync::poll`](../packages/rune-app/src/shell/direct/sync.rs) applies completed thread fetches and reply deliveries before `talk::poll`. In that poll, [`Reading::advance`](../packages/rune-app/src/shell/direct/read.rs) can play buffered audio or request [synthesis](DESKTOP_SPEECH.md#who-listens-and-who-reads-aloud) for a new message. The reader strips Markdown, includes choice labels and splits the text into pieces of up to 300 characters. Live playback starts with 400 ms of audio or the end of the piece, whichever comes first. The separate player waits for the whole piece. With no output, voice typing skips synthesis. A synthesis failure keeps the audio received and drops the remaining pieces of that message.
- **Interruptions.** Speech pauses live playback. A transcript containing a letter or digit skips the rest of the message. Otherwise playback resumes at the estimated pause position in the buffered audio. Speech, transcription, unsent words and pending reply delivery all delay the start or resumption of playback. See the [interruption tests](../packages/rune-app/src/shell/direct/talk_tests.rs).
- **Reading with voice typing.** Pieces go to the player. CodeNomad cannot close Win+H before reading, so voice typing may type what a loudspeaker says into the field; no piece starts while the field holds unsent text.
- **Spoken replies.** While the microphone is on, replies are posted with `?spoken=true`: the prompt's one-line header asks for a short answer to be read aloud. Older servers ignore the query.
- **End.** A second tap, leaving the thread, closing Direct, a backend change, a device failure or another voice feature. Words transcribed and not sent stay in their thread's draft (a backend change clears drafts). A delivery takes out its own text only, also when the talk wrote words beside it. `Escape` first drops the words not sent yet, then stops the reading. On touch devices, thread voice, Direct calls and composer dictation leave the prompt unfocused until the user taps it.

## Voice call

A call covers the whole channel and, on a server that reports `directCallConversations` in the speech capabilities, any [ordinary conversation](#ordinary-conversations). Its first message is `{ "type": "start", "scope": "direct" }` on the [live voice upgrade](DESKTOP_SPEECH_LIVE_HEX.md#live-voice-conversation), and the server runs its thread tools in [`direct/voice.rs`](../packages/server-rs/src/direct/voice.rs): `list_direct_threads`, `read_direct_thread` (which marks the thread read) and `reply_direct_thread`, a normal [reply](DIRECT_CHANNEL.md#did-the-reply-reach-the-session), and `answer_question_form`, which turns the spoken labels into the values of a [native question](DIRECT_CHANNEL.md#answering-a-native-question) ([`voice_form.rs`](../packages/server-rs/src/direct/voice_form.rs)) and answers it like Direct does. The client never receives those tool calls, so the call needs no open conversation. Forms with conditions, hidden or external fields stay on screen.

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
For the check before another native prompt, follow [server delivery](DIRECT_CHANNEL.md#did-the-reply-reach-the-session).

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
