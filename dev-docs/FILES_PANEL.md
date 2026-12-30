# Files panel

The right panel has three modes: **Workspace** (the default lazy tree),
**Changes** (staged and unstaged files), and **Commits** (paginated history and
commit details). Browsing a checkout is independent of conversation placement.
For a panel script that moves a conversation to an issue or pull request,
follow [work item branch selection and approval](PANEL_EXTENSIONS_HOST.md#opening-a-work-item-in-a-worktree).
Rune's `packages/rune-app/src/files/` and `packages/rune-app/src/git/` retain
their display state with the occurrence. Switching modes leaves the central
reader open. With startup restoration enabled, Rune saves the occurrence's
selected Files mode and reapplies it after restart
(`packages/rune-app/src/workspace/mod.rs`,
`packages/rune-app/src/workspace/state/panel_state.rs`).

| Guide | Contents |
| --- | --- |
| [FILES_PANEL_READER.md](FILES_PANEL_READER.md) | Central reader and backend boundaries |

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
[server's checkout lookup](WORKTREE_FAMILY_TRANSACTIONS.md#why-does-a-checkout-lookup-wait-for-discovery).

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
  identify the target. [Replacement](ARCHITECTURE_BOUNDARIES.md#git-commit-replacement-path)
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

## Agent conventions

- Keep document drafts and preview reads independent of tree visibility.
  Revalidate the exact file and checkout on Save; never overwrite a dirty draft
  with a passive refresh.
- Keep watches demand-driven and nonrecursive. Reuse shared row controls,
  cancellable read lanes and version fences for new Files operations.
