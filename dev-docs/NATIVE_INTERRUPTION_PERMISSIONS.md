# Native interruption recovery and permissions

Part of [NATIVE_INTERRUPTION_UX.md](NATIVE_INTERRUPTION_UX.md).

## Pending recovery

`GET /api/workspaces/:id/pending-requests` uses
`packages/server-rs/src/sessions/pending.rs`.
The query requires at least one `directories` value; each
`optionalDirectories` value must also appear in `directories`.
Pending requests live in OpenCode's memory only, so
`packages/server-rs/src/sessions/pending/native.rs` reads them through
OpenCode's routes: `GET /api/debug/location` names the loaded Locations, then
`GET /api/form` and `GET /api/permission/request` list each loaded Location
whose directory was requested. A directory that is not loaded has empty queues
and is not asked, which would load it. A Location that closes between the two
steps is loaded again by its list reads. The loaded list omits `workspaceID`:
requests of an OpenCode workspace, whose conversations CodeNomad does not show,
are not listed.

All reads of an answer share a two-second deadline, 16 Locations at a time.
A directory is `error` with reason `unavailable` when one of its reads fails,
misses the deadline, answers for another Location, breaks the
`contracts/pending.json` shape or exceeds 1,024 Forms or permissions; other
directories keep their coverage. Two identical loaded rows (they differ by a
`workspaceID` the public routes omit) make the directory `not-owned`. The
whole answer is 503 when the loaded list cannot be read, more than 64
Locations match or the queues exceed 4 MiB.

The broker verifies registered-only checkout ownership, connection and deletion
scope before and after native I/O. Only validated directory reads establish
queue coverage for clearing pending requests. Fresh filesystem proof of a
missing or outside path can mark an optional historical candidate `excluded`,
leaving its queue uncovered. Indeterminate ownership is a directory error.
The broker rechecks the exclusion proof after native I/O and reports a
directory error if it changed. Missing required candidates and partial reads
preserve uncertainty. For its inventory-derived global Form scan, the client
uses the service directory where supplied and skips worktrees marked
`nestedFolderMissing` (`crates/codenomad-client/src/agent_api/forms.rs`).

`crates/codenomad-client/src/agent_api/pending_scan.rs` batches and rotates
worktree coverage, subdividing failed batches within time and concurrency
bounds; a 503 with code `timeout` ends the sweep instead of splitting. When
the route is unsupported (404, 405, 501 or `supported: false`),
the client's Form path tries ordinary scoped lists for up to 16 directories per
sweep; failed snapshots retain incomplete coverage. With no candidate inventory
it can make a best-effort default-scope Form read. These fallback reads supply
Form coverage. Rune keeps uncovered queues and form drafts and uses bounded
follow-ups for incomplete project scans.

### The dock is empty but the active tab still cannot close

After signing in again, follow the [active tab check](../packages/rune-app/src/workspace/state/tabs/close.rs)
to [`Ui::navigation_blocked`](../packages/rune-app/src/agent/mod.rs).
A dirty Form field or a nonempty denial reason can block closing even
when both request lists are empty.

In the [recovery tests](../packages/rune-app/src/agent/external_form_reconcile_tests.rs),
type `unfinished` in the child session's Form `q` or in the denial reason
for permission `p`. Both examples use `/wt/sub`.
[`reauthenticate` and `rebind`](../packages/rune-app/src/agent/session.rs)
retain the edit and its owner while clearing the lists.
For a conversation switch, trace the same owner and directory through
[`SavedDrafts`](../packages/rune-app/src/agent/drafts.rs).

Compare three results in [`apply_forms_with_authority`](../packages/rune-app/src/agent/forms_sync/apply.rs):

| What the scan returns | What happens to `unfinished` |
| --- | --- |
| An empty result for `/repo` | The edit still blocks closing. |
| The request returns in `/wt/sub` | The editor keeps the text. |
| A scan covering `/wt/sub` omits the request | The edit is removed and this block clears. |

Check which requests the scan covered. For a Form, a direct scan of the
[owning session](../crates/codenomad-client/src/agent_api/types.rs)
also counts. For the restored denial reason in this example, check
`external_permissions_known` and the saved directory against
`scanned_global_directories`. A Form-only read leaves the reason pending.

## Transcript history

The completed question card reads native input and `metadata.answers`
(`packages/rune-app/src/chat/tools/question.rs`). Durable permission receipts
are separate read-only annotations. Rune appends per-message receipts only
to assistant rows, outside tool rendering; the session-level disclosure holds
unanchored receipts. Message copy, search and speech use native message bodies
and parts, separate from the annotations
(`packages/rune-app/src/chat/reading/anchor.rs`).
Other Forms are presented through the request dock. Session questions also get a
card in [Direct](DIRECT_CHANNEL.md#answering-a-native-question).

`packages/server-rs/src/sessions/receipts.rs` stores snapshots and settlements
in atomic per-request records under `permission-receipts`. The namespace hashes
the backend OS tag, the native configuration discovery path (normalized on
Windows) and the Basic credential fingerprint. The stored request is limited
to request/session IDs, resources,
optional action and message, and optional source message/tool-call IDs.
Settlement adds decision, provenance, resolution time and an optional reason.
Keep raw native metadata and permission diffs out of the durable record.

A durable decision requires an observed native settlement event or a
CodeNomad-confirmed reply. A native event can create a minimal record with
`native` provenance before a request snapshot is available; a late snapshot
with an action can enrich it and anchor it to its source message when known.
Confirmed replies retain the submitted reason when present. Rune labels
`yolo` receipts **Automatic decision**
(`packages/rune-app/src/chat/receipts/view.rs`). Saved Always Allow rules
record policy; receipts identify the decision that settled a particular
request.

Stored text is capped at 4,096 UTF-16 units and resources at 64. Owned reads
scan up to 500 records to return up to 100 receipts per page; an empty page
may carry a cursor. Receipt removal requires an observed `session.deleted`
event with at least one recipient and a current native endpoint.

Reconnect enumerates loaded Locations, checks registered ownership and
captures snapshots only for requests still in the permission queues.
Receipts for deletions missed during disconnect remain on disk
(`packages/server-rs/src/sessions/receipts/recovery.rs`).

### Why did the decision count drop after switching tabs?

**Session permission decisions** counts the unanchored receipts currently
loaded in the [session disclosure](../packages/rune-app/src/chat/receipts/view.rs).
Follow `ses_fixture` in the [receipt tests](../packages/rune-app/src/chat/receipts/tests.rs):

1. The first `unanchored=true` read returns `one` and cursor `page-b`.
   **Load more decisions** follows that cursor and adds `two`. The count is 2.
2. Hide the tab. A [receipt change](../packages/rune-app/src/chat/events/workspace.rs)
   with `message: None` marks the session list dirty. The hidden tab
   consumes the event without starting a request.
3. Return to the conversation. The automatic read starts at page one,
   without a cursor. Both receipts remain visible until the response
   replaces the list with `one` and a new cursor, `page-c`. The count is 1.
4. Choose **Load more decisions** again. Only now does the client request
   `page-c`. The count returns to 2 and the next cursor is `page-d`.

On [reconnect](../packages/rune-app/src/chat/events/connection.rs) every
tracked scope becomes dirty. [`Receipts::poll`](../packages/rune-app/src/chat/receipts.rs)
discards results overtaken by invalidation and refreshes visible scopes
through the background read queue. An off-screen message can wait until
its row returns. First pages replace the list; subsequent pages append
previously unseen request IDs.

Check `next` even on an empty page. In the ten-page fixture `page-8`
returns no rows and points to `page-9`. Following that cursor adds
`receipt-128`, the 129th decision, and ends pagination.

## Conversation permissions

`GET`/`PUT /api/workspaces/:id/sessions/:sessionId/permission-mode` reads or
sets `{ mode: "autonomous" | "supervised" }` for the root of an owned
conversation family; a fork starts a separate family. A subagent response
includes `rootSessionID`. OpenCode evaluates and settles the session's ordered
native `permissions` rules for every client. CodeNomad sends explicit
decisions and manages only its own rule block.

**Status → Permissions** shows the resolved root's mode for the family,
including on a child. A mode change writes only that root. The buttons and
folded icon share the confirmed value. The panel reads on visible demand,
native `session.permissions` and reconnect, and coalesces invalidations.
Writes retain the last confirmed value while settling and use authoritative
readback. A failed read or disconnect revokes edit authority until recovery.
After a lost PUT acknowledgement, Rune reconciles with a GET even while the
panel is hidden. Never replay the PUT to settle it. If the GET fails,
ordinary sends stay blocked until readback succeeds. **Reload permissions**
schedules another GET
(`packages/rune-app/src/shell/status_permissions.rs`,
`packages/rune-app/src/composer/actions/send.rs`).

Supervised appends `ask` for `edit *` and `shell *`, then projects matching
configuration rules in native order, followed by the session's own matching
rules. Projection preserves `deny` and `ask` and converts `allow` to `ask`.
Home-relative configuration edit resources requiring native expansion fail
closed. Matching project Always Allow approvals can still settle an `ask`;
other actions retain their native rules.

The backend records an exact contiguous owned span and session identity.
An Autonomous write removes only that span. A fork that retains an inherited
Supervised block after removal returns `supervised`. For a fork with only an
unverified copied Supervised block, the change to Autonomous returns HTTP 409
`PERMISSION_BLOCK_UNVERIFIED` and preserves the native rules. An explicit
Supervised write may append a separately identifiable block. A verified root
fork copy can be rewritten or removed.
Child-copy verification checks the immediate parent or direct fork source;
a fork also requires that source untouched since the copy. Verification needs
neither Git nor an open project (the folder is then proven under the server's
root). The conversation's project must be the one OpenCode gives its folder,
except `"global"`, which the folder alone places; a `"global"` copy is verified
only in its source's folder.
Verified copies in children or unowned forks permit additive deny refreshes
while preserving the stored rules. A new child of an existing subagent can
therefore inherit that subagent's rules after the root's mode has changed
(`packages/server-rs/src/sessions/permission_mode/routes.rs`,
`packages/server-rs/src/sessions/permission_mode/observed.rs`).
Mode writes, refresh and proxy permission PATCH use a per-session lock and
fresh reads. The backend confirms a replacement only when a fresh native read
matches the entire intended array, including when the PATCH acknowledgement
is lost. A refresh records the old and proposed blocks before dispatch and
retains both until readback confirms the replacement. Independent native
clients can still write between the read and whole-array update
(`packages/server-rs/src/sessions/permission_mode/mod.rs`).
On `session.deleted`, the backend locks the session and removes its private
permission-mode records only after a live native session read returns a
404 with `SessionNotFoundError` and the matching `sessionID`
(`packages/server-rs/src/sessions/permission_mode/observed.rs`,
`packages/server-rs/src/opencode/mod.rs`).

CodeNomad refreshes known blocks before forwarding prompt, command or shell
sends, and, in open projects, after native connection, configuration or
permission events.
If it cannot identify an owned Supervised span, the send can proceed under
the existing native rules. A failed additive refresh on a fork also allows
the send to proceed if a fresh target read succeeds. Unchanged rules require
no write (`packages/server-rs/src/sessions/permission_mode/mod.rs`).

`ui.settings.newConversationPermissions` defaults to Autonomous and applies
to eligible root creation through the proxy
(`packages/server-rs/src/opencode_proxy/mutation/body.rs`) and the Images
broker. For Images Open/New, the fixed RPC helper supplies the Supervised
rules when configured (`packages/server-rs/src/sessions/pruning_panel.rs`).
Coordinator conversations created for a Mission
(`packages/server-rs/src/missions/engine/open.rs`) allow Code Mode and the
Mission tools, independent of `ui.settings.newConversationPermissions`. Forks
keep native copied rules.
The ownership, projection and event code is in
`packages/server-rs/src/sessions/permission_mode/`.

## Saved project permission rules (read-only)

`GET /api/workspaces/:id/permission/saved[?directory=…]` reads the OpenCode
project's saved **Always Allow** rules even with no conversation selected.
The [server](../packages/server-rs/src/sessions/saved_permissions/mod.rs)
uses a dedicated route outside the generic proxy allowlist.
The route is admitted for remote `GET` requests in
`packages/server-rs/src/auth_types/paths.rs` and returns `Cache-Control: no-store`.

### Does an empty list mean the project has no saved rules?

Check `projectId` alongside `items`. In the [server tests](../packages/server-rs/src/sessions/saved_permissions/tests.rs),
the first read returns `psv_1` for `edit` on `src/*`. The next read returns
`{"projectId":"proj_alpha","items":[]}`. Both reads identify the same
[native project](WORKTREE_SESSION_PLACEMENT.md#shared-model-explicit-user-choice),
which independent clones can share. An empty list describes that project.

Compare three outcomes before interpreting the result:

| What the server observed | Response | Client outcome |
|---|---|---|
| An ordinary folder without Git resolves to `dir_a1b2c3d4e5f6` in the fixture | `200`, including the `notes.md` rule | `SavedPermissions` with that `project_id` |
| The workspace closes during the read | `404` with `Workspace not found` | `WorkspaceUnavailable` |
| The native saved-rules endpoint returns `404`, `405` or `501` | `501` with `unsupported` | `Unavailable` |

The [client tests](../crates/codenomad-client/src/agent_api/tests/saved_permissions_tests.rs)
also cover a missing CodeNomad route: a plain `404 Not Found` maps to
`Unavailable`. Keep these errors distinct from a successful empty read.

### Checking the scope of a read

- Strict query parsing rejects empty `&` segments, malformed `%` escapes,
  invalid UTF-8, unknown/duplicate keys, or control characters (`400`), and
  rejects any `projectID`, `project`, or workspace override (`403`). Omitting
  `directory` targets the workspace root; supplying `directory` requires live
  ownership proof (`worktrees::owns_proof`) bounded by the 12 s route budget,
  principal cancellation, and workspace closure, and never falls back to the
  root on refusal.
- The server resolves the non-empty `project.id` from native `GET /api/location`
  for the admitted directory, verifies scoped canonical identity for `directory`,
  `project.directory`, and `project.canonical` (requiring shared Git common
  directory ownership whenever `project.directory` or `project.canonical`
  differs from the admitted checkout, plus Git project-ID consistency on linked
  worktrees), and passes that explicit `projectID` to `GET /api/permission/saved`
  (avoiding OpenCode's unfiltered listing when `projectID` is empty).
  An empty native ID fails with `502` and records zero requests to the
  saved-rules endpoint. The `"global"` ID lists like any other: its rules apply
  to the folder that resolves to it.
- Every returned row is validated against the resolved `project.id`; mixed or
  malformed rows fail the full request (`502`). Responses are capped at 2 MiB
  and 2,000 items (`413`, `code: "too_large"`), with no silent truncation.
  Upstream `404`/`405`/`501` maps to `501` (`code: "unsupported"`), distinct
  from `503` temporary unavailability and `404` `"Workspace not found"`.
  Post-I/O TOCTOU checks revalidate principal, native endpoint, workspace record,
  directory ownership proof, and any shared Git checkout ancestry before
  returning `{ projectId, items }`.
- [`Backend::saved_permissions`](../crates/codenomad-client/src/agent_api/saved_permissions.rs)
  accepts an optional directory. Inspect `classify_status` for HTTP failures
  and `decode_saved_permissions` for malformed successful responses.

### Moving a conversation while saved rules reload

Open **Status → Permissions → Always Allow rules**. In the
[launcher fixture](../packages/rune-app/src/shell/status_permissions/tests/saved_rules.rs),
the folded, idle section skips target resolution and sends no request.
Pressing **Enter** uses [`Launcher::project_backend`](../packages/rune-app/src/launcher/mod.rs)
to read `/api/workspaces/owned/permission/saved` without `directory`.
The `edit` rule for `src/*` appears even with no conversation selected.

Now follow `saved_rules_target_exact_worktree_cancel_on_fold_and_isolate_late_responses`
in the same file. The conversation `ses_wt` starts in `/repo/wt-feature`.

1. **Expand, fold, reopen.** The first GET includes the worktree directory.
   Folding the section disconnects that request. Reopening starts a new
   read and shows `psv_wt1`, the `shell` rule for `cargo test`.
2. **Choose Reload saved rules**, then change the conversation directory
   to `/repo/wt-next` while Git still points at `wt-feature`.
   [`session_checkout`](../packages/rune-app/src/git/binding.rs) requires
   matching server, connection, workspace, session and directory.
   [The view](../packages/rune-app/src/shell/status_permissions/saved.rs)
   shows loading in place of `psv_wt1` even before the next poll.
   `apply_poll` drops the old receiver and waits for Git to catch up.
3. **Check the next request.** It names `/repo/wt-next`. Both worktrees
   resolve to `proj_wt`. `BoundTarget::matches` compares the directory,
   backend URL, workspace and connection. Only `psv_wt2` (`edit` on
   `docs/*`) appears. A late reply to the abandoned reload cannot add
   `psv_stale`.

Pending selection or placement holds the read. A removed checkout shows
**Project is no longer available.** Never retry at the root on a mismatch,
removal or revoked connection. A failed read clears the displayed rules.
The [poller](../packages/rune-app/src/shell/status_permissions.rs) routes
`401` through `shell::handle_unauthorized`. `Forbidden` uses a generic
access-denied message. Keep failures distinct from a confirmed empty list.

Each request uses `Reads::visible` and `platform::reads::cancellable`.
The [virtualized list](../crates/rune-theme-codenomad/src/status_panel/saved_permissions.rs)
supports up to 2,000 rules, keyboard, touch and RTL. Reading rules leaves
the conversation's permission mode and its `settling()` state unchanged.

The [isolated Rust fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) cover
permission routes, child and fork copies, and native events
(`test:native:session-permission-mode`), and receipt recovery at initial
attach, after a native SSE reconnect and after backend restart
(`test:native:permission-receipts`).
