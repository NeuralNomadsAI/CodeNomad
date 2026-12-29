# Settings state, drafts and recovery

Part of [SETTINGS.md](SETTINGS.md).

## Which drafts return after turning restoration back on?

Use two desktop windows in one temporary profile. Turn **Restore previous
state** off in A, type a short unsent message in each window, then turn
restoration on in A. Let B finish applying the change and quit without
editing anything else. Both messages return:

- **A issued the command.** After a confirmed disable, the
  [store](../packages/rune-app/src/platform/storage/native/lifecycle.rs)
  removes old startup files before enabling restoration. The
  [workspace](../packages/rune-app/src/workspace/persistence/mutations.rs)
  then marks everything still open for saving.
- **B received a new generation.** An explicit clear also produces a new
  generation with restoration enabled. The
  [registry](../packages/rune-app/src/platform/storage/native/windows.rs)
  records whether the last clear ran while restoration was off. Only then
  does the policy report `reactivated`, and B marks its open content for
  saving once its old files are gone.

After an explicit clear with restoration on, B's unchanged revision
[suppresses the snapshot](../packages/rune-app/src/workspace/persistence/snapshot.rs)
even on exit. An edit made in B after it starts applying the clear lets it
[rejoin the restart list](SESSION_DRAFTS_RECOVERY.md#another-window-starts-the-clear).

The [two-window test](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
also covers a window that misses the disabled step, and a clear that lands
before B reads the reactivation result. B finishes the first policy before
starting the next one, so the later clear wins.

Turning restoration off then on saves what is still open, including content
that survived an earlier clear on screen.

### A notification arrives during a local change

If A loses its draft, trace the [watcher](../packages/rune-app/src/platform/window_restore.rs).
It can read the new generation while `restore-enabled.json` still says
`false`. The [restart test](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
queues that observation, confirms the local command, then delivers the final
policy. Check the message after reopening A without another edit.

Before removing files, the [store](../packages/rune-app/src/platform/storage/native/profile_policy.rs)
rereads both values. A stale notification leaves the live draft eligible
for saving. If the read fails, [writes stay blocked](../packages/rune-app/src/platform/storage/native/windows/tests.rs).
**Retry** applies the same policy again, because the watcher reports each
change once. It keeps the revisions of the first attempt, so text typed since
the clear is saved. If the window had already accepted that generation while
restoration was off, its content is marked for saving once the preference is
read again, through **Retry**, a repeated notification or the Settings switch.

Repairing an unreadable preference within the same generation reloads the
existing files. The [repair test](../packages/rune-app/src/workspace/persistence/tests.rs)
blocks a blank revision 8 from overwriting revision 7 during that read.

## Why did a file draft return after clearing startup state?

Follow `startup_state_card_renders_and_controls_native_persistence` in
the [desktop fixture](../packages/rune-app/src/settings/view/tests/palettes_startup.rs).
With **Restore previous state** enabled, the fixture puts the text `draft`
in an open editor for `a.rs`, then chooses **Clear saved startup state**.
Check the profile twice, without editing anything else:

| When | `state.json` | `workspace-file-drafts.json` |
|---|---|---|
| Clear succeeds and the window stays idle | Absent | Absent |
| The window quits normally | Absent | Contains `a.rs` and `draft` |

The [startup command](../packages/rune-app/src/settings/startup_state.rs)
passes the result to the workspace. [`apply_cleared`](../packages/rune-app/src/workspace/persistence/mutations.rs)
discards unopened saved drafts and marks the open edits dirty. Compare
the two revision checks:

- [`cleared_revision`](../packages/rune-app/src/workspace/persistence/snapshot.rs)
  suppresses the unchanged workspace snapshot even on exit.
- [`cleared_file_drafts_revision`](../packages/rune-app/src/workspace/persistence/file_drafts.rs)
  keeps the idle writer quiet. On [exit](../packages/rune-app/src/workspace/persistence/exit.rs),
  `flush_file_drafts` compares the live draft revision with `saved_file_drafts`
  and saves the open edits.

If a file edit arrives **during** Clear, its revision exceeds `base_drafts`.
That branch schedules a fresh save while the window is still open.
For a message with an attachment, follow the
[composer draft through restart](SESSION_DRAFTS_RECOVERY.md#trace-a-desktop-draft-through-restart).

### A closed web preview returns after clearing startup state

Check `preview_history_ok` in the [startup command](../packages/rune-app/src/settings/startup_state.rs),
then inspect the next `preview-history.json`. The [desktop fixture](../packages/rune-app/src/settings/view/tests/palettes_startup.rs)
starts with two histories. Clear removes the file. `ses_open` navigates
while Clear is running; after the window exits, the file contains only
that page's two addresses. [Persistence](../packages/rune-app/src/workspace/persistence/preview_history.rs)
compares the page's navigation with the revision recorded when Clear
started, so a visit made before the result arrives is still saved.
Closing the desktop window waits up to five seconds for that result before
[releasing the pages](../packages/rune-app/src/preview/session.rs).

The [preview host](../packages/rune-app/src/preview/history.rs) keeps the
history of each tab's page, including hidden and floating previews.
A successful clear, or disabling restoration with successful cleanup, also
drops the in-memory history of closed previews.
For another window, trace the [profile policy](../packages/rune-app/src/workspace/state/polling.rs)
through the [two-window fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs).

## Did Remote Access save the change?

In the [listening mode test](../packages/rune-app/src/settings/remote/tests/direct_access.rs),
the server listens locally. Save `all` and reopen Preferences while
the saved configuration read returns `503`. The restart notice still
reflects the confirmed change. Retry restores editing once the
configuration is readable again.

For a port or listening mode change, follow
[`set_direct_setting`](../crates/codenomad-client/src/settings/remote/direct_setting.rs).
If the PATCH loses its response or returns a server error, the client
reads `/api/storage/config/server?authoritative=1`. A matching value
confirms the save. An explicit server error message can remain as a warning.
The [running addresses](../packages/rune-app/src/settings/remote/direct.rs)
still come from the live server until restart.

If the server confirmed a change but the UI reports failure, check the
[direct access](../packages/rune-app/src/settings/remote/direct/sync.rs)
and [tunnel](../packages/rune-app/src/settings/remote/poll.rs) reply handlers.
An [empty poll](PROMPT_DELIVERY.md#a-reply-arrives-between-polls) leaves the
receiver in place. The worker can send its last reply and exit before the
next poll. Only a receive returning `Closed` indicates a drained channel.

## Which settings changed on the event stream?

At desktop startup, [the main window](../packages/rune-app/src/settings/appearance.rs)
waits for the initial appearance. If its own server is still starting or
has given its address but stopped answering, it draws after one second.
[Preferences](../packages/rune-app/src/settings/view/render.rs) shares that
decision. Check the [startup cases](../packages/rune-app/src/launcher/tests/selection_and_ui.rs)
with a slow server and an early failure. The timer follows the
[launcher](../packages/rune-app/src/launcher/mod.rs): when it is neither
booting nor holding a local host, a pending timer is cancelled. Selecting
a saved server can leave that host running. Once Config and State have
both arrived, later waits use the ordinary appearance path.

The [event fixture](../packages/rune-app/src/settings/preferences/tests/events.rs)
starts with English and system appearance. Opening the
[stream](../crates/codenomad-client/src/settings/watch.rs) marks both Config
and State for refresh. `take()` consumes those two flags. The fixture
drains the other opening notifications before attaching the main window
waker: a Telegram status refresh can also wake that window.

With Server settings inactive, follow the two subsequent events through
[`Preferences::poll`](../packages/rune-app/src/settings/preferences/sync.rs).
`storage.configChanged` triggers one authoritative read of `config/ui`
and the locale becomes `he`. `storage.stateChanged` reads `state/ui`
and the appearance becomes `dark`. Check the request path and the value
after each response.

## Which language choice survives a reconnect?

Select French, then German while the French save is in flight. In the
[reconnection fixture](../packages/rune-app/src/settings/preferences/tests/binding.rs),
the client reconnects to the same address and both connections identify
`fixture-profile`. The [language selector](../packages/rune-app/src/settings/general/view.rs)
still shows German.

1. [`bind`](../packages/rune-app/src/settings/preferences/mod.rs) checks the
   address, matching server identities and the new client's attestation.
   At the same address with `profile-b` in place of `profile-a`, the
   [document resets](../packages/rune-app/src/settings/preferences/document/mod.rs)
   and the unsent choice stays off the new server.
2. With the same verified server, the French write holds up
   [Config polling](../packages/rune-app/src/settings/preferences/document/runtime.rs).
   State can refresh independently. Once the write finishes, a fresh
   `GET /api/storage/config/ui` returns `fr`. The next patch sends `de`.

**If the save result is unknown**, compare
[`locale_display()` and `locale()`](../packages/rune-app/src/settings/preferences/appearance.rs).
In the [Retry fixture](../packages/rune-app/src/settings/preferences/tests/reconciliation.rs),
the patch for `he` and its confirmation read both return 503. A passive
refresh finds `en`. The selector keeps `he`, the saved value remains
`en` and the error stays visible. **Retry** reads again.
[`settle`](../packages/rune-app/src/settings/preferences/document/runtime/settle.rs)
clears the failed choice if it finds `he`, or queues another patch if it
finds `en`.

**On desktop close**, [`flush`](../packages/rune-app/src/settings/preferences/drain.rs)
shares the overall deadline and stall timeout across owners. In the
[close fixture](../packages/rune-app/src/settings/preferences/tests/flush.rs),
the language save and its confirmation read fail, yet State still saves
dark mode. Check each owner's snapshot: `flush()` returns `false` even
though the appearance change succeeded.

## Recovering a Config Files draft

Why can a draft become dirty on reconnect when the text stays the same?
The [editor](../packages/rune-app/src/settings/config_files.rs) compares
the draft with `original`. It tracks unconfirmed saves separately by file ID.
Follow the `locale` values in the [editor fixture](../packages/rune-app/src/settings/config_files/tests.rs).
It uses a mock YAML file to exercise the editor.

| Step | `original` | Draft | Dirty | Save unconfirmed |
|---|---|---|---|---|
| Load the initial text | `after-drop` | `after-drop` | No | No |
| Both PUT and the follow-up GET return 500 | `after-drop` | `saved-before-reconnect` | Yes | Yes |
| Restore the earlier text in the editor | `after-drop` | `after-drop` | No | Yes |
| Reconnect and confirm the submitted bytes | `saved-before-reconnect` | `after-drop` | Yes | No |

[`save`](../packages/rune-app/src/settings/config_files/io.rs) keeps the
resolved path and the payload after restoring any CRLF line endings.
On the same verified server, [`Read::Verify`](../packages/rune-app/src/settings/config_files/poll.rs)
can advance `original` and the file version while preserving the current
draft. Confirmation requires the same path and an existing file whose
[`contentHash`](../crates/codenomad-client/src/settings/config_files.rs)
matches the submitted bytes. A readback missing the path or hash
leaves the save unconfirmed.

Before investigating a failed save, distinguish the HTTP response from the
worker's reply. Config Files and [Memory](AGENT_MEMORY_PREFERENCES.md#did-the-memory-change-survive-a-lost-reply)
keep the receiver [after an empty poll](PROMPT_DELIVERY.md#a-reply-arrives-between-polls).
Only `TryRecvError::Closed` means the worker ended with no result left.
A queued `Saved` result advances the baseline even when the editor is hidden.

Compare three failures in the same fixture:

- `dirty online`: a 409 leaves the external edit intact and blocks Save.
  Reloading a dirty draft requires confirmation.
- `elsewhere`: the readback has the right bytes at `/other/config.yaml`
  instead of `/tmp/config.yaml`. The editor flags a conflict and keeps the
  write unconfirmed until a later read matches both.
- `partial-failure`: the server reports `config_file_partial_write`.
  The editor keeps the full draft and warns about a possible partial write.
  The mock server retained only the `locale:` prefix and a space.

## When a SideCar disappears after Delete

The tool disappears from Settings, yet its tab stays open and further edits
are blocked. Start with the response to `DELETE /api/sidecars/{id}`. The
[REST client](../crates/codenomad-client/src/sidecars.rs) treats a `502` as
uncertain: the server may have applied the deletion. A definitive refusal,
such as a `403`, ends the attempt without a confirmation read.

### Follow the next three reads

In the [partial catalogue fixture](../packages/rune-app/src/settings/sidecars/tests/audit.rs),
`audit_prefs_sidecar_partial_read_cannot_confirm_delete_or_prune_tabs` deletes
`bad`, receives a `502`, then observes these responses on the same server:

| Response to `GET /api/sidecars` | What Settings can display | What the read settles |
|---|---|---|
| `docs` and `bad` with port `65536` | Only `docs`. `parse_sidecar` rejects the out-of-range port. | `catalog.complete` is false. The cache parks the read, `listed()` returns `None` and the deletion stays unconfirmed. |
| `docs` and `bad` with port `4000` | Both tools. | The complete list still contains `bad`. A delayed deletion could still commit, so `mutation_blocked()` stays true and the read emits no removal. |
| Only `docs`, with every row valid | Only `docs`, just as in the first read. | The complete list confirms absence. Settings releases the hold and queues `SidecarRemoved` for `bad` with the owning backend. |

Two checks explain why identical visible lists can yield different actions:

- **Completeness.** [`catalog`](../crates/codenomad-client/src/sidecars.rs)
  keeps valid rows from a mixed response. A nonempty array with every row
  invalid fails the read. An empty array is a complete inventory.
- **Ordering.** [`reconcile_uncertain`](../packages/rune-app/src/settings/sidecars/mutations.rs)
  waits for a fresh read on the matching server. It compares the successful
  load sequence with the requested sequence, then calls
  [`confirmed_event`](../packages/rune-app/src/settings/sidecars/mod.rs).
  After a failed read or a conflicting result, confirmation requires a later
  successful read. A connection or stream generation change restarts that check.

For the reverse race, follow `audit_prefs_sidecar_recreated_during_refresh_stays_listed`
in the same fixture. A removal and then an update arrive for `docs` during a
refresh. The [cache](../packages/rune-app/src/settings/sidecars/cache.rs) keeps
the last event per ID. When applying an update to the returned catalogue, it
keeps the listed row if its `updatedAt` is equal or newer. In this example
the recreated tool survives.

### Trace the preview and the tab separately

[Settings polling](../packages/rune-app/src/settings/poll.rs) hands confirmed
changes to the [shell](../packages/rune-app/src/shell/mod.rs). For the host,
[`on_sidecar_removed`](../packages/rune-app/src/preview/sidecar.rs) releases
the active preview only when both the client ID and SideCar ID match.

[`close_unlisted_sidecar_tabs`](../packages/rune-app/src/workspace/state/tabs/sidecar.rs)
waits until the window is free. For host tabs it uses
[`listed_sidecar_ids`](../packages/rune-app/src/settings/sidecar_host.rs),
which requires a successful current host list with no read pending. The
[restored-tab fixture](../packages/rune-app/src/workspace/state/tests/tabs/sidecar.rs)
keeps a tab before the first successful read and closes it after a complete
empty list. For saved-server tabs, `update_remote_sidecar` records removal
against the matching remote server and tool ID. A later matching update can
clear that flag before tab closure.
