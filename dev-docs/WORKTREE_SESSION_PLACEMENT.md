# Worktrees and conversation placement

| Sub-guide | Topics |
|---|---|
| [WORKTREE_FAMILY_TRANSACTIONS.md](WORKTREE_FAMILY_TRANSACTIONS.md) | Checkout lookup discovery waits and family transactions |

## Product/Git contract

A Git worktree has its own HEAD, index and working files and shares local
branch refs and objects. More than one conversation can use it. Selecting a
worktree moves a conversation's native execution context; browsing a worktree
in Files selects a read target. Conversation placement keeps the checkout's
files and Git state in place.

The composer selector can create a checkout and then move the conversation
family using the returned worktree identifier
(`packages/rune-app/src/shell/worktree_dialogs/`). The server resolves the
selected source worktree and starts a new branch at its committed HEAD; an
existing unused branch starts at its own commit. The default parent is
`.codenomad/worktrees` under the local main checkout. External registered
worktrees also appear in the inventory. Creation of a mirrored nested folder
requires that exact folder at the starting commit. On POSIX, `pkg\app`
and `pkg/app` are distinct paths.

`packages/server-rs/src/worktrees/linked/create.rs` takes shared deletion
permits for the registered checkouts and the creation parent. Under those
permits it rereads the inventory and refuses a changed or unavailable source.
It uses the repository-local `info/exclude` (`worktrees/exclude.rs`) for the default worktree parent
and calls native creation with the explicit source, commit and parent.
It verifies the new checkout's identity and starting commit. For detached
HEAD it runs `git switch`, respecting Git's refusal for a branch checked out
elsewhere. It accepts the requested branch if already attached and leaves
any other branch in place with a conflict. If `git switch` fails, it requests
non-forced native deletion only if the same checkout remains removable and
detached at the starting commit.

HTTP 204 acknowledges deletion without a body. Any other
successful status requires parseable JSON within 16 KiB; an oversized or
invalid body leaves deletion uncertain
(`packages/server-rs/src/worktrees/linked.rs`).

Ordinary removal checks for other open workspaces and session-family blockers
and keeps the branch and conversation history. After native deletion succeeds,
Rust returns HTTP 204 if the refreshed inventory lacks the slug and
`Path::exists()` returns false for the registered checkout path. That call
also returns false when filesystem metadata cannot be read. The main checkout,
locked worktrees and other non-removable targets are refused in both modes.
By default Rust checks Git cleanliness before and after evacuation.
Rune offers an unchecked **Force** checkbox when the backend advertises
`force-worktree-delete`. Checking it skips only the server's two cleanliness checks and
forwards `force: true` to native deletion; ownership, session and running
terminal safeguards still apply (`packages/server-rs/src/worktrees/linked/remove.rs`).

The [isolated Rust fixture](NATIVE_FIXTURES.md#rust-server-fixtures),
`npm run test:native:opencode-location -- <absolute-private-cli>`, covers
native project identity, family placement, evacuation rollback, selected
HEAD, nested workspaces, create/remove and held discovery.
`test:native:worktree-management` covers creation, inventory and relay
isolation; `test:native:worktree-families` covers child-initiated placement
and rollback after evacuation.

## Shared model, explicit user choice

| Identity | Meaning |
| --- | --- |
| Native project | Repository identity, which can be shared by independent clones. |
| Native session Location | Working directory and Location-scoped services. |
| Workspace occurrence | One opened folder, owned checkout scope and tab state. |
| Tool working directory | A one-operation override that leaves native placement intact. |

### Local workspace scope

`packages/server-rs/src/worktrees/inventory/` combines native registrations
with a physical Git checkout proof and branch/HEAD annotations. The opened
checkout uses `root`. Other slugs bind the paths and filesystem identities
of the checkout root, Git administrative directory and common directory.
Replacing a checkout at the same path changes its slug; switching branches
or advancing HEAD preserves it. WSL keeps host and service paths distinct.
A registered checkout missing the mirrored project
subfolder stays in the inventory with `nestedFolderMissing`. Rune excludes it
as a placement target (`packages/rune-app/src/launcher/placement.rs`). The Rust
family-move route can forward that row's service directory by slug; the
[native move service](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/core/src/session/move.ts#L82-L87)
rejects an absent destination before relocating the session. History and
media can prove ownership of a genuinely absent projected folder under its
verified checkout. Path resolution anchors it at the nearest existing
directory; dangling symlinks and indeterminate filesystem errors fail
the proof (`packages/server-rs/src/worktrees/inventory/tree.rs`,
`packages/server-rs/src/worktrees/ownership/media_path.rs`).

The [inventory scan](../packages/server-rs/src/worktrees/inventory/discovery.rs)
intersects native registrations with `git worktree list --porcelain -z`
and physical Git identity. If a candidate from the native list is missing
from the concurrent Git listing, the server repeats the Git listing once.
Normal linked checkout validation checks Git administrative files.
Effective root overrides, unresolved or topology-affecting conditional includes
and applicable `config.worktree` files require Git verification. Checkout
validation can omit a vanished Git layout; a changed layout that still exists
rejects the scan. Before publication, changes to effective configuration or any
retained layout also reject the scan
(`packages/server-rs/src/worktrees/inventory.rs`,
`packages/server-rs/src/worktrees/inventory/config.rs`,
`packages/server-rs/src/worktrees/inventory/scan.rs`).
During creation, each inventory read after native creation and after branch
attachment retries once on `CONFIG_CHANGED_ERROR`. Only the read repeats
(`packages/server-rs/src/worktrees/linked/create.rs`).

After lazy invalidation, the display inventory can serve the last good
snapshot while revalidating. If discovery is empty without a blocking
invalidation and the registered-only lane holds a fresh snapshot, a cached
display read returns that snapshot immediately and starts one background
discovery refresh. Create, remove, place and Git initialization
require validation: even a cached display read waits for a new scan.
Repository scans (`POST /api/worktree/refresh`, `GET /api/worktree`,
`git worktree list`, sibling verification) are coalesced and cached per
`(common, common_id, kind)` across open workspaces on the same repository,
keeping `Registered` reads independent of `Discovery`, keeping `sse_entries`
separate (SSE joins an in-flight `Discovery` scan or reuses a completed one
within the event freshness window), and honoring immediate invalidation (`worktree.updated`,
blocking resets, and `?fresh=true`).
Freshness TTL scales with scan duration (`12×`, clamped `10 s` to `180 s`),
failure backoff scales with scan duration (`4×`, clamped `10 s` to `60 s`), and
SSE event freshness keeps a `4 s` floor (`2/5` of TTL). On a warm cache miss
even after `refreshed_on_miss`, the server compares `<common>/worktrees` against
the scan snapshot so terminal `git worktree add`/`remove` triggers one refresh
without rescanning repeated foreign misses. On cold inventory:
`native_project_with_git_status` checks `scope_root`; single-directory probes
(session listing, background shells, and location admission) and small
`verify_session_list_batch` calls (up to `16` linked paths) verify registered
directories with `config_keeps_worktree` and physical Git proofs before
falling back to a full scan; and `GET /api/project` filters distinct non-root
`sandboxes` with `config_keeps_worktree` plus physical same-repository proof
(falling back to registered/validated inventory when config is ambiguous or any
sandbox is indeterminate).
Conversation reads (session GET, message list, `session-history/*`) never wait
for Git when the filesystem can answer. They use the last known catalogue, expired
or invalidated included, after checking the checkout on disk; a folder it does
not list is owned when filesystem discovery finds the opened repository's common
Git directory. Unless a snapshot is fresh, the inventory proof then runs after the
response with the same native calls as an awaited one (`refresh_after_read`:
registrations first, discovery only when they cannot prove the folder), one at a
time per workspace and none for 10 s after a failure. An ambiguous layout, a
configuration that may move a worktree (`core.worktree`, `core.bare`, includes), a
Git environment override or a foreign owner waits for a scan.
Deleting, renaming and archiving a conversation change its row alone and prove its
folder the same way, at admission and again under the mutation fence, without the
opened folder's `exact_root_supported`. A session `PATCH` naming any field besides
`title` and `archived` keeps the write proof, as do other writes, cleanup, pruning
and strict media (`packages/server-rs/src/worktrees/ownership/media_path/read_fast.rs`).
Session and location reads also admit a folder inside a checkout, under that
checkout's placement; a folder holding its own repository is refused.
The project-filtered session list admits the same subfolders of a Git checkout, and
a permissions change of such a session takes the ownership proof of a message
sent to it (`packages/server-rs/src/worktrees/subfolder.rs`). Its export, import
presence, context usage, background jobs and favorite accept it too
(`conversation_proof`). A folder without Git
lists its own directory only. Rune lists a root session found inside a checkout.
On an ownership miss against a cached
validated inventory with a live root, eligible requests use
`RefreshOnMiss(generation)`, sharing at most one refresh per observed
generation. Event routing does not wait for Git when the filesystem can answer.
Every conversation event takes this path, `session.inbox.*` included: a
conversation's lane is ordered, so one Git wait holds the reply behind it. It
checks the last known catalogue on disk, then owns a checkout of the opened
repository or refuses an unrelated folder from the filesystem alone, while its
registered-only catalogue refreshes on its own flight. While the inventory finds no
usable Git, the filesystem only refuses. When the opened repository's config may
move its worktree (`core.worktree`, `include`), events and reads leave the verdict
to Git. `worktree.updated` invalidates the inventory and permission-receipt scan of
its `data.projectID`, or all of them when it carries none; authority checks repeat
only for workspaces of that project or of an unknown one, and a non-Git answer
expires with it.
Physical checkout/Git identity and workspace generation fence late results
(`packages/server-rs/src/worktrees/ownership/mod.rs`,
`packages/server-rs/src/worktrees/inventory/cache.rs`).

The shared inventory allows three restarts of an invalidated authoritative
read. Exhausting that budget returns an upstream error
(`packages/server-rs/src/worktrees/inventory/cache/http.rs`).

#### What does an activity cursor cover?

Each [active request](../packages/server-rs/src/opencode_proxy/active_sessions.rs)
reads native activity again and sorts the IDs. The server binds `nextCursor`
to the [workspace, last checked ID and placement revision](../packages/server-rs/src/app.rs).
`after` resumes beyond that ID. A change at or before it can leave an
active conversation behind the cursor. The [move fixture](../packages/server-rs/src/worktrees/root_probe_tests/active_sessions_fences.rs)
reports a move for `ses_00_inbound` between pages. The next response includes
`ses_03_tail` **and** `incomplete: true`. Follow the
[Working marker](SESSION_RECOVERY.md#the-last-activity-page-is-empty-but-working-remains)
through the next read.

Keep the two page sizes separate. The [135-session fixture](../packages/server-rs/src/worktrees/root_probe_tests/active_sessions_paged_bounds.rs)
returns 128 active IDs, then seven. To place those IDs,
[`batch_place`](../packages/server-rs/src/opencode_proxy/active_sessions/paged.rs)
can read up to two scoped catalogue pages of 100 rows each and share
checkout proofs by directory. [Individual lookups](../packages/server-rs/src/opencode_proxy/active_sessions/scan.rs)
(`GET /api/session/{id}` and a directory proof) cover IDs outside that
pass, including mid-scan updates, `"global"` sessions and `MissingGit`
workspaces, within the same request deadline.

Compare the [two timeout cases](../packages/server-rs/src/worktrees/root_probe_tests/active_sessions_paged.rs).
The short [page budget](../packages/server-rs/src/opencode_proxy/active_sessions/budgets.rs)
starts only with warm discovery inventory and a first classification.
A slow catalogue continuation can leave `ses_first` and a cursor. Running
out of time on the final physical proof returns HTTP 502.

Before HTTP 200, the [publication check](../packages/server-rs/src/opencode_proxy/active_sessions/publish.rs)
arms live watchers, verifies physical proofs and confirms the surviving
placements. With multiple targets it checks them again in reverse order.
The paginated path batches IDs covered by the initial catalogue pass and
checks the others individually. A placement change can trigger a full
recheck. [`CancelWrite`](../packages/server-rs/src/opencode_proxy/active_sessions/response.rs)
keeps checking proofs and placements while a write stalls. Unpaginated
cleanup requires complete verification.

In the [concurrent response fixture](../packages/server-rs/src/worktrees/root_probe_tests/active_sessions_perf.rs),
16 responses share a watch on a linked checkout. Consuming 14 leaves two
references. Removing the checkout's `.git` file revokes both remaining
responses. The [registry](../packages/server-rs/src/opencode_proxy/active_sessions/watcher.rs)
detaches each subscriber immediately and releases the OS watch on the last
reference. `PendingUnwatch` owns that release from the time it is queued.
The [shutdown fixture](../packages/server-rs/src/opencode_proxy/active_sessions/watcher/tests.rs)
drops the last lease after Tokio's blocking pool closes and checks that
the registry has zero subscribers, pending releases and watched paths.

#### An active session lookup failed

In the [pre-init fixture](../packages/server-rs/src/opencode_proxy/regression_proxy.rs),
`ses_pre_init` is running in a checkout but still belongs to the native
project `"global"`. The Git project list is empty. Compare both requests
from the main checkout and again from the linked checkout:

| Evidence for `ses_pre_init` | Paginated activity | [Unpaginated activity for cleanup](SESSION_LIFECYCLE_RECOVERY.md#cleanup-stops-before-the-first-post) |
|---|---|---|
| The individual session read returns its owned directory. | Running | Running |
| The read fails with 500 and the directory list contains the session. | HTTP 200, `incomplete: true` | HTTP 502 |
| The read still fails but all relevant lists finish without the session. | Complete empty map | Complete empty map |

The [fallback](../packages/server-rs/src/opencode_proxy/active_sessions/catalogue.rs)
answers whether the failed IDs can safely be omitted. When a project
search leaves IDs unseen, it also searches the service directories of
the validated checkouts. Look for `order=asc` at the start of each scope.
The [eight-page budget](../packages/server-rs/src/opencode_proxy/active_sessions/budgets.rs)
is shared across scopes and continuations. With eight or more checkouts,
`pre_init_directories` stops before the directory queries because the
project already used at least one page. Finding an owned match or
running out of pages before the search finishes leaves the
[scan](../packages/server-rs/src/opencode_proxy/active_sessions/scan.rs)
unresolved. In the [stalled lookup case](../packages/server-rs/src/worktrees/root_probe_tests/active_sessions.rs),
the lists rule out `ses_foreign` and both requests retain `ses_linked`.

#### Which checkout proofs authorize a request?

Non-root strict media reads that reach inventory admission scan fresh
against the captured native endpoint. The server checks that endpoint and
workspace before and after the private directory proof. An inventory
revision change forces a retry; four invalidated attempts fail the read
(`packages/server-rs/src/worktrees/ownership/media_path.rs`).

Addressed session mutations require `exact_root_supported` before admission, except
those of the conversation's row alone.
For Git workspaces the proof checks the native Location and project against
the opened physical checkout. It verifies the common Git directory and
live identities of the opened and main checkouts independently of sibling
inventory size
(`packages/server-rs/src/opencode_proxy/prepare.rs`,
`packages/server-rs/src/worktrees/inventory.rs`).
Before dispatch, the proxy reacquires any admitted checkout proof under the
mutation fence and compares it with the original proof. It rereads native
session placement and rechecks the physical directory identity and live
checkout. A change to the target blocks dispatch
(`packages/server-rs/src/opencode_proxy/mutation/recheck.rs`).

Directories named by prompt inputs have a separate ownership fence, including
prospective subfolders. The proxy resolves them again before admission,
includes their checkout keys in the deletion permit, and rechecks the
resolved paths and captured ownership authority before forwarding
(`packages/server-rs/src/opencode_proxy/mutation/pre_send.rs`,
`packages/server-rs/src/opencode_proxy/dispatch.rs`).

The Rust proxy returns exact registered placement on an opted-in session GET.
A proven foreign placement uses `session_located_elsewhere`; a failed
ownership probe stays an error. For catalogue projection, Rune uses the
opened folder and exact host or service worktree paths to find family roots.
An explicitly selected session can also establish its family's root.
Served or selected children retain their ancestor chain in the projected
family. Rune inventories non-Git folders by directory. A partial page keeps
known worktree rows. When worktree inventory fails, Rune keeps known linked
rows even if the fallback directory listing is complete. A passive refresh
clears the separate linked rows when a complete, authoritative listing covers
linked conversations. For a Git repository whose native project ID is `null`
or `"global"`, a complete fallback directory listing also clears linked rows
when fresh worktree inventory confirms an uncertain linked checkout is absent
between two `LocationUnavailable` reads
(`packages/rune-app/src/workspace/state/catalogue.rs`,
`packages/rune-app/src/launcher/sessions/`). An authoritative departure
clears the affected conversation's display projection and preserves drafts.

The first event after opening an idle conversation can be a move naming
only its destination. The [placement GET](../packages/server-rs/src/opencode_proxy/prepare.rs)
by ID alone registers its workspace with the relay on successful admission.
The [delivery lock](../packages/server-rs/src/events/bridge/delivery.rs)
orders registration against a move. If the move arrived during the read,
the proxy repeats the read under its original deadline, including when a
late refusal would hide a conversation that just returned. Directory probes
and refused reads leave the recipients unchanged. Compare both orders in
[the unopened clone fixture](../scripts/test-opencode-location-native.mjs).
For a nested repository, compare the [filesystem check](../packages/server-rs/src/worktrees/ownership/media_path/read_fast.rs)
with the [inventory path](../packages/server-rs/src/worktrees/mod.rs) when
Git configuration includes another file. A plain folder can lose the
conversation to a repository inside it. In a Git project, a successful
inventory miss and two distinct Git common directories prove departure.

For a move with a payload destination directory and no `workspaceID` in
that Location, the relay sends to owners of the resolved local event location,
verified destination owners, and remembered recipients. It resolves the event
location from the envelope or, when unresolved, a native point read of the
session. The relay remembers verified destination owners for the next move.
It forgets a recipient on delivery if destination ownership is rejected or
unavailable. The relay requests a resync on lookup failure only for a
workspace that did not receive the move. Outside this move path, a foreign
native workspace scope can trigger a resync for remembered recipients in
place of move delivery. Moves and
deletes retain per-session order; stream generation fences ownership checks
(`packages/server-rs/src/events/bridge/delivery.rs`).

## Session placement instructions

Rune requires the native `codenomad.session-placement` instruction update
to succeed before dispatching a prompt, slash command or shell command. A
failed update rejects the submission. The instruction uses the default
worktree parent from the displayed inventory, without rechecking it at send
time (`packages/rune-app/src/git/mod.rs`). The server derives the path from
the main checkout. At worktree creation it creates the parent if needed
and checks its resolved path (`packages/server-rs/src/worktrees/inventory.rs`,
`packages/server-rs/src/worktrees/linked/create.rs`). The separate
`codenomad.voice-mode` update is best-effort
(`crates/codenomad-client/src/session_instructions.rs`,
`crates/codenomad-client/src/recovery/receipts.rs`).

The entry is short: one project, a move as a separate action, the default
parent when known, and the call to make before creating a worktree or moving a
conversation. `tools.codenomad.help({topic: "worktrees"})`, which the server
[gives in Code Mode](AGENT_MEMORY.md#native-tool), answers the full rules
(`packages/server-rs/src/help/mod.rs`).

Create a checkout and move the conversation as separate actions. A request to
continue the conversation's task in the worktree authorizes a move unless
the user asks to keep the current attachment. Use `workdir` for a one-off
operation and read the target's applicable instructions. Keep a confirmed
move as the attachment. An agent's native `session_move` attempts to cascade
to descendants connected through the same Location. Use CodeNomad's guarded
UI transaction to move the complete family when its members span Locations.

## Directory spelling

Use the execution host's exact location spelling. Preserve POSIX case and
resolve physical aliases at the ownership boundary. For a missing conversation,
compare its exact session read, directory-scoped inventory and workspace proof.

## Agent conventions

- Keep native strategy discovery out of event routing. Establish checkout
  authority from current filesystem evidence, and never await Git for an event the
  filesystem can answer.
- Concurrent root-only and common-directory Git probes share a queued command
  for the same path and probe kind. Slot acquisition closes the probe to new
  callers before Git starts; last-waiter cancellation removes an abandoned
  entry. Each caller retains its physical and inventory checks.
- Keep creation, family moves and removal under the existing physical identity
  and deletion fences. Use native worktree mutation APIs and Git for checkout
  proof and branch attachment.
