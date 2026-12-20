# Did OpenCode receive the prompt?

Send a message with an attachment, lose the connection, then reopen the conversation.
The text and file can be back in the composer in two different situations. A definite
refusal lets the user send again. An uncertain delivery blocks another ordinary prompt:
OpenCode may already be acting on the first one.

Follow one ordinary prompt in an existing conversation. Keep the server, workspace,
session and attempted message ID together throughout the trace. The same text can
belong to two independent drafts. Slash commands and Shell use [separate receipts](SESSION_RECOVERY.md).

## From Send to the native request

1. **Can this conversation accept input?** In [the composer](../packages/rune-app/src/composer/actions/send.rs),
   `can_send` checks the draft and `session_accepts_input` checks the live binding.
   For example, a pending permission change or an unconfirmed worktree placement
   blocks Send. A disconnected event stream can still leave HTTP usable.
2. **Which message?** `send` allocates [the message ID](../crates/codenomad-client/src/prompt.rs)
   before submitting `Command::Prompt`. Once `enqueue_input` accepts it, `PendingSend`
   keeps the original edit and attachments while the editor becomes available for
   another draft. `Steer` adds an optimistic user row. `Queue` leaves the transcript
   alone until the service publishes the message.
3. **Can the transport still send?** The [command consumer](../crates/codenomad-client/src/recovery/transport/commands.rs)
   passes the attempt to [`send_prompt`](../crates/codenomad-client/src/recovery/receipts.rs).
   The client bounds the encoded body, synchronizes session instructions separately
   and checks admission again. [`send_encoded_prompt`](../crates/codenomad-client/src/backend/prompt.rs)
   posts to `/workspaces/:id/instance/api/session/:sessionID/prompt` with the session
   directory when known.
4. **Can the server forward it?** The [instance proxy](../packages/server-rs/src/opencode_proxy/mod.rs)
   binds the request to the workspace and daemon. [Body validation](../packages/server-rs/src/opencode_proxy/mutation/body.rs)
   checks the prompt and access to attached files. [Pre-send checks](../packages/server-rs/src/opencode_proxy/mutation/pre_send.rs)
   recheck the session and the validity of those access decisions, apply the [session environment](SESSION_ENVIRONMENT.md),
   synchronize memory and account selection, and refresh permissions as needed.
   [Dispatch](../packages/server-rs/src/opencode_proxy/dispatch.rs) rechecks ownership
   before `gate.try_dispatch()`. Once dispatch wins, [the write can continue](../packages/server-rs/src/opencode_proxy/proxy_write.rs)
   even if the caller disconnects. The environment PUT and the prompt POST are
   separate writes. Count the POST when investigating duplicate prompts.

### Two places a prompt can wait

| Where | How to recognize it | What happens next |
|---|---|---|
| Local command channel | `queued_input` holds one submission because the channel is full. Even a `Steer` prompt can wait here. | `poll_queued_input` retries only on the same channel for up to ten seconds. A timeout or channel replacement rejects the waiting attempt locally. |
| OpenCode inbox | `follow_up_delivery` selects `Queue` while the conversation is running. The alternate action reverses the configured choice. | The client still sends a POST. A matching [inbox item](../packages/rune-app/src/chat/queue/sync.rs) can confirm delivery before the prompt appears in history. |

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
If confirmation never arrives, follow [Keep as draft](SESSION_RECOVERY.md):
after the local POST settles, the user can request an exact message lookup and
a fresh activity check. Only a matching missing-message result followed by an
idle session releases the hold through this action. Never automatically replay the prompt.
