# Projects and tabs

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

Restoration keeps the original descriptor, drafts and tab position until it
can validate the saved backend and installation. Retry repeats that admission.
On the verified backend it can rebind a surviving record or create a fresh
occurrence, then read the saved conversation and its fallback ancestry.
`packages/rune-app/src/workspace/opening.rs` tracks pending creation by
request ID and revokes an obsolete opening against the original backend.
An unattached record is released; transferred ownership goes to the tab.
Uncertain creation is reconciled through its original request.

### Browse and recent tabs

An empty tab presents Browse and Recent tabs. Browse keeps a permanent Sources
list (`This computer`, saved servers and the active source's `SideCars` catalog
entry, plus the server-add footer). Selecting a source switches `Recent tabs`
and `SideCars` to that source; the active connected source exposes a trailing
folder action (and `Ctrl+O` / re-clicking the active source / the empty-state
browse button) that opens the native folder picker on desktop local hosts or
`DirectoryBrowserDialog` (`packages/rune-app/src/shell/directory_browser/`) on
saved servers and remote/web hosts. When a selected saved server is connecting,
awaiting device approval or requires sign-in, those controls render inline in
the right panel while the left Sources list remains interactive. Entering
`SideCars` opens the unified inline SideCars catalog and Create/Edit/Delete form
for the active local or relayed remote server (`packages/rune-app/src/launcher/view/sidecars.rs`,
`packages/rune-app/src/launcher/sidecar_catalog.rs`). Recent entries (folders,
plus local SideCars recorded in `ui.sidecarRecents` on local Home) can be
filtered by name and path. A row opens a new occurrence (or focuses an open
SideCar tab); the Open badge selects the matching tab in this window. A matching
live backend record outside the window yields the Open elsewhere indicator.

The tab strip's **+** context action opens the searchable **New Instance**
launcher; with **+** focused, Down, Alt+Down, Menu and Shift+F10 also open
it. It offers **Temporary** when available. Both Recent tabs and the New
Instance launcher exclude registered temporary folders
(`packages/rune-app/src/workspace/state/strip.rs`,
`packages/rune-app/src/shell/new_instance_launcher/`).

Explicit non-temporary opens update the selected server's `ui.recentFolders` with timestamps.
Each connection serializes writes across tab switches without blocking input;
the oldest access times are evicted above 200 entries. Restoring a saved tab
preserves recency order. The selected server's history supplies folder rows,
names and timestamps across devices. Window tabs supply Open badges and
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
the saved `lastCloneParent` or the parent of the most recent project folder.
A typed destination is passed to the backend (`packages/rune-app/src/launcher/clone.rs`).

### Project occurrences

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
  reopening under the [draft recovery rules](SESSION_RECOVERY.md#draft-recovery).
  Local preview state follows its owned session; live preview resources and
  remote state retain their originating tab/backend scope.
- Missing Git allows directory-only conversations. Authority stays with the
  explicitly opened physical folder, and Git actions report their missing
  prerequisite. Only an absent executable selects this fallback; other
  failed probes report unavailable ownership
  (`packages/server-rs/src/worktrees/mod.rs`).

### Temporary projects

The backend registers CodeNomad-created direct children of the
`temporary-workspaces` directory. **Keep** unregisters the folder and makes it
an ordinary recent project. Explicit **Discard** targets only a registered
child. The tab check covers other tabs opened at that folder or below it.
Running conversations and families with descendants in another folder also
block discard. Before deleting any conversation, the server reserves the
deletion root against new opens and checks the folder's recorded identity
and tree for replacement or nested mounts. It removes sessions deepest-first,
then removes the folder before closing the workspace record. A folder removal
failure keeps the occurrence and registry entry available for retry; the
sessions have already been deleted. If registry cleanup fails after folder
removal, the server reports the workspace as gone
(`packages/server-rs/src/temporary_workspaces/handlers.rs`).

If opening a new temporary project fails or is cancelled, Rune asks the
owning backend to abandon the allocated folder. When the backend supports
combined cancellation and abandonment, Rune includes the original creation
request ID. The backend cancels that creation, blocks overlapping opens, refuses while any
workspace is open at or below the folder (even when empty), reserves the
deletion root against new opens, and removes only an empty registered direct
child with matching identity
(`packages/rune-app/src/launcher/projects.rs`,
`packages/server-rs/src/temporary_workspaces/handlers.rs`).

Rune silently tries `onlyIfEmpty` for an untouched temporary tab and offers
Keep/Discard/Cancel for a touched tab. The dialog focuses **Cancel** when it
opens. Enter cancels unless **Keep** or **Discard** has focus
(`packages/rune-app/src/shell/temporary/mod.rs`). The backend refuses
`onlyIfEmpty` if native inventory finds conversations in the folder or the
verified folder contains entries. It checks identity and removes the empty
directory through the registry root handle before releasing the workspace record
(`packages/server-rs/src/temporary_workspaces/handlers.rs`).
During discard the closing tab yields to a neighbor. On an ordinary quiet
refusal, Rune restores the tab and offers
Keep/Discard/Cancel if the neighbor is idle and the dialog can open. It
reports the failure if the neighbor is busy or another modal owns the window.
Authentication failures restore the tab and request sign-in. If the
workspace record is missing and the tab has in-memory-only work, Rune
clears the dead binding and restores the tab. Otherwise it detaches locally.
Confirmed discard purges the temporary project's drafts, as does a stop
marked deleted without folder retention. A stop that retains the folder
preserves drafts and leaves the tab open if it holds in-memory-only work,
such as attachments, unsaved file edits or pending Form drafts. Whole-window
release retains the folder; open temporary tabs restore with their temporary
mark. Registry events clear kept marks across windows
(`packages/rune-app/src/shell/temporary/`,
`packages/rune-app/src/workspace/state/temporary.rs`).

The [isolated Rust fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) check
directory-only authority and exact-root prompts (`test:native:git-degraded`)
and temporary folder Keep/Discard with native conversation families
(`test:native:temporary-workspaces`).
