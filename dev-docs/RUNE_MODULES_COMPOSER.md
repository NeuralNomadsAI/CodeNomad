# Rune modules: composer and delivery

Part of [RUNE_MODULES.md](RUNE_MODULES.md).

### Composer and delivery

- The composer adapts to viewport room, reserving accessible chrome and keeping a focused field or caret reachable. When the conversation runs, the alternate follow-up action inverts the confirmed delivery preference. More actions also owns file selection, recall, jump and undoable clear.
- `composer/clipboard.rs`, `draft.rs` and `draft_storage.rs` scope picked, pasted and dropped attachments to the current draft. A clipboard read blocks sending until admission and checks the original conversation, draft and selection. Native history must confirm `userFiles: "reference-v1"` before device attachment admission; lost restored parts require **Keep text only**. Snapshots can retain up to 64 MiB of digest-bound device blobs and sweep unreferenced blobs: native ones in profile files, Web ones [in IndexedDB per tab](SESSION_DRAFTS_RECOVERY.md#web-attachment-bytes). Long pastes expand placeholders within the 32 MiB serialized prompt budget; literal fallback bypasses mention interpretation.
- On an older page, Send and Enter show the latest messages as **Latest** does and
  keep the draft, its attachments and the caret; nothing is sent. Once there, the
  composer applies as usual. Starting live voice goes there first.
- [Line-range mentions](#which-bytes-does-a-line-mention-send) capture the selected text when the user activates a range in the file picker.
- [Draft media mentions](#how-does-a-draft-media-mention-attach) list image, audio and video `Attachment::Device` items already attached to the current draft under the `@` picker's **Attachments** section without reading blobs or hitting the server.
- `composer/recall/` keeps up to 100 resolved inputs in instance storage owned by the backend and exact directory, including linked checkouts. Reads start on focus after the visible transcript installs. Draft edits retain priority across refused or lost sends; cached command attempts cannot be replayed automatically.
- `!` at the start of an empty composer enters session Shell mode and changes the field and Send action. Empty Backspace or the configured exit shortcut returns to normal. Shell expands pasted text inside the 128 KiB bound and submits the native attempt ID. Prompt, command and Shell paths preserve uncertain delivery until exact native evidence or an authoritative route settles it. Local sends waiting for admission can be cancelled without discarding the draft.

An SSE drop alone keeps the bound session's HTTP send authority. For a lost
response, check [delivery evidence](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt)
before [recovering the draft](SESSION_DRAFTS_RECOVERY.md#unconfirmed-sends).
A slash command needs its exact receipt. An unmarked `401` leaves Shell
delivery uncertain. Autosave sheds the oldest receipts for sessions without an open tab first,
drops empty archives and prioritizes archives with drafts. Open tabs stay
in place.

For a command entered with `!`, trace the [session Shell receipt](PROMPT_DELIVERY.md#did-the-shell-command-run).
For a running process in Status, follow the [workspace inventory](OPENCODE_COMPATIBILITY.md#background-shell-inventory)
and [output window](UI_SHELL.md#following-a-background-shell). The server proxy
allowlists PTY list, get, create, update and delete operations. Attaching an
interactive terminal requires routes outside that allowlist.

### Why can a root session still offer Explore?

Compare three cases in the [agent picker tests](../packages/rune-app/src/composer/aside_and_focus_tests/selectors.rs).
Build is a primary agent and Explore is a subagent.

| Session | What the picker offers |
| --- | --- |
| Root using Build | Build only |
| Child using Build | Build and Explore, with a subagent badge on Explore |
| Root with `Explore` saved as its current agent | Build and Explore. Selecting Explore again requests the native ID `explore`. |

The [picker](../packages/rune-app/src/composer/selectors.rs) checks
[`active_is_child`](../packages/rune-app/src/workspace/state/idle_markers/api.rs).
At the root, [`selectable_agents_for`](../packages/rune-app/src/agent/session.rs)
keeps primary agents and the current agent. Check the directory's catalog:
`decode` skips hidden entries and counts both `primary` and `all` as primary.
[`resolve_agent_id`](../crates/codenomad-client/src/prompt_catalogue.rs)
prefers an exact ID and accepts a display name only when it matches one entry.

To confirm a change, follow the [client requests](../crates/codenomad-client/src/agent_api/actions.rs).
The client rereads the session and its directory's catalog, checks eligibility,
posts the exact ID and checks that the session returns that ID. In the
[HTTP fixture](../crates/codenomad-client/src/agent_api/tests/control_tests.rs),
the client rejects `Plan` before the POST. The server records `build`,
`my-Custom_Agent` and `explore`.

#### The model change failed. Which agent was saved?

`default_model_for_agent` checks the agent's configured model, the saved
choice for that agent, then recent models. The [model selection test](../packages/rune-app/src/composer/parity_batch3_tests.rs)
shows which pair the picker sends. `apply_agent_and_model` confirms the
agent before attempting the model change.

On failure the [worker](../packages/rune-app/src/agent/worker.rs) reads the
session again. Check `data.agent` in that [session read](../crates/codenomad-client/src/agent_api/control.rs).
[`Result::Act`](../packages/rune-app/src/agent/poll.rs) can report an error
and still apply the new agent. [`apply_session`](../packages/rune-app/src/agent/session.rs)
updates `current_agent` only for a known session and a matching model
generation. If the read also fails, get a fresh session before retrying.

### Which bytes does a line mention send?

Type `@foo#7` with both `dir/foo` and `dir/foo#7` in the
[picker fixture](../packages/rune-app/src/composer/picker/tests/line_ranges.rs).
Check the selected row before inspecting the prompt:

| Selection | What the draft holds |
|---|---|
| `dir/foo · line 7` | A `text/plain` device attachment named `dir/foo#7`. Its decoded bytes are `l7`. |
| `dir/foo#7` | A project file reference to `file:///project/dir/foo%237`. The `#` belongs to the filename. Selecting this row skips the preview read. |

For a range, **Tab** completes the text and keeps the picker open.
**Shift+Enter** keeps the path and suffix as text in the prepared prompt.
Neither action reads file contents. Follow **Enter** or a click on the
range row for `@main#2-3`:

1. Typing searches paths with `q=main`. Activation starts a cancellable
   [`preview_file`](../crates/codenomad-client/src/files.rs) read through
   `Reads::visible`. The 5 MiB limit applies to the whole preview, even
   when selecting one line.
2. [`slice_lines`](../packages/rune-app/src/composer/line_snapshot.rs)
   checks UTF-8, rejects NUL and strips a leading BOM. Both
   [line numbers](../packages/rune-app/src/composer/picker/line_range.rs)
   are positive and inclusive. From `one\r\ntwo\r\nthree\r\nfour\r\n`,
   it keeps `two\r\nthree`, including only the internal line ending.
3. The fixture changes the backing bytes after `[./src/main.rs#2-3]`
   appears. Decode the sole `data:text/plain;base64,` attachment from
   `draft.prepare`: it still contains `two\r\nthree`. Selecting the same
   range again with identical bytes reuses the attachment.

**If the excerpt is missing**, check the worktree and draft separately.
With a known inventory, `resolve_preview_scope` maps `/mnt/d/repo-wt1`
to `D:/repo-wt1` for the active `wt-1`. Marking that checkout missing
stops the read before `/files/preview`. During a read, Send is locked.
Editing the draft, pressing **Escape**, starting IME composition or
renewing the input scope cancels the pending attachment. A late reply
leaves the current draft and its notices alone.

### How does a draft media mention attach?

Start with two files named `photo.png` in the
[draft media fixture](../packages/rune-app/src/composer/picker/tests/draft_media.rs).
Type `@photo`. **Tab** completes `@photo.png` and leaves the picker open.
Highlight `photo.png (#2)`, swap the two attachments, then press **Enter**.
The bytes `SECOND_PNG` now occupy the first slot and receive `[Image #1]`.
The row number distinguishes names. The marker number comes from the
unused numbers for that media kind.

[`DraftMedia::find_in_draft`](../packages/rune-app/src/composer/draft_media.rs)
checks the buffer identity, length, occurrence, name, MIME, kind and raw
token. The picker holds `Weak<[u8]>` references to non-empty image, audio
and video device attachments in the current draft. Removing the selected
file before activation leaves the typed query intact. Selecting an existing
file reuses its unique canonical marker or allocates one in place.
**Shift+Enter** inserts the marker without adding a path attachment.

#### Which occurrence reaches the prompt?

In the `msg_media` case, inspect `prompt.text` after
[`Draft::prepare`](../packages/rune-app/src/composer/draft/submission.rs)
resolves paths and expands the long paste:

```text
See [Image #1] 🦀 decoy [Image #1] expanded ./src/main.rs [Image #1], [Audio #1] [Video #1] [Image #1]
```

The first marker is literal text. The second belongs to the expanded
paste. [`mention_span`](../packages/rune-app/src/composer/tokens.rs) skips
both and any range already claimed by another file. The third marker
starts at UTF-8 byte 60. The image's `mention` uses UTF-16 code units:
`start: 58`, `end: 68` (exclusive). The crab takes four UTF-8 bytes and
two UTF-16 units. The last marker reuses the same image. The prompt has
four files: image, audio, video and the project file.

Compare `msg_safe`: two restored images claim `[Image #1]`, one claims
`hello`, and another claims an audio marker. All four files have
`mention: None`. Removing a contested or invalid marker's attachment
leaves the prose intact. For a valid marker repeated twice,
[`delete_mention`](../packages/rune-app/src/composer/draft.rs) keeps the
attachment when only the first occurrence is deleted. Extending that
selection into the second occurrence detaches it.

### Which file dialog can release Send?

Choose **Attach file…** on a native host. While the dialog is open,
[`can_send`](../packages/rune-app/src/composer/actions/send.rs) sees the
device as busy. The [picker tests](../packages/rune-app/src/composer/device_picker.rs)
show why `finish_choose` checks two identities in order:

1. **Dialog owner.** A second dialog can open in the same composer or a
   replacement composer. A late cancellation from the first leaves the
   second busy, even if the input scope stayed the same.
2. **Input scope.** The current dialog clears `choosing` before checking
   its captured scope. If a reconnect renewed the scope, the fixture can
   send the original text again and `note.txt` stays out of the draft.

If the dialog returned before the scope changed, follow the queued file
into [`device::poll`](../packages/rune-app/src/composer/device.rs). It checks
the document's scope before reading and again before attaching the bytes.
The Web picker supplies its result through a
[browser input](../packages/rune-app/src/platform/device_picker.rs);
`poll` checks the saved scope before queuing those files.

### When is a browser's file attached?

The composer and the [Direct reply field](DIRECT_CHANNEL.md#files-in-a-reply) take
browser drops as handles (`El::on_drop_file_handles`) while they can attach.
A browser paste lists its files in `ClipboardContent::web_files`, a dropped one
also in its text or image. [`attaches_web_files`](../packages/rune-app/src/composer/device_picker.rs)
decides:

| Pasted content | Result |
|---|---|
| A file other than a raster image | Every file is attached |
| Images with blank text | One decoded image follows the `clipboard.png` path; several, or one the browser can't decode, are attached as files |
| Images with their names as text | The files are attached |
| Images beside any other text | The text is pasted |

A drop that no target claims reaches the focused field as such a paste. While
the composer can't attach, it registers no target and a dropped text file's
content is pasted.

### Pasting into a changing draft

Start a paste with the caret after `hello`. Type `x`, delete it and start
another paste. Both callbacks can see `hello` and the same caret position.
Only the second can insert ` world`.

Follow [`finish_request`](../packages/rune-app/src/composer/clipboard.rs)
and the tests in that file. The callback first checks whether it owns the
pending read. A stale callback leaves the newer request alone. The owner
clears its wait, then checks the input scope,
[draft epoch](../packages/rune-app/src/composer/actions/mod.rs), text and
selection. An observed move away from the original selection and back
also invalidates the paste.

For an accepted text read, follow the
[four-line fixture](../packages/rune-app/src/composer/long_paste.rs):

1. Select `selection` in `before selection after`. The incoming text
   contains `@./literal` and `[pasted #8]`. Three newline characters
   trigger compact paste, as would more than 150 UTF-16 units.
2. The editor shows `before [pasted #9] after`. The new marker avoids the
   incoming ID. Undo restores the selection text and hides the attachment;
   redo brings it back.
3. [Prompt preparation](../packages/rune-app/src/composer/draft/submission.rs)
   expands the marker once. The single outgoing prompt contains normalized
   line endings, the literal path and `[pasted #8]`. Its file list is empty.

If a paste leaves the editor unchanged, check the
[serialized body limit](../crates/codenomad-client/src/prompt.rs).
The backslash fixture fits in 16 MiB before JSON escaping. Escaping doubles
the backslashes, leaving no room for the rest of the 32 MiB request.
