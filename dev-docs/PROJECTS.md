# Projects and tabs

## Opening a local folder

Open the same folder in two desktop tabs. They share the directory and
its OpenCode conversations. Each tab owns a separate CodeNomad workspace,
so closing one can release its server record while the other stays open.

1. **Reserve a tab.** After a folder selection,
   [`open_path`](../packages/rune-app/src/launcher/projects.rs) calls
   [`prepare_open`](../packages/rune-app/src/workspace/state/lifecycle.rs)
   to use an empty tab or append one. The client sends `path` and a new
   `requestId` in [`POST /api/workspaces`](../crates/codenomad-client/src/catalog/projects.rs).
2. **Verify the directory.** [The server](../packages/server-rs/src/workspaces.rs)
   authorizes the canonical path, checks for deletion in progress and
   [acquires OpenCode](OPENCODE_RUNTIME_SETUP.md#opening-a-workspace).
   It passes that path as `location[directory]` to `GET /api/location`.
   The returned directory must resolve to the same folder. The server
   checks the path again before allocating the workspace UUID.
3. **Adopt the workspace.** Rune reads the first page of
   [root sessions](../crates/codenomad-client/src/catalog/sessions.rs).
   In [`Reply::Opened`](../packages/rune-app/src/launcher/reply.rs),
   `opening.adopt()` transfers ownership to the tab and schedules release
   of the creation claim. `finish_opened` connects the project with no session
   selected. The [empty project view](../packages/rune-app/src/chat/view.rs)
   supports file previews and keeps a draft under `NO_SESSION_DRAFT_ID`.
   [First Send](PROMPT_DELIVERY.md#first-send-in-a-project-without-a-selected-conversation)
   creates and binds the conversation.

| Identifier | Owner | Scope |
|---|---|---|
| Tab `key`, `occurrence` | Rune window ([`workspace/mod.rs`](../packages/rune-app/src/workspace/mod.rs)) | Tab slot and per-folder ordinal |
| `requestId` | Rune `Openings` ([`opening.rs`](../packages/rune-app/src/platform/opening.rs)) | Pending creation, cancel, and release claim |
| Workspace `id` (UUID) | `codenomad-rs` ([`workspaces.rs`](../packages/server-rs/src/workspaces.rs)) | Logical occurrence and `/workspaces/{id}/instance` scope |
| `location.directory` | OpenCode daemon | Canonical native Location validated at open and bind |
| Session `id` | OpenCode daemon | Conversation identity; unset while using `NO_SESSION_DRAFT_ID` |

Compare [workspace creation and cleanup](../crates/codenomad-client/src/catalog_tests/workspace_lifecycle.rs)
with [cancellation before the server replies](../packages/rune-app/src/platform/opening.rs).
If a workspace record arrives after cancellation, cleanup still needs to
release that specific record. For a successful open, the
[preview fixture](../packages/rune-app/src/files/view/tests/project_preview.rs)
opens a file and returns to the project without creating a conversation.

## Moving a conversation to another worktree

Suppose `ses-1` is idle on `root` and has a child outside the visible session
list. Pick `wt-new` in the composer worktree selector. Picking a checkout in Files
([`browse`](../packages/rune-app/src/git/view/worktrees.rs)) changes only the
browsed tree (`ui.slug`) and leaves `session_slug` intact; the composer selector
([`session_worktree`](../packages/rune-app/src/git/view/worktrees.rs)) relocates
the conversation family.

1. **Snapshot and dispatch.** When `can_place` and `placeable` pass, `start_place`
   runs [`move_family`](../packages/rune-app/src/launcher/placement.rs). It reads
   exact placement (`bind_session_placed`), finishes the paginated project
   inventory to capture the child, and checks worktrees. If the whole family
   is already on `wt-new` or `ses-1` moved to a third checkout, it skips the mutation.
   Otherwise it sends one `POST .../sessions/ses-1/worktree` via
   [`place_session`](../crates/codenomad-client/src/git/worktrees.rs); see
   [moving a split family](WORKTREE_FAMILY_TRANSACTIONS.md#moving-a-split-family-across-worktrees)
   for server checks and rollback.
2. **Classify the reply.** `place_session` validates `worktreeSlug`,
   `rootSessionId` and `sessionIds`. A valid 2xx reply or a 4xx
   [`Refusal`](../crates/codenomad-client/src/git.rs) with a message (except
   `408`) marks the POST `answered`. A `408`, `5xx`, transport drop or truncated
   success body leaves `answered` false.
3. **Reconcile or hold without replay.** An answered reply triggers read-only
   checks of inventory, placement and activity. An uncertain reply or a failed
   check leaves the family on hold on that server. The composer shows
   [**Retry**](../packages/rune-app/src/composer/view.rs) once
   [`can_reconcile_placement`](../packages/rune-app/src/git/placement.rs)
   passes. The button stays disabled while the launcher is busy, including
   during the session list refresh after worktree creation. Retry reads the
   family's actual placement and [releases the hold](../packages/rune-app/src/launcher/reply.rs)
   even if the conversation stayed in its original checkout. Never automatically
   replay `POST .../worktree`. If another window receives
   `session.moved`, follow [rebinding](SESSION_LIFECYCLE_RECOVERY.md#rebinding-after-a-worktree-move)
   separately from this request's outcome.

See tests for
[Files vs placement](../packages/rune-app/src/git/tests/worktrees_and_placement.rs),
[reply timeouts](../crates/codenomad-client/src/git/tests.rs) and
[uncertain holds](../packages/rune-app/src/shell/worktree_dialogs/tests/placement.rs).

## Agent conventions

### Remote opening ownership

**Settings → Servers → Open** hands the saved profile and its binding to the
owning Rune window. That window checks that `multiBackend` and the saved
destination still allow it and acknowledges the handoff. Browse uses the
active empty tab, the first available empty tab in strip order, or a fresh
tab. Reselecting the same profile keeps its opening; changing the
address, TLS or SSH policy revokes the old browsing connection
(`packages/rune-app/src/settings/servers.rs`,
`packages/rune-app/src/launcher/saved_server.rs`,
`packages/rune-app/src/workspace/state/tabs.rs`).

Restoring an unopened tab keeps the original descriptor, drafts and tab
position while the launcher validates the saved backend and installation.
For a tab without cached state, [activation](../packages/rune-app/src/workspace/state/tabs/activation.rs)
can reuse a background opening on the same connection. Otherwise
[`restore`](../packages/rune-app/src/launcher/projects.rs) requests a new
occurrence. Both paths try the saved conversation first. A `SessionMissing`
result allows a lookup of the saved fallback parent.
[Pending creation](../packages/rune-app/src/platform/opening.rs) tracks each
request ID and revokes an obsolete opening against the original backend.
An unattached record is released; transferred ownership goes to the tab.
Uncertain creation is reconciled through its original request.

#### Retry fails but reopening the folder works

Record the saved profile, `serverId`, workspace ID and session ID before
disconnecting. Two tabs on the same folder can have different workspace IDs.
In the client's traffic, compare these two requests on the
[same relay](../crates/codenomad-client/src/settings/servers/relay.rs):

```text
GET /api/backends/{profileId}/api/workspaces
GET /api/backends/{profileId}/workspaces/{id}/instance/api/session/{sessionID}
```

In the [relay test](../packages/server-rs/src/previews/backend/tests/pinned_tls_pairing.rs)
the profile is `pinned`. An unprefixed `GET /api/workspaces` on the host
lists the host's own projects.

1. **Which Retry?** [`workspace-retry`](../packages/rune-app/src/shell/mod.rs)
   retries [window persistence](../packages/rune-app/src/workspace/persistence/snapshot.rs)
   and [re-enables saved-server restoration](../packages/rune-app/src/workspace/state/lifecycle.rs).
   Once the window is ready, `resume` can reactivate an unopened or
   background-only tab. That can create a workspace as described above.
   For an open conversation, follow [`connection-retry`](../packages/rune-app/src/shell/panels/header.rs)
   into [`retry_connection`](../packages/rune-app/src/chat/connection.rs).
   A permission mode write blocks this click.
2. **Did the same server return?** When an installation ID is expected,
   [`connect_with`](../packages/rune-app/src/launcher/saved_server/connect.rs)
   checks it before publishing `SavedServerConnected`.
   Follow that [reply](../packages/rune-app/src/launcher/reply.rs) into
   [`apply_connected_with_meta`](../packages/rune-app/src/launcher/poll.rs).
   [`renew_connection`](../packages/rune-app/src/workspace/state/lifecycle.rs)
   checks the base URL and installation identity before updating a tab's client.
3. **Did the old workspace survive?** In the [inventory test](../crates/codenomad-client/src/catalog_tests/workspace_lifecycle.rs),
   `401` leaves the answer unknown, as does a [redirect](../crates/codenomad-client/src/catalog_tests/regressions.rs).
   A valid list with only `another` at the same path confirms `old` is gone.
   For a surviving workspace, [session selection](../packages/rune-app/src/launcher/sessions/select.rs)
   passes the active project to [the session read](../crates/codenomad-client/src/catalog/binding.rs).
   In the [reauthentication test](../packages/rune-app/src/launcher/tests/reauth.rs),
   `Reply::Connected` still lists `proj-1`. A pending prompt's rejection
   restores `unsent prompt` before rebinding.
4. **What changed on reopen?** [`open_path`](../packages/rune-app/src/launcher/projects.rs)
   requests a new workspace, lists its sessions and returns `Restored::Empty`.
   Selecting a conversation is a separate step. The [server](../packages/server-rs/src/workspaces.rs)
   assigns a new ID. In the [duplicate-tab test](../packages/rune-app/src/launcher/disconnected.rs),
   closing `ws-dup-b` leaves `ws-dup-a` active. Check [draft ownership](SESSION_DRAFTS_RECOVERY.md#closing-and-reopening-a-project-tab)
   before using close and reopen as a recovery step. If the active tab is
   occupied, [`prepare_open`](../packages/rune-app/src/workspace/state/lifecycle.rs)
   needs room for another tab.

**When does a saved server's folder reopen on its own?** Trace one tab with
an open conversation, an agent and no pending send, permission write or
launcher job. The missing workspace surfaces in one of two ways:

- After a connection loss and a failed history read, the
  [reader](../crates/codenomad-client/src/recovery/reader/sync.rs) confirms
  absence and emits `WorkspaceMissing` to the
  [native handler](../packages/rune-app/src/chat/events/connection.rs).
- After a [reconnection to the saved
  server](../packages/rune-app/src/launcher/saved_server/connect.rs), the
  [reauthentication path](../packages/rune-app/src/launcher/poll.rs) no longer
  sees the ID.

Either way [`reopen_lost`](../packages/rune-app/src/launcher/poll.rs) requests a
new workspace. An ID announced by `workspace.stopped` waits for **Retry**.

[`reopen_missing`](../packages/rune-app/src/launcher/projects.rs) captures
the active tab. Given an expected installation ID, `restore_on` [reads the
server ID](../crates/codenomad-client/src/catalog/meta.rs) again before
creating the workspace. A mismatch stops the open; an unauthorized relay
result requests sign-in. The [native tests](../packages/rune-app/src/launcher/tests/reauth.rs)
start with an injected empty inventory. On reopening they check
`GET /api/meta` before `POST /api/workspaces` on a loopback server and
verify `unsent prompt` under `ses-1` with and without a saved profile.

**Browser:** on `WorkspaceMissing`, the [window poll](../packages/rune-app/src/main.rs)
can [replace the workspace automatically](../packages/rune-app/src/launcher/reopen.rs).
In the [browser restart test](RUNE_WEB.md#the-server-restarts-while-session-search-is-open),
the same conversation gets a fresh workspace ID. A separate opening
created after the restart remains intact.

### Browse and recent tabs

An empty tab presents Browse and Recent tabs. The server address and recent
search fields sit above their independently scrolling lists. Browse retains
the primary host's computers and paired devices while a server connects. The
primary host owns the address field, the version footer and the fixed
`SideCars` shortcut. A tab of a saved server works on that server: Clone,
Temporary tab and the **New tab** launcher use its connection. Clone and
Temporary tab appear when it advertises `workspace-clone` and
`temporary-workspaces`. A source click changes `Recent tabs`;
the server icon in its header reveals the name and address on demand.
Each computer and server has a folder action. That action, `Ctrl+O`,
re-clicking the active source or the empty-state browse button opens the native folder picker on desktop local hosts or
an anchored folder popup (`packages/rune-app/src/shell/directory_browser/`) on
saved servers and remote/web hosts, and when the native picker returns an
error. The popup follows the source row, dismisses
on outside press or Escape and fits the available viewport. When a selected saved server is connecting,
awaiting device approval or requires sign-in, those controls render inline in
the right panel while the left Sources list remains interactive. Entering
`SideCars` opens Settings on the primary host, with its own server selector. Recent folders and
SideCars can be filtered by name, host and path. A row opens a new occurrence (or focuses an open
SideCar tab); the Open badge selects the matching tab in this window. A matching
live backend record outside the window yields the Open elsewhere indicator.

The triangle in the lower corner of **+** and the **+** context action
open the searchable **New tab** launcher. With **+** focused, Down,
Alt+Down, Menu and Shift+F10 also open it. It offers **Temporary** when
available. In a tab of a saved server it lists that server's projects and
SideCars, plus what this computer opened there, and opens them on that
connection. Both Recent tabs and the New tab launcher exclude registered temporary folders
(`packages/rune-app/src/shell/tab_strip.rs`,
`packages/rune-app/src/shell/new_instance_launcher/`).

Like a browser, Recent tabs starts with the device in use: the primary computer locally, the
caller's `mobile` snapshot on a paired client. The computer and other paired devices are
separate Browse sources; their lists are never merged. A host without `device-tabs` starts with
the computer. The opening device owns recent entries regardless of the selected source. Desktop local opens use `ui.recentFolders`
and `ui.sidecarRecents`. Saved-server opens go to `ui.deviceTabs.computer` on the
primary host. The server maps the `mobile` key to the caller's pairing ID.
Paired Android and iOS clients (native, browser or PWA) publish open folder
and SideCar references there. Each pairing keeps up to 32 nonempty browser
pages. A displaced page republishes when capacity returns. Browser cleanup
uses Web Locks scoped to a storage partition. Selecting a phone cancels a pending folder
open while retaining the connection to the phone's host. On a paired client, Browse lists the device in use first (selected by default even when empty), followed by the paired computer and its other paired devices. Elsewhere, Browse lists each host's paired devices under that host: the primary computer's paired devices follow it, and a connected saved server lists its own paired devices under its row while limiting reopening to that server. Recent tabs shows only folders and SideCars.
A reference records the saved profile and server identity for reopening.
Restoring a tab preserves recency order.

Each window serializes `recentFolders` writes per connection across tab switches. Authoritative
UI-state reads supply `X-CodeNomad-Recent-Folders-Revision` through direct and
saved-server connections. A PATCH with that header checks the list under the
write lock. Only HTTP 412 triggers a fresh read and rebase of the original
edits, up to three attempts total. A PATCH without the header replaces the list.
After merging, the 200 most recently accessed entries survive.
Window tabs supply Open badges and
temporary-folder exclusions. The saved server's catalogue stream invalidates
its history on UI state changes and reconnects. Refresh reads run while
Browse is visible and yield to pending writes on that connection
(`packages/rune-app/src/launcher/recent.rs`, `remote_recents.rs`, `menus.rs`).
The host's `ui.remoteProjectHistory` keys saved-server entries by connection
policy and normalized folder path. It keeps the greatest access timestamp
for each key, retaining the newest 20 entries for active policies plus the
latest entry for each active policy absent from those 20. Removal drops the
keyed entry. A name-only edit applies to an existing entry; insertion
requires a complete record with a policy and path matching the key and a
valid access timestamp
(`packages/server-rs/src/settings/remote_project_history.rs`).
The clone dialog suggests the repository name under the chosen parent, else
the saved `lastCloneParent` (this computer only) or the parent of the most
recent project folder. A typed destination is passed to the backend (`packages/rune-app/src/launcher/clone.rs`).

### Project occurrences

- For a [browser tab recovering after a server restart](RUNE_WEB.md#the-server-restarts-while-session-search-is-open), compare the workspace ID in the history request with the IDs of other tabs on the same folder.
- Each tab owns its selection, draft and view state. New tabs start at Browse;
  opening a folder or SideCar fills the selected empty slot. Closing the active
  tab selects the last visited surviving tab, then an adjacent tab if needed.
  Renaming a tab updates the project name on open and closed occurrences
  that match its folder and backend scope, including the saved server
  identity when applicable. It saves the name to matching recent entries
  (`packages/rune-app/src/workspace/state/tabs.rs`,
  `packages/rune-app/src/shell/tab_rename/mod.rs`).
- Ordinary close detaches the tab and asks its backend to release the logical
  workspace. Rune keeps the tab open if it has dirty file drafts, pending or
  uncertain file operations, oversized unsaved drafts, insufficient room to
  retain its unconfirmed prompt holds, or an unsent draft whose deletion
  recovery cannot reserve a destination
  (`packages/rune-app/src/workspace/state/tabs.rs`).
- On native exit, cleanup of unattached openings can proceed
  independently. Rune releases attached records only if the snapshot and
  file-draft flushes succeed and no oversized unsaved drafts remain.
  Release has a separate one-second budget. Native sessions continue after a
  record is released (`packages/rune-app/src/workspace/persistence.rs`,
  `packages/rune-app/src/platform/mod.rs`).
- Web departure keeps the records while restore state is frozen or unknown.
  With restoration disabled it can release them without saving. With
  restoration enabled it saves pending file drafts and, when capture is
  active, saves and marks the snapshot before keepalive release. Suppressed
  capture requires only the draft save. A failed required write keeps the
  records. Back/forward cache keeps the live document
  (`packages/rune-app/src/platform/storage/mod.rs`,
  `packages/rune-app/src/platform/storage/web.rs`).
- Drafts and attachments stay occurrence-scoped and can be reclaimed after
  reopening under the [draft recovery rules](SESSION_DRAFTS_RECOVERY.md#draft-recovery).
  Local preview state follows its owned session; live preview resources and
  remote state retain their originating tab/backend scope.
- Missing Git allows directory-only conversations. Authority stays with the
  explicitly opened physical folder, and Git actions report their missing
  prerequisite. Only an absent executable selects this fallback; other
  failed probes report unavailable ownership
  (`packages/server-rs/src/worktrees/mod.rs`).

### Temporary projects

Close a temporary tab immediately after opening it. Then try again on a tab
with a short draft. [`close`](../packages/rune-app/src/workspace/state/tabs/close.rs)
captures live state and stops if `busy` or `close_blocked` applies.

1. **Can the tab close silently?** On a bound tab,
   [`temporary_tab_info`](../packages/rune-app/src/workspace/state/temporary.rs)
   checks for conversations, draft text, attachments and file edits. An active
   listing, another page of sessions or uncertain creation also rules out
   `untouched`. For an untouched tab,
   [`request_close`](../packages/rune-app/src/shell/temporary/actions.rs)
   sets the tab aside and sends `POST /api/workspaces/{id}/discard` with
   `onlyIfEmpty: true`. The [server](ARCHITECTURE_BOUNDARIES.md#discarding-a-temporary-project)
   independently checks for conversations and directory entries before
   removing an empty folder through the registry root handle.
2. **Which action did the user choose?** The short draft opens the
   [close dialog](../packages/rune-app/src/shell/temporary/dialog.rs).
   **Cancel** starts focused. Escape cancels, as does Enter unless **Keep**
   or **Discard** has focus. **Discard** sends `/discard` with
   `onlyIfEmpty: false`. Follow [tab recovery](SESSION_DRAFTS_RECOVERY.md#when-a-temporary-project-closes)
   if the reply fails or arrives after `workspace.stopped`.
3. **Why did Keep leave the tab open?** The dialog sends
   `POST /api/workspaces/{id}/keep` while the tab stays live. Try attaching
   a local file or typing 32,769 UTF-16 code units before the response.
   On success or `temporary_not_temporary`,
   [`poll`](../packages/rune-app/src/shell/temporary/poll.rs) clears the
   temporary mark. [`close_after_keep`](../packages/rune-app/src/workspace/state/temporary/reconcile.rs)
   checks the live state again. The new attachment or oversized draft keeps
   the tab open. If the checks pass, ordinary close releases the workspace.
   Standalone **Keep** skips the close step.

**Which host owns the folder?** The server of the tab on screen creates the
folder and reconciles its temporary marks. Its backend registers CodeNomad-created direct
children of `temporary-workspaces`. **Keep** unregisters the folder. For primary
host scopes (`backend_id` absent, `external` or `web`), a successful response
[records the folder and custom name](../packages/rune-app/src/launcher/menus/recent_folders.rs)
on the original backend even if a saved server is now active. For a saved
server, the recent entry is recorded while its connection is still on screen.
`temporary_not_temporary` skips the recents update.

An unopened, inactive temporary tab can queue its close after restoration
on the matching, authenticated primary host with `temporary-workspaces`
support. Otherwise `close` takes the ordinary path. Whole-window release
retains the folder. Open tabs restore with their temporary mark, and registry
events or reconnect reads reconcile marks across windows.

On failed or cancelled open,
[`open_temporary_folder`](../packages/rune-app/src/launcher/projects.rs) and
[`queue_abandon`](../packages/rune-app/src/shell/temporary/actions.rs) ask the owning
backend (retrying only on matching base URL and `server_identity`) to abandon it,
with `requestId` when `supportsCancelAndAbandon` is set;
[`abandon`](../packages/server-rs/src/temporary_workspaces/handlers.rs) cancels that
creation, blocks overlapping opens, refuses while any workspace is open at or below
it, reserves the deletion root and removes only an empty registered direct child with
matching identity.

Compare tests for
[untouched discard and focus](../packages/rune-app/src/shell/temporary/tests/close_dialog_and_focus.rs),
[in-flight Keep and recents](../packages/rune-app/src/shell/temporary/tests/keep_and_recents.rs),
[unopened closes](../packages/rune-app/src/shell/temporary/tests/unopened_restore_close.rs)
and [failed-open abandon](../packages/rune-app/src/shell/temporary/tests/creation_and_abandon.rs).
The [isolated Rust fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) check
directory-only authority and exact-root prompts (`test:native:git-degraded`) and
temporary folder Keep/Discard with native conversation families
(`test:native:temporary-workspaces`).
