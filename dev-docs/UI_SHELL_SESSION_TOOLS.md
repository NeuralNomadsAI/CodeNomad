# UI shell session tools

Part of [UI_SHELL.md](UI_SHELL.md).

## Reading a session's context usage

In the [client fixture](../crates/codenomad-client/src/context_usage_tests.rs),
`ses_1` has `window.measured = 30250`, `estimatedTotal = 31000` and
`window.limit = 0`. Keep the measured prompt and the estimate separate.
Zero means the limit is unknown, so leave the percentage unset. The prompt
shrinks from 35,000 tokens at sequence 8 to 30,250 at sequence 9.
The signed `delta` is −4,750. Read the steps in the order received.

1. [`Backend::session_context_usage`](../crates/codenomad-client/src/context_usage.rs)
   requests `GET /api/workspaces/ws1/sessions/ses_1/context/usage` without
   query parameters. The [server](../packages/server-rs/src/sessions/context_usage/mod.rs)
   checks the ordinary session and its directory against the workspace,
   then requests `/api/experimental/session/ses_1/context/usage?topItems=1&includeText=false`.
2. The [projection](../packages/server-rs/src/sessions/context_usage/parse.rs)
   checks `data.sessionID` and builds the response from counters, sequence
   and compaction data. A bucket keeps its ID, token total and count, even
   for `unknown_bucket`. The [server fixture](../packages/server-rs/src/sessions/context_usage/tests.rs)
   includes prompt text, paths, item labels, model details and media.
   Check the returned JSON for their omission.
3. Before returning the counts the server rechecks the caller, endpoint,
   workspace, session placement and directory ownership. A move during
   the read can invalidate an otherwise valid response. A missing native
   route yields `501 unsupported` (`ContextUsageError::Unavailable`).
   A matching `SessionNotFoundError` on a native 404 yields `404 Session not found`
   (`SessionUnavailable`). Never substitute zero usage or fetch history
   to fill either gap.

In the conversation header, [`context_meter`](../packages/rune-app/src/shell/panels/header.rs)
keeps its gauge calculation and resting display while becoming a dialog trigger
([`context_meter_button`](../crates/rune-theme-codenomad/src/shell/header_tabs/indicators.rs))
when [`session_target`](../packages/rune-app/src/shell/session_target.rs) resolves
an active ordinary session. Opening or refreshing
[`context_inspector`](../packages/rune-app/src/shell/context_inspector/mod.rs)
starts one visible cancellable read under `platform::reads::cancellable` with no
background polling. Closing (`Escape`, close button, backdrop) or clicking
**Cancel** aborts the in-flight request without retaining another target's state,
and dismissing restores focus to `context-meter`. Switching sessions, backends,
or input scopes dismisses the dialog and fences late replies by generation,
connection, and session ID. The shared [dialog](../crates/rune-theme-codenomad/src/shell/context_inspector.rs)
separates the measured last prompt (`limit == 0` shown as **Unknown** without a
progress bar) from the estimated breakdown (preserving unknown bucket IDs in LTR),
shows cache and compaction counts, renders recent prompt and signed-delta steps
with Kit charts, distinguishes `Unavailable` from empty sessions, and maps all
errors to localized `contextUsage.*` strings.

For a late response, compare the two cases in the
[inspector fixture](../packages/rune-app/src/shell/context_inspector/tests.rs).
With generation 2 open, `poll` discards a buffered result from generation 1
even for the same session. A generation 2 request bound to `other-session`
also fails the target check. Both leave `data` empty.

## Exporting a session as JSON

Choose **Export conversation (JSON)** in the
[Command Palette](../packages/rune-app/src/shell/command_palette/mod.rs).
The [dialog](../packages/rune-app/src/shell/command_palette/export.rs)
captures the current input scope and session backend. Each opening starts
with **Partially redact sensitive data** checked. **Export** starts the
request with the chosen `sanitize` value.

Follow the [palette fixture](../packages/rune-app/src/shell/command_palette/p0_tests/session_export.rs)
through two exports of `ses-1`:

1. Clear the checkbox, choose **Export**, then cancel the native file
   picker. The server has already received `sanitize=false`. Cancelling
   at this point skips the file write.
2. Open the command again and accept the default. The request sends
   `sanitize=true`. The saved bytes include the message `outside-window`
   and the extra field in `info`. The file comes from the response,
   independent of the history loaded on screen.

**If the picker answers late**, check `pick_file` before tracing disk I/O.
The callback must match the pending picker token and the
[input scope](../packages/rune-app/src/screen.rs). The dialog and the
context inspector share [`matches_active_session_read_target`](../packages/rune-app/src/shell/session_target.rs):
the base URL, workspace, session and connection must still match.
The fixture renews the scope while the picker is open. Returning `stale.json`
leaves its original bytes intact. This check precedes the asynchronous
[file write](../packages/rune-app/src/platform/mod.rs).

On the web, a successful read leaves the bytes in `Phase::Ready`.
**Download JSON** starts the [browser download](../packages/rune-app/src/platform/web_attachment.rs)
from a user gesture and reuses those bytes. A `502` on a redacted read
keeps the dialog open with an error before either save path starts.

### Checking the server response

In the [server fixture](../packages/server-rs/src/sessions/export/tests.rs),
`ses_ok` belongs to `proj_alpha`. The caller omits `sanitize` from
`GET /api/workspaces/{id}/sessions/ses_ok/export`. The
[server](../packages/server-rs/src/sessions/export/mod.rs) sends
`sanitize=true` to OpenCode. The returned `info.location.directory` is
`/[redacted:session-directory:ses_ok]`. To establish ownership, the
server reads the live session before and after the export and checks the
directory and project against the original admission.

**Treat the file as sensitive.** Identifiers, permissions and `subpath`
can survive masking. The [parser](../packages/server-rs/src/sessions/export/parse.rs)
checks the session and project IDs, rejects a non-null `location.workspaceID`
and requires a `messages` array. A masked directory that reveals the
original path triggers `502`. Plaintext requires an explicit `sanitize=false`
and an exact directory match. Never retry a failed masked request in plaintext.

The server unwraps `data` and returns the CLI-compatible `{ info, messages }`
object as UTF-8. Preserve the bytes from
[`Backend::export_session`](../crates/codenomad-client/src/session_transfer.rs)
when writing the file. The [client fixture](../crates/codenomad-client/src/session_transfer_tests.rs)
checks both the unknown field `futureRoot` and the spelling `123.450`.
Re-serializing a parsed object can change that number's representation.

## Importing a session from JSON

**Import a conversation…**, beside the export in the Command Palette, sends a
file to the current project
([dialog](../packages/rune-app/src/shell/command_palette/import.rs)). It is
listed while the server advertises `session-import`, which `/api/meta`
withdraws once the connected OpenCode lacks
`POST /api/experimental/session/import`.

`POST /api/workspaces/{id}/sessions/import`
([server](../packages/server-rs/src/sessions/import/mod.rs)) takes the file as
its body and is admitted for server devices.

- Treat the file as untrusted. [`prepare`](../packages/server-rs/src/sessions/import/prepare.rs)
  rebuilds `info` from the ID, title, usage, outcome and dates, so its
  permissions, agent, model, project, folder, parent and metadata stay out.
  The conversation goes to the project's folder with the user's
  new-conversation permissions. A creation date CodeNomad cannot read, or a
  schedule carrier's ID or title, refuses the file.
- Messages are history. `assistant`, `compaction`, `idle`, `shell`, `skill`,
  `synthetic` and `user` are accepted; `agent-switched`, `model-switched`,
  `system` and `location-switched` are dropped; any other type refuses the file.
  Never pass through what OpenCode acts on:
  - message `metadata`, beyond a shell's `background` and a compaction's
    `keepID` and `recent` (system-role reminders, attached server paths);
  - a user file's source URI, and a tool file that is not a `data:` URI;
  - an assistant's `snapshot` (revert restores files from it), unfinished tool
    calls and a completed call's `jobID` (resumed after a restart);
  - a compaction holding a provider window (replayed verbatim).
- A conversation with that ID answers `409 exists`, with `openable` when this
  project may show it; messages another conversation holds answer
  `409 conflict`. Nothing is overwritten or retried.
- Once stored, the answer is `201`; `recorded: false` says CodeNomad could not
  note the permission rules it added, so the conversation keeps them and cannot
  be switched to Autonomous.
- Keep the native import route off the workspace relay.
- 32 MiB, two imports at a time; 60 s server write, 100 s client.

## Reading a session's background jobs

`GET /api/workspaces/{id}/sessions/{session}/jobs` ([server](../packages/server-rs/src/sessions/jobs/mod.rs),
[client](../crates/codenomad-client/src/session_jobs.rs)) lists non-shell
background jobs (`subagent`, `image`, `video`, `codemode`) for the active
session without accepting query parameters.

1. Before listing jobs, the server validates the session ID, rejects
   schedule carriers, verifies the ordinary session and its directory against
   the workspace, and requests `/api/experimental/job?sessionID={session}&descendants=false`.
2. The [projection](../packages/server-rs/src/sessions/jobs/parse.rs) verifies
   every row's `sessionID`, excludes `shell` jobs, drops previews, paths,
   commands, prompts, descriptions, agent/model metadata and child session IDs,
   and keeps only `{ id, sessionId, kind, status, title?, startedMs, completedMs?, progress? }`
   with finite optional progress fields and bounded strings (`2 MiB`, `256` jobs).
3. Post-I/O checks revalidate caller, endpoint, workspace, session placement and
   directory ownership. A missing native route maps to `501 unsupported`
   (`SessionJobsError::Unavailable`) and a matching `SessionNotFoundError` maps
   to `404 Session not found` (`SessionUnavailable`). Native
   `experimental.job.updated` events for non-shell jobs emit
   `WorkspaceEvent::SessionJobsChanged { workspace_id, session_id }` so UI
   consumers refresh on demand without permanent polling.

### Why the folded job count disappears

Open **Status → Background Jobs** for `ses_1`. This section
can be hidden or reordered independently of Background Shells. In the
[panel fixture](../packages/rune-app/src/shell/status_jobs/tests.rs),
the first GET returns an empty list. Fold and reopen the section.
The next GET returns `job_reopen`, a running image job. Fold again:
the header now shows a summary.

- **While folded**, a matching `SessionJobsChanged` clears the summary.
  The [status services](../packages/rune-app/src/shell/status_services.rs)
  also invalidate it on reconnect, including `online(false)` followed by
  `synchronized()`. [`mark_reconnected`](../packages/rune-app/src/shell/status_jobs/state.rs)
  clears a cached `Unavailable` error and resets the folded section to
  page zero. The fixture checks for zero GETs until expansion.
- **While expanded**, follow the burst fixture. Five matching events
  50 ms after a completed read lead to one GET once 250 ms have elapsed
  since that read. Four more events during the request lead to one
  follow-up after the next interval. A `503` keeps the previous rows;
  **Retry** changes `job_a` from running to completed. A `403` clears
  the rows and a `401` also starts sign-in recovery.

Reads require a visible, expanded, online section and use `Reads::visible`
with [`cancellable`](../packages/rune-app/src/platform/reads.rs). Hiding or
folding the section, pending placement and authentication loss cancel
pending reads.

### Can a late job list appear in another checkout?

Start with `job_s1` in the [session switch fixture](../packages/rune-app/src/shell/status_jobs/tests.rs).
The first GET for `ses_1` in `/repo` returns one running subagent.

1. **Before the next poll**, keep `ses_1` and change `session_directory`
   to `/repo-other`, then to `None`. Both hide `job_s1`. The
   [view](../packages/rune-app/src/shell/status_jobs/view.rs) checks the
   [active session target](../packages/rune-app/src/shell/session_target.rs)
   before displaying rows. [`same_checkout_scope`](../packages/rune-app/src/shell/status_jobs/state.rs)
   compares the directory exactly, alongside the server base, connection,
   workspace and session.
2. **Switch to `ses_2`.** The section collapses and clears its snapshot.
   Expect zero GETs until expansion. Expand, accept the request and switch
   to `ses_3` before replying with `job_stale_session`.
3. **Move the location.** Expand again, accept the `ses_3` request and
   call `location_moved` before replying with `job_stale_location`.
   After each late reply attempt, the section must stay collapsed with
   an empty snapshot. The final `http.quiet()` checks for an extra request.

`reset_scope` advances the generation and drops the pending read. The
client may close the socket before the fixture writes either late reply.
The [HTTP fixture](../packages/rune-app/src/files/test_http.rs) uses
`try_reply` for those two attempts and requires `reply` to succeed for
the initial list. For a result already in the channel, inspect `still_current`
in `apply_poll`: publication requires the same generation and checkout
with the section still visible and expanded.

### Finding the last job

The [page calculation](../packages/rune-app/src/shell/status_jobs/model.rs)
slices the sorted snapshot locally. In the 256-job fixture, page one shows
`job_000` and 31 other rows. Activate **Next page** six times, then press
**Enter** on it once more. Page index 7 displays `job_255` on page eight.
**Previous page** moves back within the same snapshot.

The [rows](../crates/rune-theme-codenomad/src/status_panel/jobs.rs)
show a progress bar only for a determinate ratio and an ETA only while
running. Hover, keyboard focus, **Enter**, **Space** or a tap reveal
bounded details. The touch fixture retains the same overlay state across
frames so the second tap can dismiss the details. For shell output,
follow [Background Shells](UI_SHELL.md#following-a-background-shell).

### Stopping a job

A running row carries a Stop button when the list reports `canCancel`
(OpenCode declares job cancellation). It sends `{ "id": job }` to
`POST /api/workspaces/{id}/sessions/{session}/jobs/cancel`
([server](../packages/server-rs/src/sessions/jobs/cancel.rs)). OpenCode cancels
any job by ID, so the server first reads that session's own list with the same
admission and ownership checks, and names to OpenCode only a job running there;
otherwise it answers success without a request. OpenCode tells the conversation
that its job was cancelled. The section then reads the list again and shows the
reported state. A failed request shows an error until that job has ended or
another stop is asked; a refused authentication reads nothing more.
