# Files panel

The right panel has three modes: **Workspace** (the default lazy tree),
**Changes** (staged and unstaged files), and **Commits** (paginated history and
commit details). Browsing a checkout is independent of conversation placement.
For a panel script that moves a conversation to an issue or pull request,
follow [work item branch selection and approval](PANEL_EXTENSIONS.md#opening-a-work-item-in-a-worktree).
Rune's `packages/rune-app/src/files/` and `packages/rune-app/src/git/` retain
their display state with the occurrence. Switching modes leaves the central
reader open. With startup restoration enabled, Rune saves the occurrence's
selected Files mode and reapplies it after restart
(`packages/rune-app/src/workspace/mod.rs`,
`packages/rune-app/src/workspace/state/panel_state.rs`).

## Which checkout did the user select?

Follow the [two selectors](../packages/rune-app/src/git/view/worktrees.rs)
by the state each one changes:

| Gesture | Owner and effect |
|---|---|
| Choose a worktree in Files | `browse` passes the slug to [`select_tree`](../packages/rune-app/src/git/lifecycle.rs). The Files tree changes; the conversation stays where it is. |
| Choose a different destination in the composer | `session_worktree` checks placement eligibility. Follow the [family move](PROJECTS.md#moving-a-conversation-to-another-worktree) through the server response and reconciliation. |

Treat names and translated branch descriptions as display text. In the
[selection fixture](../packages/rune-app/src/git/tests/changes_and_selection.rs),
render a detached checkout in English and activate it in French. Check the
selected slug even if the menu closed. A stale menu callback loses authority
when the owner scope changes; a missing or removed checkout fails the
current inventory check. To distinguish two equal folder names, inspect
the selected directory and its files. If the picker opens quickly but
listing files or reading Git status stalls, trace the
[server's checkout lookup](WORKTREE_SESSION_PLACEMENT.md#why-does-a-checkout-lookup-wait-for-discovery).

During a commit or **Replace**, opening the checkout picker keeps existing
choices and defers its refresh until settlement; otherwise it refreshes while
keeping current choices ([`refresh.rs`](../packages/rune-app/src/git/refresh.rs)).
Switching checkouts stashes the user's commit draft with the previous checkout and loads
the destination's draft or an empty field
([`git/mod.rs`](../packages/rune-app/src/git/mod.rs),
[`worktrees.rs`](../packages/rune-app/src/git/view/worktrees.rs)). A failed
commit or **Replace** keeps the draft and triggers a
Changes refresh; a `HEAD` conflict (`git_head_changed`) also refreshes checkouts
and keeps **Replace** active even with nothing staged. Rune reports failures only
while the original checkout and tree epoch remain current
([`actions.rs`](../packages/rune-app/src/git/actions.rs),
[`settle.rs`](../packages/rune-app/src/git/settle.rs)). See
[Committing from a root or subfolder](#committing-from-a-root-or-subfolder) for
server publication.

## Committing from a root or subfolder

Open `pkg` inside a checkout, stage `pkg/file`, then stage an unrelated file
from the repository root in another client. The two directories share an
index. A commit from `pkg` refuses the outside change with HTTP 409. Open
the checkout root to review and commit both changes together.

Follow [`commit_inner`](../packages/server-rs/src/git/mod.rs) after worktree
validation:

- **Ordinary root commit.** CodeNomad invokes `git commit -m` on the host
  with its [Git hooks and signing configuration](../packages/server-rs/src/git/user_command.rs).
  Check the staged state again after a hook failure.
- **Ordinary subfolder commit.** `pre-commit`, `prepare-commit-msg` and
  `commit-msg` run before the [index snapshot](../packages/server-rs/src/git/index_lock.rs).
  A hook can stage another file. [`checked_tree`](../packages/server-rs/src/git/scoped_commit.rs)
  compares the captured tree with HEAD, or the empty tree on an unborn branch.
  The check includes type changes and submodules even with
  `diff.ignoreSubmodules=all`. Every changed path must be inside `pkg`.
  The checkout's index stays locked through signing and publication of that
  exact tree. Git must still find the expected old ref value. `post-commit`
  runs best-effort after the lock drops.
- **Replace.** The [displayed branch and commit](RUNE_MODULES.md#staging-and-replacing-a-commit-in-changes)
  identify the target. [Replacement](architecture.md#git-commit-replacement-path)
  skips commit hooks and can change just the message. The subfolder check
  still applies. Shallow boundaries and unsupported commit headers such as
  signatures and merge tags block replacement.

Compare both orders in the [index lock tests](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs):
a concurrent unstage may already own the lock when the commit starts, or
the commit may hold it when unstage tries to publish.

## Large inventories

The tree caches eight departed checkout snapshots. A read belongs to its
occurrence, directory, request identity and version. Passive invalidations use
a short quiet delay and coalesce during sustained activity; visible stale
directories reread, and hidden/collapsed listings wait for demand. If the
per-directory invalidation map exceeds its bound, the entire checkout snapshot
becomes stale. Directory identity changes invalidate that subtree. Sorting
finishes before publication and uses the platform collator (`packages/rune-app/src/files/state.rs`,
`packages/rune-app/src/files/ui.rs`).

Changes has separate staged and unstaged disclosures, with commit actions in
the staged section. Dropping a row onto the opposite section's header stages
or unstages it even when that section is collapsed.
Identical status inventories preserve the projection; changed inventories
reuse equal rows. Each section shows 200 rows initially,
plus pinned selection/preview rows. Show more reveals the next 200 hidden
rows and focuses the first. Shift ranges use both sections' revealed rows
and pins, even when a section is collapsed. Bulk stage or unstage can
therefore include files hidden by collapse; unpinned rows beyond the
revealed window stay outside the range. Counts cover the entire filtered
inventory. Pins survive selection and preview changes while their row
remains in the inventory.
After removal, row focus prefers the same file, a following row or Show
more, then a preceding row or the section header. With no bound conversation,
focus goes directly to that section's header
(`packages/rune-app/src/git/binding.rs`, `packages/rune-app/src/git/changes.rs`,
`packages/rune-app/src/git/view/changes_panel.rs`).

Changes and Commits use Git modes to show symlink targets and submodule
commit IDs as text, even at image paths. An unstaged submodule preview
compares the index with the submodule's own HEAD. For renames and copies,
Changes matches the destination's diff record and binary status and reads
the original object from the source. A staged binary-to-symlink change at
a non-image path can show the binary fallback
(`packages/server-rs/src/git/status_read.rs`, `packages/server-rs/src/git/preview.rs`).

### When Git status reaches the entry limit

At 8,192 and 8,193 distinct changed paths, both direct and saved-server
`git-status` responses can return HTTP 200 with 8,192 rows. Response headers
carry the difference across layers.

1. **8,192 vs 8,193 on the server and relay.**
   [`status_read.rs`](../packages/server-rs/src/git/status_read.rs) caps status
   at 8,192 distinct paths: at 8,192 it omits truncation headers; at 8,193 it
   returns 8,192 rows with `x-codenomad-git-status-truncated: 1` and
   `x-codenomad-git-status-limit: 8192`. The
   [saved-server relay](../packages/server-rs/src/previews/backend/relay.rs)
   forwards both headers on `GET .../git-status`
   ([`limits_tests.rs`](../packages/server-rs/src/previews/backend/limits_tests.rs)).
2. **Client decoding.**
   [`git_status`](../crates/codenomad-client/src/git/reads.rs) marks the
   inventory truncated from the presence of `x-codenomad-git-status-truncated`
   and rejects an 8,193-row body as `UnexpectedResponse`
   ([client Git tests](../crates/codenomad-client/src/git/tests.rs)).
3. **Prepared actions on truncation.**
   Follow [`amend_tests.rs`](../packages/rune-app/src/git/amend_tests.rs): on a
   complete 8,192-row status, enable **Replace** and open a discard
   confirmation, then refresh into an identical 8,192-row body with
   `x-codenomad-git-status-truncated: 1`.
   [`settle.rs`](../packages/rune-app/src/git/settle.rs) clears index authority
   and dismisses the pending discard while
   [`changes_panel.rs`](../packages/rune-app/src/git/view/changes_panel.rs)
   shows the truncation notice over the readable rows.
   [`actions.rs`](../packages/rune-app/src/git/actions.rs) blocks commit,
   **Replace**, staging/unstaging and discard; an armed **Replace** flag can
   only be cleared and stays blocked on re-enable.
4. **Recovery and the inverse order.**
   Refresh back to a complete 8,192-row response without the truncation header:
   staging, Commit, **Replace** and discard resume even with unchanged rows.
   While the [recovery read is pending](../packages/rune-app/src/git/discard_amend_tests/status_and_scope.rs),
   the previous truncation still blocks changes. If a complete response
   arrives after another invalidation, `display_changes` clears truncation.
   Staging, unstaging and toggling **Replace** can become available again.
   Commit, submitting **Replace** and discard still require `can_use_checked_index()`.
   Compare the [refresh cases](../packages/rune-app/src/git/tests/refresh_and_invalidation.rs)
   for a pending file hint and a failed read.

## Folders without a repository

A known uninitialized folder offers **Initialize Git** in Changes and
Commits. The server verifies the exact opened folder and native project's
directory, rejects an existing or ancestor repository, holds the worktree
deletion permit and sends one native `vcs.init`. It reports an unsupported
runtime explicitly. Directory-only mode reports `git_required` for Git actions.
On success or failure, Rune schedules inventory and session readback
(`packages/rune-app/src/git/settle.rs`, `packages/rune-app/src/git/refresh.rs`).
Before fetching sessions, the client checks that the root's native Location
matches its service directory (or the host directory if no service directory
is supplied) and has a valid project ID (`crates/codenomad-client/src/git.rs`).
Reconcile after settlement rather than replaying initialization.
The [isolated Rust fixture](NATIVE_FIXTURES.md#rust-server-fixtures),
`npm run test:native:git-init -- <isolated-cli>`, checks exact-folder
initialization, session continuity and unborn-repository inventory, status
and history.

## Can you click the last row in a short panel?

Press **End** in the [Workspace fixture](../packages/rune-app/src/files/view/tests/small_height.rs),
click the last preview button and check **Copy path** against the full file
name. In the [Git fixture](../packages/rune-app/src/git/tests/changes_and_selection.rs),
tab to the last change or commit and verify which item a click selects.

- **Focus moves but the click misses:** [the outer scroller](../crates/rune-theme-codenomad/src/files_panel.rs)
  reveals the list; the inner one reveals the control. Each remembers its
  position. The outer scroll range depends on the list's minimum height.
- **The menu is clipped:** trace the [panel owner](../packages/rune-app/src/shell/right_panel.rs).
  With a Git owner, pass the [tree and overlays](../packages/rune-app/src/files/view/tree.rs)
  separately so the menu escapes the list clip.
- **Focus disappears on resize:** a [secondary action](../crates/rune-theme-codenomad/src/file_row_actions/view.rs)
  can move between an inline button and a menu. The [resize cases](../crates/rune-theme-codenomad/src/file_row_actions/tests.rs)
  distinguish a focused button from an open menu: widening keeps the menu
  open until dismissal. Check the live focus target and count one action.

## Central reader

The reader above the composer shows editable source, rendered Markdown or
Mermaid, offline HTML where supported, images, video, binary fallback, or a read-only
Git diff. Row selection and opening the reader are separate actions.

| Change | Reader lifetime |
|---|---|
| Use the eye before starting a conversation | The [project preview](../packages/rune-app/src/files/view/tests/project_preview.rs) replaces the empty view. Closing restores it; starting a conversation closes the preview. Each accepted [eye toggle](../packages/rune-app/src/files/view/tests/tree.rs) advances navigation once. |
| Hide Files or switch panel mode | The reader stays open. [Local content](../packages/rune-app/src/files/ui.rs) follows owned filesystem events. A [commit diff](../packages/rune-app/src/git/preview.rs) stays bound to its commit and path. |
| Change the browsed checkout | Close its ordinary file reader. Session previews stay open. |
| Switch or move the session, or confirm checkout removal | Close the affected reader. Workspace and Git previews replace each other. |

[Palette lookup](COMMAND_PALETTE.md#workspace-file-path-targets) uses the
browsed checkout even with Files hidden. [Path admission](../packages/rune-app/src/files/path_search.rs)
excludes directories, `.git` segments and unsupported paths, including POSIX
backslashes. Recheck tab, backend, checkout, confirmation and detached reader
before opening.

### Where a link opens

In installed apps, [link gestures](../packages/rune-app/src/links.rs) read
`ui.settings.openLinksExternally` at activation. By default a click, tap or Enter
opens a web page in the conversation preview and a file in the reader. Ctrl/Cmd+click
and middle-click choose the other destination. A right-click or long press names
the available choices. Without a conversation preview, pages
open in the browser. Mail, telephone and SMS links use their system handlers.

On Web, the browser handles web links and their context menu. When Rune delivers
a tap to the app, a loopback URL on a remote project opens in its preview.
The installed app's preference leaves both web links and file reads unchanged
in the browser.

[Conversation paths](../packages/rune-app/src/chat/links/project.rs) resolve in the
conversation checkout. [Rendered Markdown](../packages/rune-app/src/files/links.rs)
resolves both actions against the displayed document's directory within its browsing
scope, including `file:` URLs. Outside the project the scope is its drive or
filesystem. Same-document anchors and paths leaving the scope stay inert.

An external open uses the original local file. For a different computer, only
the [external action](../packages/rune-app/src/files/copies.rs) obtains a copy.
Links and Workspace [file rows](../packages/rune-app/src/files/view/actions.rs)
use `can_open_local_paths` for this choice. A loopback connection can reach
another computer through a forward.
The [native transfer](../packages/rune-app/src/platform/file_copy.rs) uses
[versioned ranges](../crates/codenomad-client/src/files/media.rs), preserves an
existing download with the same name and hands the copy to the system. On Web,
[check the response](../packages/rune-app/src/platform/web_attachment.rs) before
offering the browser a download: WebKit can save an error response as a file.
On 501 or 404 the copy uses the same workspace or host read as the document
reader, including its 5 MiB limit. A missing file can trigger both reads.
Test a file larger than 5 MiB, switch tabs during the transfer and verify that
the departed tab never opens a file.

Stage, unstage and commit settlement invalidate shared Changes, History and
Files data. A local Git preview refresh or action UI update requires the
original checkout and tree epoch (`packages/rune-app/src/git/settle.rs`).

On Linux, [creating the HTML view](../crates/codenomad-desktop-webview/src/embedded.rs)
requires X11 or XWayland. With a native Wayland parent, the
[reader](../packages/rune-app/src/files/html_preview/mod.rs) falls back to source.

HTML previews on all six clients put the document in an `allow-scripts`-only
sandbox inside a `frame-src 'none'` harness. The sandbox blocks modal
dialogs, popups and downloads. The offline CSP allows inline scripts and
blocks `eval`. Fragment links scroll within the document; the preview
blocks network loads, forms and nested frames.
Rune returns to source when the native WebView blocks navigation or the web
preview reports a leaving notification matching the mounted frame's nonce.
Preserve the isolation in `packages/rune-app/src/files/html_preview/`.

The reader renders the current source draft. It owns a separate native view,
so changing the file cannot navigate a conversation's page. Each rendered
revision owns its callbacks. If Android or iOS discards a page, the reader
rebuilds it from the active draft. If the same revision fails again, show
the source so that a crashing page cannot keep reopening. The user can
still switch back to the preview. Android loads the HTML without a base URL in
[OfflineHtmlView](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/OfflineHtmlView.kt)
and gives it a separate profile where WebView supports multiple profiles.
Both Apple clients use a nonpersistent `WKWebsiteDataStore`.
The [viewport measurement](../packages/rune-app/src/files/html_preview/mod.rs)
applies interface zoom to the origin and size on every client. Web uses
that rectangle in CSS pixels. For a native view, the reader calls
[`Bounds::from_logical`](../crates/codenomad-desktop-webview/src/types.rs)
with the display scale before handing physical pixels to `set_bounds`.
At 150% zoom, check that the page stays inside the reader and leaves the
composer accessible.
Check a fragment link and an external link, then cover the reader with a
menu and switch back to source. Only the fragment moves, the menu stays
accessible and the unsaved text survives.

Source saves use the pre-`PUT` check in
[Saving a source file](#saving-a-source-file). Explicit **Refresh** of a dirty
file asks for discard confirmation. Acceptance clears the draft and rereads the
file; cancellation keeps the edits
(`packages/rune-app/src/files/document/editor.rs`).
With restoration enabled, native Rune stores file drafts in the persistent
profile's `workspace-file-drafts.json`. Web Rune uses a separate
`sessionStorage` key scoped to the browser tab
(`packages/rune-app/src/platform/storage/web.rs`). Both stores retain up to
32 entries within 256 KiB of encoded data. The draft key binds the server,
project, resolved native project identity (or its confirmed absence),
checkout and path. While the native project identity read is unresolved,
the editor stays read-only and waits to open the stored draft. After an
identity read failure, explicit **Refresh** retries it. Success reattaches
the editor to recover the draft under the resolved key. On the first
successful file read, Rune compares the current version with the saved
baseline. It keeps the recovered text; a mismatch is marked `ChangedOnDisk`.
Source selections and scroll positions have a separate five-entry in-memory cache
(`packages/rune-app/src/files/document/editor.rs`,
`packages/rune-app/src/files/document/store.rs`,
`packages/rune-app/src/workspace/persistence.rs`).

On native window close, Rune opens a recovery window with copyable text for
dirty file drafts it cannot retain. If a file-draft checkpoint fails with
no draft text to copy, the window still opens to report the save error
(`packages/rune-app/src/workspace/persistence.rs`,
`packages/rune-app/src/files/document/recovery.rs`).

### Seeking in a video

The [reader](../packages/rune-app/src/files/reader.rs) owns playback for one file.
Switching tabs pauses playback, including in a floating window.
A [web preview, SideCar or sign-in screen](../packages/rune-app/src/files/mod.rs)
that covers a docked reader also pauses it.
Closing, replacing the file or losing the connection
drops the player and cancels outstanding reads. When the same reader reconnects
or reloads after cache eviction, it restores the time and mute setting in pause
only for the same file revision. Closing the reader clears that position.
A desktop reader can move to the floating window with its playback position.

File notifications revalidate even a failed decoder's revision. An unchanged
file returns 304 and keeps the error visible. **Refresh** in the reader retries
the failed decoder, as does a reconnect or a changed revision. On a local
desktop the error also offers the same system opener as a modified file link.

The [media routes](../packages/server-rs/src/files/media.rs) use the document
reader's workspace or host file checks. They stream from that open handle.
The [client](../crates/codenomad-client/src/files/media.rs) requests byte
ranges for native decoders. A decoder can probe the last few bytes twice
before returning to the header. The [stream](../packages/rune-app/src/files/video.rs)
keeps its current block when a read consumes the entire tail.
In the browser, Rune's video element makes the
requests itself. Both carry the version from the first range so a seek after
a file replacement fails instead of mixing two films.
See the [range and replacement cases](../packages/server-rs/src/files/media_tests.rs).

### Detaching a reader with unsaved edits

In the [floating editor fixture](../packages/rune-app/src/files/view/tests/floating.rs),
replace the contents of `main.rs` with `unsaved`, select `nsa` and leave
`chat draft` in the composer. Detach the reader, then close its window.
The editor returns with the selection intact and the file still dirty.
The conversation keeps its own draft. Only [Save](#saving-a-source-file)
starts the explicit write.

On Windows, macOS and Linux, the project tab owns `files::Ui` and its
document. Tabs share a native reader window. Only one window renders a
given reader at a time. Follow [`detached.rs`](../packages/rune-app/src/files/detached.rs):

1. `toggle` captures the selection and records the input and document scopes
   before opening or reusing the window. `sync` checks both scopes when the
   window is ready. Open `second.rs` while detachment of `first.rs` is
   pending: the late callback leaves `second.rs` in the main window.
2. `finish_open` remounts the reader and returns the main window to chat.
   `remount` retains scroll state and clears the measured width. On tab
   switches, `set_visible` keeps keyboard focus in the main window. Returning
   to a detached reader triggers a fresh layout.
3. Closing the floating window or docking calls `redock`. A live
   [offline HTML view](../packages/rune-app/src/files/html_preview/mod.rs)
   needs a ready controller to change parents. If detaching fails, the
   reader stays docked. If transfer back fails, `redock` closes the HTML
   view and shows the document source.

For a lost selection, check [the transfer](../packages/rune-app/src/files/view/transfer.rs).
`TextEdit` retains the editor selection. Rendered Markdown can transfer one
selected node by relative path and range. Restoration requires the same
document scope, revision and display mode. A source text range also needs
the same fold generation.

### Saving a source file

Start with `first.txt` containing `a`. Edit it to `b` and save while an
earlier preview read is still pending. Which version belongs in the write?
The [post-gesture fixture](../packages/rune-app/src/files/document/editor/tests/fencing_and_lifecycle.rs)
checks that the PUT contains `b` and the version `after-gesture` returned by
the second read.

1. **Capture the edit.** **Save** or its shortcut
   ([`view/editor.rs`](../packages/rune-app/src/files/view/editor.rs)) calls
   [`Editor::save`](../packages/rune-app/src/files/document/editor/save.rs).
   It checks scope, readiness and the 5 MiB limit on both draft text and
   the bytes produced after restoring the byte order mark and line endings
   ([`source_text.rs`](../packages/rune-app/src/files/document/source_text.rs)).
   It snapshots those bytes and calls
   [`Reader::reread`](../packages/rune-app/src/files/reader.rs), cancelling
   the older preview request and starting a fresh `/files/preview` read.
2. **External-edit check.**
   [`Editor::poll`](../packages/rune-app/src/files/document/editor/sync.rs)
   hands that receipt to `checked`. Failed or non-text reads stop with `Read`
   or `ReadOnly`. If the disk contains the bytes of a prior uncertain save,
   those bytes become the baseline. If the disk already contains the requested
   edit, the check succeeds without a PUT. Otherwise, a missing or empty
   `version` stops the write with `MissingVersion`. Changed disk bytes, or a recovered
   draft whose version mismatches, open overwrite confirmation
   ([`save_and_conflicts.rs`](../packages/rune-app/src/files/document/editor/tests/save_and_conflicts.rs)).
3. **Overwrite confirmation.**
   The dialog focuses **Cancel**
   ([`view/tests/editor.rs`](../packages/rune-app/src/files/view/tests/editor.rs)).
   The [dialog callback](../packages/rune-app/src/files/view/editor.rs)
   checks the input and document scopes. [`Editor::confirm`](../packages/rune-app/src/files/document/editor/sync.rs)
   checks reader readiness and the pending confirmation ID.
   **Cancel** keeps the draft with no `PUT`;
   closing, suspending or going offline cancels the check.
4. **Conditional `PUT`.**
   An unchanged baseline or confirmed overwrite calls `write`, which fences
   preview reads. [`write_file`](../crates/codenomad-client/src/files.rs) then
   sends `PUT /api/workspaces/:id/files/content` with `directory` and `path`
   in the query and `contents` and `expectedVersion` in the JSON body.
   The [client fixture](../crates/codenomad-client/src/files_write_tests.rs)
   checks that the version passes through unchanged, including embedded quotes.
   A successful response can carry the next version in `ETag`. A `409` or
   transport failure preserves the draft. Follow the
   [server write](architecture.md#conditional-file-write-path) and
   [the draft after the response](RUNE_MODULES.md#settling-a-file-save-after-put).

### Hide whitespace-only changes

The Advanced setting `hideDiffWhitespaceChanges` is on by default and
filters unstaged rows and their selection/staging actions. Changing it
reprojects the rows, cancels the old Changes read and invalidates the
checked index. Commit and discard confirmation require a current index
check; stage and unstage can use the reprojected rows while status refreshes
(`packages/rune-app/src/git/mod.rs`, `packages/rune-app/src/git/actions.rs`).
When requested, Rust runs `--numstat -z --ignore-all-space` after the ordinary
unstaged numstat. These separate Git reads can see different file states if
an edit lands between them. A modified tracked text file qualifies only if
both sides are regular files and Git omits it from the whitespace pass. A returned
`0 0` record, staged changes and unmerged or unsupported cases remain visible.
Detection errors fail open. In the diff reader the same option ignores edge
spaces and tabs on nonempty sides; the reader distinguishes whitespace-only
and line-ending/BOM-only changes
(`packages/server-rs/src/git/status_read.rs`,
`packages/rune-app/src/git/changes.rs`, `packages/rune-app/src/git/diff.rs`).

Staged discard confirmation and validation use the unfiltered inventory so
the warning includes affected unstaged edits hidden by the preference.
The request supplies the confirmed unstaged paths. The server verifies both
index and worktree scope before restoring. It refuses to restore through an
obstructing parent or to undo a staged deletion if a worktree entry occupies
that path
(`packages/rune-app/src/git/actions.rs`, `packages/server-rs/src/git/discard.rs`).

## Why does a complete search return part of a line?

`truncated` describes the search across files and matching lines. Each
line has a separate excerpt budget. In the [server tests](../packages/server-rs/src/files/content_search/tests.rs),
`src/a.txt` has two matching lines. With `limit=2`, both fit and
`truncated` is false. With `limit=1`, the [scanner](../packages/server-rs/src/files/content_search/scan.rs)
finds a second matching line, omits it and sets `truncated` to true.

To check a highlight, slice the returned `text` using the half-open UTF-8
byte ranges in `submatches`. In `long_line_excerpt_stays_utf8_bounded_and_includes_full_match`,
`NEEDLE` starts after 220 copies of `é` (440 bytes). The
[matcher](../packages/server-rs/src/files/content_search/matcher.rs)
keeps 120 bytes of leading context in this example. The range in the
excerpt is `120..126`. Use `path` and the one-based `line` to locate the
source line.

Case conversion can change the byte count too. In `İi`, lowercasing `İ`
produces `i` plus a combining dot. A case-insensitive search for `i` skips
that partial match and returns `2..3` for the final `i`. The
[client decoder](../crates/codenomad-client/src/files/content_search.rs)
rejects ranges that split a UTF-8 character or overlap a previous match.

## Opening a matching line from Workspace

In **Files → Workspace**, enter `café` followed by one space and turn on
**Match case**. The [view fixture](../packages/rune-app/src/files/view/tests/content_search.rs)
starts on the launcher with a project open and no selected conversation.
The server sees the first search only when the user chooses **Search**
or presses **Enter**.

1. **Count the lines.** [Submit](../packages/rune-app/src/files/content_search.rs)
   passes the literal query, including the space, to `search_file_contents`
   on the visible read lane with a 100-line limit. The fixture returns
   `line3 café and café again` from `notes.txt`. The
   [results view](../packages/rune-app/src/files/view/content_search.rs)
   shows **1 matching line** and a truncation notice. The two
   [highlights](../crates/rune-theme-codenomad/src/workspace_tree_search.rs)
   use UTF-8 byte ranges `6..12` and `16..22` within the excerpt.
2. **Open the row.** `open_content_search_result` passes `notes.txt` and
   `FileLineTarget { start_line: 3, start_col: None, end_line: None }`
   to `open_at`. The [editor](../packages/rune-app/src/files/document/editor/position.rs)
   places both ends of the selection at byte 12, just after `line1\nline2\n`.
   If the preview arrives before the project identity, check `pending_target`
   while the draft is still read-only. The [editor fixture](../packages/rune-app/src/files/document/editor/tests/project_and_peers.rs)
   checks that the target survives attachment to the project.
3. **Return to the list.** Edit the file and close the reader. The tab
   retains the unsaved file edit, the composer draft, the query and its
   result. **Back to files** restores the tree. **Show results** brings
   the row back. **Ctrl/Cmd+F** searches within a file independently.

**If a click appears to do nothing**, compare the result ID, directory,
query and case setting with the settled search. In the
[stale row fixture](../packages/rune-app/src/files/content_search/tests.rs),
`first.rs` and `second.rs` both occupy row zero in successive searches.
The first ID is rejected after the second response arrives. Only the
second ID opens `second.rs`.

Editing the query or toggling **Match case** cancels the read and clears
results until the next submit. **Cancel**, hiding the panel, leaving the
tab or going offline cancels a pending read and preserves settled results.
Opening a preview requires a visible, online panel. Changing the directory
or backend or stopping the workspace clears the results and drops the
pending receiver. Surface `FileError::Unavailable` through the localized
error state; never fall back to a path search.

## Backend boundaries

- List, preview, search and Git requests use the occurrence's backend.
  File requests validate the browsing root and keep request paths lexically
  under it. Symlinks and junctions inside that root can resolve to targets
  outside the checkout; paths into the browsing root's `.git` are refused
  (`packages/server-rs/src/files/resolve.rs`, `packages/server-rs/src/fs_util/links.rs`).
  A conversation's file link outside its project, where the computer cannot open
  it with its system (saved server, browser, phone), reads it read-only through
  the occurrence's `/api/filesystem/files/content`
  (`packages/rune-app/src/chat/links/project.rs`). Local desktop Open/Reveal/Terminal
  actions first revalidate the target and are offered only for a local backend
  (`packages/rune-app/src/files/view/actions.rs`).
- Listings attempt a nonrecursive watch on the resolved physical target before
  reading. If registration fails, the server drops the attempted subscription
  and continues the listing. A later listing can retry. Logical aliases keep
  their listing subscriptions. One host watcher multiplexes up to 256 recent
  listing entries; replacement rebinds identity,
  and workspace/checkout removal retires its watches. `workspace.filesChanged`
  names the workspace and changed listing scope
  (`packages/server-rs/src/files/watch.rs`).
- [Git mutations](../packages/server-rs/src/git/mod.rs) capture the opened
  folder at admission. [Stage a file](../packages/server-rs/src/git/tests/status_and_staging.rs)
  from the repository root and close that tab during the write. Other
  openings of the same folder still receive `workspace.filesChanged`.
  For a tab opened at `pkg`, [`emit_git_changed`](../packages/server-rs/src/worktrees/inventory/cache.rs)
  looks up the checkout in the latest cached [registration or discovery
  result](WORKTREE_SESSION_PLACEMENT.md#why-does-a-checkout-lookup-wait-for-discovery).
  It sends the tab's own directory once. The [Git panel](../packages/rune-app/src/git/refresh.rs)
  matches both workspace and directory. A [newer list](../packages/server-rs/src/worktrees/inventory/cache_tests/authority_and_registration.rs)
  that omits a linked checkout ends notifications for that projection.
- `/api/workspaces/:id/files/preview` works in the exact opened folder without
  Git or a worktree inventory. It reads up to 5 MiB as base64 and returns
  the quoted SHA-256 version as `version` and `ETag`. `PUT
  /api/workspaces/:id/files/content` accepts one version selector
  (`expectedVersion` or `If-Match`), or neither for an unconditional save.
  The backend rejects contents over 5 MiB before writing.
  Both selectors, repeated `If-Match` headers, an empty body selector or a
  blank header return 400. A save fences both the browsing checkout and the
  resolved target against deletion through the blocking write, including
  when a link leads outside the checkout. It writes the resolved target
  and serializes by resolved path and, for an existing file, by physical file
  identity. Reading that identity opens the target for writing before staging,
  even for a replacement save. A target that cannot be opened for writing is
  refused. The server rechecks both identities under the locks; a conditional
  save compares the supplied version with bytes from the current
  handle, so hard-link aliases share the version check. A conditional save
  returns 409 for a missing target, a mismatched version or a target that
  grew beyond 5 MiB. Success returns 204 with the new `ETag`
  (`packages/server-rs/src/files/preview.rs`,
  `packages/server-rs/src/files/put.rs`; see
  [Saving a source file](#saving-a-source-file) for Rune's pre-`PUT` checks).
- The server stages and flushes data alongside the resolved target before
  replacement. Immediately before publication it rechecks the parent and
  target identities and compares the expected version again for a conditional
  save. Edits made during staging can therefore produce a conflict. New files
  publish without clobbering a concurrently created
  target, using an exclusive publication operation or exclusive create when
  the filesystem requires that fallback. Symlinks retain their target. Replace
  retains Unix ownership and ordinary permission bits, copies supported ACLs
  and extended attributes on Linux/macOS, and uses `ReplaceFileW` on Windows
  to preserve the DACL and named streams. Hard links and supported
  replacement limitations use a verified in-place write. For example, a
  writable file can use that fallback when its parent denies staging. The
  original must fit the 5 MiB bound. The server syncs its backup and
  `original-path.json` in the private data directory. Before writing, it
  rereads the file and rejects changed bytes even for an unconditional save.
  Write failure triggers restoration of the original. A failed restoration retains the backup
  and its `original-path.json`; the HTTP 500 response
  and server log give the backup path
  (`packages/server-rs/src/files/save.rs`).
- A successful save invalidates cached and in-flight file searches covering
  the logical path or resolved target, including searches through links from
  other workspaces (`packages/server-rs/src/search/cache.rs`).
- `GET /api/workspaces/:id/files/content-search` (`directory`, optional
  `worktree`, required single-line Unicode literal `q` with significant spaces
  up to 512 bytes, `case_sensitive` default `false`, `limit` 1..200 default
  100) searches preview-readable UTF-8 text files (up to 5 MiB, NUL-free) in
  the selected workspace or owned worktree without requiring a session. Unlike
  `files/search`, traversal stays physically confined to the canonical checkout
  root: symlinks and Windows reparse points resolving outside the root or into
  protected names (`.git`, reserved names) are skipped, and canonical directory
  identities prevent loop or duplicate traversal. VCS directories (`.git`,
  `.hg`, `.svn`), default ignored build/dependency directories, `.ignore`
  rules, and project `.gitignore` rules (when `respectGitignore` is enabled)
  are excluded. Four searches can run at once; saturation returns 503 with
  `Retry-After: 1`. Dropping a request signals cancellation. `truncated: true`
  indicates that a scan budget (10,000 files, 64 MiB, 5,000 directories or
  5 s), the response budget (512 KiB) or the result limit stopped the scan.
  Each line contributes up to 32 matches within an excerpt of 400 bytes,
  expanded to fit a longer first match. Each matching line returns a
  preview-valid relative `path`, 1-based `line` (initial UTF-8 BOM stripped;
  `\r\n`, `\n` and `\r` each count as one line break), a terminator-free UTF-8
  `text` excerpt, and sorted disjoint non-empty UTF-8 byte ranges `submatches`
  relative to `text` (`packages/server-rs/src/files/content_search/`,
  `crates/codenomad-client/src/files/content_search.rs`). `Backend::search_file_contents`
  validates the response bounds and maps missing routes (non-workspace 404) or
  503/501 to `FileError::Unavailable` while preserving
  `FileError::WorkspaceUnavailable` and access errors.
- Staging passes exact, NUL-delimited names to `git update-index` with the
  host's clean filters and newline normalization. Staging accepts directories
  only as indexed gitlinks. If a directory replaces a selected file, staging
  leaves its children untouched
  (`packages/server-rs/src/git/mod.rs`, `packages/server-rs/src/git/stage_scope.rs`).
- Unstage removes the selected index entries before restoring exact file
  and gitlink entries from the captured HEAD. Selecting both ends of a
  rename works in either direction between `p` and `p/child`. An unselected
  ancestor or descendant survives even if indexed after validation. Each
  request publishes its index changes atomically across command batches.
  On an unborn branch, unstage uses `git rm --cached`. Working files stay
  intact (`packages/server-rs/src/git/unstage.rs`, `packages/server-rs/src/git/mod.rs`).
- Git history pages carry up to 50 commits and pin subsequent pages to the
  initial HEAD. Commit details use full object IDs and accept only paths in the
  commit's changed-file list. Diffs compare against the first parent (an empty
  side for a root commit), preserving rename paths. Image diffs use exact
  historical bytes from Git
  (`packages/server-rs/src/git/history.rs`).
- Changes paths are relative to the browsed folder, including subfolders.
  Commits paths are relative to the checkout root. On POSIX, the server
  preserves literal backslashes in listings, search, preview, save and Git.
  For compatibility with servers that treat backslashes as separators on
  preview or save, the Workspace client skips only names containing them
  and keeps their siblings visible. Git stage and unstage use `/literal`
  routes for paths with edge whitespace or backslashes
  (`crates/codenomad-client/src/files.rs`, `crates/codenomad-client/src/git.rs`).

## Agent conventions

- Keep document drafts and preview reads independent of tree visibility.
  Revalidate the exact file and checkout on Save; never overwrite a dirty draft
  with a passive refresh.
- Keep watches demand-driven and nonrecursive. Reuse shared row controls,
  cancellable read lanes and version fences for new Files operations.
