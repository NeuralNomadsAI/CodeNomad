# Did OpenCode receive the prompt?

Send a message with an attachment, lose the connection, then reopen the conversation.
The text and file can be back in the composer in two different situations. A definite
refusal lets the user send again. An uncertain delivery blocks another ordinary prompt:
OpenCode may already be acting on the first one.

Follow one ordinary prompt. Keep the server, workspace,
session and attempted message ID together throughout the trace. The same text can
belong to two independent drafts. For commands, see
[slash command selection](#which-compact-command-runs),
[side questions](#asking-a-side-question), [Shell delivery](#did-the-shell-command-run) and
[saved command receipts](SESSION_RECOVERY.md#unconfirmed-sends).

## First Send in a project without a selected conversation

The [first-prompt fixture](../packages/rune-app/src/composer/auto_session_tests.rs)
submits “Explain this module” with `notes.txt` twice in quick succession.
It observes one session creation and one prompt carrying a file. To locate a
failure, separate the two POSTs:

1. **Create.** [`auto_session::start`](../packages/rune-app/src/composer/auto_session.rs)
   saves the draft and asks [`create_blank`](../packages/rune-app/src/launcher/sessions/lifecycle.rs)
   to resolve the directory, look up the default model and
   [create the session](../crates/codenomad-client/src/catalog/session_create.rs).
   In the fixture this is `POST /workspaces/ws-1/instance/api/session`.
   `pending_auto_session` guards against another submission.
2. **Bind.** The launcher calls
   [`bind_created_history_selection`](../crates/codenomad-client/src/catalog/binding.rs)
   with the returned session ID and requested directory.
   A [`CreatedUnbound` reply](../packages/rune-app/src/launcher/reply.rs)
   means creation succeeded but binding failed. Check the existing session
   before trying another creation. If the launcher finishes without entering
   the conversation, `poll` keeps the draft available and reports the failure
   while the original tab, project and navigation ticket still match.
3. **Send.** After [binding](../packages/rune-app/src/launcher/sessions/bind.rs),
   `AwaitingReady` records the active session. `settle_ready` waits for the
   command channel, reader and other input checks, then passes control to
   ordinary Send. Only now does the fixture see
   `POST /workspaces/ws-1/instance/api/session/ses-auto-1/prompt`.

When a different tab, project or navigation ticket takes over, `poll` drops
the pending automatic send. For a creation failure in the original view,
`failed_auto_session_creation_preserves_draft_and_shows_error` checks that the
launcher keeps “Keep this draft” and displays the send error.

If the log contains two creation POSTs, compare the status and the bodies.
`create_untitled_session_with_model` can retry once without `model` after
an HTTP 400 on a request carrying that field. A lost response calls for a
different check: the [root creation fixture](../packages/rune-app/src/launcher/tests/listing_and_visits.rs)
shows that passive listings can update the sidebar while `creation_uncertain`
still blocks another creation. An explicit directory refresh clears that hold.

## From Send to the native request

1. **Can this conversation accept input?** In [the composer](../packages/rune-app/src/composer/actions/send.rs),
   `can_send` checks the draft and `session_accepts_input` checks the live binding.
   For example, a pending permission change or an unconfirmed worktree placement
   blocks Send. A disconnected event stream can still leave HTTP usable.
2. **Which message?** `send` allocates [the message ID](../crates/codenomad-client/src/prompt.rs)
   before submitting `Command::Prompt`. Once `enqueue_input` accepts it, `PendingSend`
   keeps the original edit and attachments while the editor becomes available for
   another draft. `Steer` adds an optimistic user row. `Queue` waits for
   the service to publish the row. Both [return the reader to the end](SESSION_HISTORY_NAVIGATION.md#where-does-the-reader-land-after-send)
   on local acceptance.
3. **Can the transport still send?** The [command consumer](../crates/codenomad-client/src/recovery/transport/commands.rs)
   passes the attempt to [`send_prompt`](../crates/codenomad-client/src/recovery/receipts.rs).
   The client bounds the encoded body,
   [synchronizes session instructions](#client-session-instructions-before-dispatch)
   and checks admission again. [`send_encoded_prompt`](../crates/codenomad-client/src/backend/prompt.rs)
   posts to `/workspaces/:id/instance/api/session/:sessionID/prompt` with the session
   directory when known.
4. **Can the server forward it?** The [instance proxy](../packages/server-rs/src/opencode_proxy/mod.rs)
   binds the request to the workspace and daemon. [Body validation](../packages/server-rs/src/opencode_proxy/mutation/body.rs)
   checks the prompt and access to attached files. [Pre-send checks](../packages/server-rs/src/opencode_proxy/mutation/pre_send.rs)
   recheck the session and the validity of those access decisions, apply the
   [session environment](SESSION_ENVIRONMENT.md#two-conversations-after-a-settings-change),
   synchronize [memory](AGENT_MEMORY.md#two-conversations-after-a-save) and
   account selection, and refresh permissions as needed.
   [Dispatch](../packages/server-rs/src/opencode_proxy/dispatch.rs) rechecks ownership
   before `gate.try_dispatch()`. Once dispatch wins, [the write can continue](../packages/server-rs/src/opencode_proxy/proxy_write.rs)
   even if the caller disconnects. The environment PUT and the prompt POST are
   separate writes. Count the POST when investigating duplicate prompts.
   If the connection to OpenCode closes before the answer, the proxy sends a prompt
   carrying an `id` [once more](../packages/server-rs/src/opencode_proxy/shell_proxy_tests/lost_answer_tests.rs):
   OpenCode answers a repeated ID with the message it already holds. Never repeat an
   input without that identity (no `id`, command, Shell).

### Which attachment limit applies?

Start with the [draft test](../packages/rune-app/src/composer/draft.rs).
One 20 MiB device file or four 5 MiB files exhaust the draft's byte allowance.
An extra byte is refused. A project reference still fits because it carries
a path instead of inline data.

For a 3 MiB device file the
[composer](../packages/rune-app/src/composer/draft/submission.rs) counts
4 MiB of base64 before adding the URI prefix, text and other JSON fields.
The [client](../crates/codenomad-client/src/prompt.rs) checks the entire
serialized prompt against 32 MiB. `escaped_text_counts_against_the_serialization_budget`
shows how JSON escaping alone can push a message over its limit.

The [proxy](../packages/server-rs/src/opencode_proxy/request.rs) bounds the
body first, then checks inline data before resolving the Location. In
[`data_sizes_follow_javascript_budget`](../packages/server-rs/src/opencode/prompt.rs)
the server accepts a 6 MiB file against its 20 MiB decoded allowance. Only `data:`
URIs in `files[].uri` count toward that allowance. Eleven one-byte files
still trigger HTTP 413 because the count stops at ten. Malformed base64
such as `data:;base64,abc` triggers HTTP 400.

### Two places a prompt can wait

| Where | How to recognize it | What happens next |
|---|---|---|
| Local command channel | `queued_input` holds one submission because the channel is full. Even a `Steer` prompt can wait here. | `poll_queued_input` retries only on the same channel for up to ten seconds. A timeout or channel replacement rejects the waiting attempt locally. |
| OpenCode inbox | `follow_up_delivery` selects `Queue` while the conversation is running. The alternate action reverses the configured choice. | The client still sends a POST. A matching [inbox item](../packages/rune-app/src/chat/queue/sync.rs) can confirm delivery before the prompt appears in history. |

### Where did the queued prompt go after Edit?

**Edit queued prompt** withdraws an editable inbox item before putting its
text in the composer. The [queue action](../packages/rune-app/src/chat/queue/actions.rs)
captures the text and the current draft. The [client](../crates/codenomad-client/src/inbox.rs)
sends the same `DELETE` as **Remove queued prompt**. On failure the
[queue](../packages/rune-app/src/chat/queue/sync.rs) reports the error and
requests a fresh inbox.

Follow `q1` in the [recovery test](../packages/rune-app/src/chat/queue/tests/edit_and_draft_recovery.rs).
Suspend the tab while the DELETE is in flight. The server replies `204`.
The draft stays empty and `saved_edit` holds “Preserve me”. Even after a
fresh inbox lists `q2`, another edit stays blocked until the user deals
with the saved text.

The [recovery controls](../packages/rune-app/src/chat/queue/view.rs) offer
three choices. **Copy** keeps the saved text available. **Cancel editing**
discards it. **Edit queued prompt** takes the saved text and
[replaces the draft](../packages/rune-app/src/chat/queue.rs), including
any text entered since the withdrawal.

Now edit `q2` and type “typed meanwhile” before the reply. The
[draft check](../packages/rune-app/src/composer/actions/mod.rs) compares
text, attachments and Shell mode. The typed text stays in the composer
and “Second queued” goes to `saved_edit`. Entering Shell mode can trigger
the same protection even when the text field still looks empty.

## Client session instructions before dispatch

In the [composer test](../packages/rune-app/src/composer/actions/tests.rs),
send `hello world` with voice mode on, then turn it off for a slash command.
Both attempts use `/repo/.codenomad/worktrees` as the worktree parent.
[`current_session_instructions`](../packages/rune-app/src/composer/actions/send.rs)
captures the current mode and the parent from the cached inventory for
typed and voice prompts, slash commands, shell requests and
[goal actions](../packages/rune-app/src/shell/status_goal.rs).

For each attempt, [`prepare_send`](../crates/codenomad-client/src/recovery/receipts.rs)
checks admission before and after
[`sync_admitted_instructions`](../crates/codenomad-client/src/session_instructions.rs).
Follow the requests to the session's `/instructions/entries/:key`:

1. `codenomad.voice-mode` gets a `PUT` for the prompt and a `DELETE` for
   the slash command. The client waits for either operation and ignores errors.
2. The client rechecks admission, then writes
   [`codenomad.session-placement`](WORKTREE_SESSION_PLACEMENT.md#session-placement-instructions)
   even when the parent is unchanged. A failed `PUT` blocks dispatch.
   A placement `401` triggers an authentication check before dispatch.

The [revocation tests](../crates/codenomad-client/src/recovery/tail_catchup_tests/regressions.rs)
show where the sequence stops. Revocation during the voice write prevents
the placement `PUT`. Revocation during placement prevents the prompt `POST`.
Both attempts settle as `Rejected`. A placement write alone can therefore
appear in a trace even when the prompt never reaches the proxy.

## Which evidence settles the attempt?

The HTTP response and the native event stream can arrive in either order. The
[client](../crates/codenomad-client/src/recovery/receipts.rs) classifies the response.
The [composer](../packages/rune-app/src/composer/actions/reconcile.rs) reconciles
`PromptAcknowledged` with what the conversation has already observed.

| Observation | Decision for this attempt |
|---|---|
| The native client gets a refused connection before upload, or the proxy returns `502` with `X-CodeNomad-Before-Dispatch: 1`. | `Rejected`. Roll back the optimistic row and restore the attempted draft if the editor is available. |
| The connection closes after upload, the proxy returns an unmarked `502`, or the receipt identifies another session or message. | `Unconfirmed`. Preserve the attempt ID and block another ordinary send. Restore text and attachments only if that preserves intervening edits. |
| HTTP success with a matching acknowledgement | `Confirmed`. The pending send settles. The optimistic row can remain until native history catches up. |
| A matching native user message or inbox entry arrives first. | `confirm_unconfirmed_id` marks the pending attempt received. A later refusal or lost receipt leaves that confirmation intact. |
| The same evidence arrives after `Unconfirmed`. | Release the hold. Clear the restored copy only if it still belongs to this attempt and matches the live draft. |

For a successful response, inspect the [receipt decoder](../crates/codenomad-client/src/backend/prompt.rs)
before comparing IDs. It accepts a direct object or its `data` field. A supplied
`sessionID` must match. A missing, null or empty ID can inherit the attempted ID
only when the receipt explicitly identifies this session.

For a visible user row, trace [live events](../packages/rune-app/src/chat/events/content.rs)
and [history synchronization](../packages/rune-app/src/chat/events/sync.rs).
`confirmed_rows` excludes provisional history and
[`has_confirmed_user_message`](../packages/rune-app/src/composer/actions/mod.rs)
excludes optimistic IDs. Counting a locally inserted row as confirmation would let
the composer settle its own send during a disconnect.

## Reproduce the two arrival orders

Start with the [reconnect fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/reconnect_single_action.rs).
It takes one `Command::Prompt` from the channel, loses the connection and delivers
an uncertain outcome. A second Send leaves the channel empty. Reconnecting and
publishing the original user ID clears the restored text and file. For the reverse
order, follow `confirmed_prompt_ignores_late_rejection` in the
[composer tests](../packages/rune-app/src/composer/actions/tests.rs).

To isolate the boundary, compare [refusal and loss after upload](../crates/codenomad-client/src/prompt_transport_tests.rs),
[marked and unmarked HTTP errors](../crates/codenomad-client/src/transport_tests/prompt_http_errors.rs)
and [revocation before the POST](../crates/codenomad-client/src/transport_tests/queued_prompt_revocation.rs).
If confirmation never arrives, follow [Keep as draft](SESSION_RECOVERY.md#unconfirmed-sends)
for the exact absence and activity checks. Never automatically replay the prompt.

## Recalling a rejected prompt

In the [recall fixture](../packages/rune-app/src/composer/recall/tests.rs),
send `attempt` with `device.txt` attached. Type `next draft` before the
rejection arrives. [Receipt handling](../packages/rune-app/src/composer/actions/reconcile.rs)
removes the optimistic row and leaves `next draft` in the composer.

1. Choose **Previous prompt** from the [menu](../packages/rune-app/src/composer/menu.rs).
   It can start browsing with text in the editor. The
   [keyboard shortcut](../packages/rune-app/src/composer/view/input.rs)
   guards that first step so ordinary cursor movement preserves the draft.
2. [`step`](../packages/rune-app/src/composer/recall.rs) saves the current
   editor and attachments, then displays `attempt` with its file. Edit the
   recalled text. `fresh` still returns `next draft`. Move forward past the
   newest entry to restore it.
3. Recall the original again and explicitly [send it](../packages/rune-app/src/composer/actions/send.rs).
   The outgoing prompt carries `device.txt`. The composer returns to
   `next draft` with its own attachments. A switch from A to B and back
   invalidates the old recall through the picker's binding scope.

For another conversation in the same project, inspect the resolved text and
input kind. In the fixture, a custom command with a 40 KiB argument becomes
`/inspect [pasted #1]`. For an ordinary prompt of similar length starting
with `/btw`, recall puts the entire text in a paste attachment. The composer sees only
`[pasted #1]` when choosing the route. [Prompt preparation](../packages/rune-app/src/composer/draft/submission.rs)
then expands the marker back to the original text.
For entries read from storage, follow [project history](SESSION_RECOVERY.md#which-project-receives-a-recalled-command).

## Adding a slash command before an existing draft

Start with `Why is this blue?`, press Home, type `/` and click `/btw`.
The [composer test](../packages/rune-app/src/composer/picker/tests/slash_commands.rs)
expects `/btw Why is this blue?` with the caret before `Why` and no send.
The [query](../packages/rune-app/src/composer/tokens.rs) ends at the caret
when the menu opens or its filter changes. The [picker](../packages/rune-app/src/composer/picker/mod.rs)
validates that stored prefix before applying a click, Enter or Tab.
[Completion](../packages/rune-app/src/composer/picker/commands.rs) reuses
one leading space from the remaining text or inserts a space if needed.
Moving the caret alone keeps the visible suggestion tied to its original
range, as in `caret_motion_does_not_disable_the_visible_command`.

## Which compact command runs?

In the [composer fixture](../packages/rune-app/src/composer/aside_and_focus_tests/builtin_slash.rs),
the project defines a command named `compact`. Two drafts look identical
at submission. Compare the [picker's recorded choice](../packages/rune-app/src/composer/picker/commands.rs)
when [Send](../packages/rune-app/src/composer/actions/send.rs) runs:

1. Paste `/compact`, wait for the catalogue and press Enter to select the
   built-in item. Press Enter again. With no arguments, the
   [built-in handler](../packages/rune-app/src/composer/slash_builtin.rs)
   calls [`compact_session`](../crates/codenomad-client/src/message_actions/session_ops.rs),
   which posts `{}` to the session's `/compact` endpoint. A successful
   response in the same scope invalidates the reader. A redirect fails.
2. Paste `/compact` with a trailing space into the cleared composer.
   The picker stays closed. With the custom command available and the
   earlier choice consumed, Enter enqueues `Command::Slash` with name
   `compact` and empty arguments.

After a rejected custom command, the [restored draft](../packages/rune-app/src/composer/picker/tests/command_recall_and_receipts.rs)
keeps its custom origin. If the command disappears from the catalogue,
Send stays blocked until it returns. For built-in compaction, check the
[activity events](../crates/codenomad-client/src/stream/catalogue/tests.rs):
both `session.compaction.ended` and `session.compaction.failed` return the
activity indicator to idle.

## Asking a side question

Send `/btw What does this module do?` in a connected conversation. The
[composer fixture](../packages/rune-app/src/composer/p95_composer_tests/btw_and_floating.rs)
receives a Markdown answer in a separate window. Both the main transcript
and the ordinary prompt channel stay empty in this example.

Outside Shell mode, [Send](../packages/rune-app/src/composer/actions/send.rs)
recognizes `/btw` alone or followed by whitespace. The bare command opens
the window without starting a request. With a question, the
[client](../crates/codenomad-client/src/btw.rs) prefixes `BTW_INSTRUCTIONS`
and posts `{prompt}` to `/workspaces/:id/instance/api/session/:sessionID/generate`.
The [proxy fixture](../packages/server-rs/src/opencode_proxy/p95_contracts_tests/session_contracts.rs)
checks that the session environment stays untouched and that a worktree
deletion in progress returns 409.

To diagnose an interrupted answer, check the
[window controller](../packages/rune-app/src/composer/btw.rs):

| What happened? | What remains? |
|---|---|
| A second `/btw` question was submitted while the first was pending. | The second question stays in the main composer. |
| The event stream disconnected during generation. | The window keeps the question and cancels the pending read. |
| The stream disconnected after the answer arrived. | The question and answer remain visible through reconnection. |
| The user switched conversations. | The window closes and resets. A late answer must match both the input scope and the workspace/session pair. |

### A reply arrives between polls

The `/btw` worker sends one answer, wakes the app and exits. If `try_recv()`
returns `Empty`, keep the receiver for the next poll. The worker can queue
the answer and close the channel before the current poll returns. Only
`TryRecvError::Closed` means the channel has closed with no answer left.
In the [side question fixture](../packages/rune-app/src/composer/p95_composer_tests/btw_and_floating.rs),
`empty-case` returns a reply containing spaces. That reaches the empty-answer
error, while a closed channel with no reply reports a failed request.

For `/undo`, follow the result into
[`SlashResult::Undone`](../packages/rune-app/src/composer/slash_builtin.rs).
On the same input scope and session, the client invalidates history and
checks the composer again. Compare these [command cases](../packages/rune-app/src/composer/p95_composer_tests/builtin_slash.rs):

- An empty, editable composer receives `Restore this prompt`.
- Typing `New question` while the session read is pending keeps that text.
- An empty field can still have an attachment, a recalled draft in reserve
  or a busy device picker. Each prevents the prefill.

For a changed session or revert boundary, see
[Undo and redo on a message](SESSION_RECOVERY.md#undo-and-redo-on-a-message).

## Did the Shell command run?

In the [Shell fixture](../packages/rune-app/src/composer/shell_mode_tests.rs),
send `echo once` with a skill attached. Try the same command in another tab
of the same window on the same project and session. The second Send is
blocked even while the first request is in flight.

1. [The composer](../packages/rune-app/src/composer/actions/send.rs) resolves
   pasted text, reserves the command under a fresh attempt ID and enqueues
   `Command::Shell`. A failed enqueue releases the reservation. The skill
   stays in the composer.
2. [`send_shell`](../crates/codenomad-client/src/recovery/receipts.rs) checks
   admission before starting the POST. [`prompt_shell`](../crates/codenomad-client/src/prompt_shell.rs)
   sends `{id, command}` to the session's `/shell` endpoint. A 204 confirms
   delivery. A 401 with `X-CodeNomad-Before-Dispatch: 1` rejects the attempt;
   an unmarked 401 leaves delivery uncertain.
3. [Reconciliation](../packages/rune-app/src/composer/actions/reconcile.rs)
   looks for a `shell` row with the attempt ID. Even a running row confirms
   delivery. Check the command's output and status separately.

Compare the two orders in [`CommandReceipts`](../packages/rune-app/src/composer/command_receipts.rs):

| First evidence | What happens next |
|---|---|
| `Unconfirmed` with an untouched composer | The command returns in Shell mode. The matching row releases the hold and clears the unchanged restored command. The skill remains attached. |
| Matching row while the POST is pending | The reservation still prevents a duplicate. A late `Unconfirmed` releases it without restoring the command. |

If the session has moved on, `observe_shells` can read a history window
around the attempt ID. It checks the history revision and backend fence
again before publishing evidence. Never retry a command solely because
its row is missing from the visible transcript.
