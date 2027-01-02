# Worktree lookup discovery and family transactions

Part of [WORKTREE_SESSION_PLACEMENT.md](WORKTREE_SESSION_PLACEMENT.md).

### Why does a checkout lookup wait for discovery?

Start with the target the server must prove. A picker can still show the
last good list while the server checks a request.

| Request | What to compare |
|---|---|
| [Session placement lookup](../packages/server-rs/src/worktrees/mod.rs) | A read (`placement_for`) accepts any spelling of the opened folder and resolves a linked checkout without waiting for Git. `placement_verified`, used by writes and cleanup, accepts the exact opened Location directly and looks a linked checkout up in current inventory. A [family move](#family-transactions) starts with a fresh inventory. |
| [Git](../packages/server-rs/src/git/mod.rs) | `repo_target` resolves a slug, including `root`, to a direct folder. On a cached hit, check which identity the root proof already covers and which `target_tree_live` verifies separately. |
| [Files](../packages/server-rs/src/files/resolve.rs) | `select` can use the opened folder directly. For a linked target, `pick_tree` requires the slug and directory to identify the same tree when both are supplied. |
| [Conversation owner](../packages/server-rs/src/worktrees/ownership/mod.rs) | `resolve_session_ownership` prefers an exact open folder. The [agent tools](../packages/server-rs/src/tool_link.rs) can look up a linked conversation before the first display read or after `worktree.updated`. A current registration and live checkout suffice. |

When these lookups need inventory, check
[`is_http_inventory_warm`](../packages/server-rs/src/worktrees/inventory/cache.rs).
A current, idle discovery entry within its freshness TTL goes straight to
`Validated`. Otherwise the lookup tries `Registered` first, even during
discovery. A registered scan reads `GET /api/worktree` and checks the Git
checkout. If the root is registered but the requested sibling is absent
from that list, the lookup falls back to `Validated`, which can reuse a
current discovery result. For a conversation owner, a missing root or a
failed registration probe takes the same path. A failed discovery ends the
lookup for that workspace. For the other three lookups a missing root makes
the [HTTP reader](../packages/server-rs/src/worktrees/inventory/cache/http.rs)
request `Fresh` discovery itself.

In the [cold lookup fixture](../packages/server-rs/src/worktrees/root_probe_tests/registered_fast_path.rs),
keep the linked folder on disk and change only when OpenCode lists it.
Count `POST /api/worktree/refresh` calls per lookup: zero when registered,
one when hidden until refresh. Compare the
[root and revocation cases](../packages/server-rs/src/worktrees/inventory/cache_tests/authority_and_registration.rs):
discovery can revoke a proof while the folder is still live.

For a slow request, match `workspace` and time in the
[server log](../packages/server-rs/src/worktrees/inventory/timing.rs).
Scans and waits log a warning at three seconds; use debug logging for
shorter samples.
`worktree wait kind=join` shares a scan; `wait_previous` waits for an
invalidated scan to finish. On `worktree scan`, compare `source=http-registered`
and `source=http-discovery`. Separate `native_refresh_ms` from time waiting
to list (`list_lock_ms`), the list itself (`native_list_ms`) and Git
(`git_worktree_list_ms`). Use `total_ms` for elapsed time: phases overlap.

### Family transactions

The server validates the requested session's ancestry and traverses the
resulting root's descendants. Evacuation applies the same check to sessions
on the removed checkout. Unrelated orphans stay outside the transaction
(`packages/server-rs/src/worktrees/linked/placement.rs`,
`packages/server-rs/src/worktrees/linked/remove.rs`).

Placement and removal share the repository lock through verification and
rollback. Placement starts from a fresh checkout inventory and takes deletion
permits for the destination and every source checkout, then blocks conflicting
requests for each family member. It scans project sessions once per attempt and
verifies the selected root and its project-scoped children before dispatch.
A changed family at admission triggers a bounded retry for placement and
stops evacuation. Ordinary moves allow HEAD to advance; work-item moves also
require the pinned branch and revision.

#### Moving a split family across worktrees

Why can a move of three conversations make two native requests and leave
the family split after an error? In the [rollback fixture](../packages/server-rs/src/worktrees/linked/rollback_and_race_tests/rollback_guards.rs),
the parent and one child start in `repo`. A second child starts in `wt-other`.
The user wants all three in `wt-feature`. Follow `move_members` in
[`placement.rs`](../packages/server-rs/src/worktrees/linked/placement.rs).

1. **Move the parent.** `same_location_groups` divides the family into
   subtrees sharing a Location. The server skips roots already at the
   destination. It verifies checkout identities and family inactivity,
   marks the first group dispatched, then moves `ses_place_rb_root`. The
   [native descendant cascade](https://github.com/anomalyco/opencode/blob/v2.4.5/packages/core/src/session/move.ts#L169-L183)
   moves `ses_place_rb_child`; the server verifies both at `wt-feature`.
2. **Move the other child.** The server rechecks the pending subtree at
   `wt-other` and stops on a change. It records dispatch before calling
   native move so that rollback also checks a request that returned an error.
   Success requires verifying the whole family and the destination after
   the last move. In this example the move of `ses_place_rb_fail` returns 500.
3. **Guarded rollback.** Rollback checks family inactivity, then walks
   dispatched members parent-first. Before moving a member back, it checks
   original checkout identity, expected Location, inactivity and
   `rollback_cascade`. An unsent child joins a cascade only from its original
   Location; the server tracks each cascaded child's Location for its turn.
   When `ses_place_rb_child` turns `busy`, `inactive` returns HTTP 409
   (`Active sessions block this operation`). When `ses_place_rb_intruder`
   appears under `ses_place_rb_root` at `wt-feature`, `rollback_cascade`
   returns HTTP 409 (`Session move requires manual recovery`). Only the two
   forward calls occur. Check each session's current directory before retrying.

#### Disconnection and removal

A disconnected observer cancels admission before dispatch. After dispatch,
verification and rollback can continue after tab closure using the original
native endpoint, project and physical workspace. Each subsequent forward
move still requires a live principal and current workspace.

Removal blocks and drains the checkout being deleted, the evacuation
destination, and the checkouts implicated by the affected families. The
server rereads the family inventory under those fences and refuses evacuation
if it now requires a checkout outside the fenced set. Before deletion it
moves entire affected families after verifying each source session,
including members already in other checkouts,
and verifies that every member reached the opened workspace's exact native
Location (the `root` inventory row's service directory), which may be a nested
folder or a linked checkout. An ambiguous deletion leaves evacuated sessions
at that Location. A confirmed failure allows rollback only under family
placement guards after revalidating the checkout and checking each session's
project, placement, inactivity and `rollback_cascade` before moving it back.
The server verifies each restored placement
([`remove.rs`](../packages/server-rs/src/worktrees/linked/remove.rs),
`remove_rollback_guards_active_descendants_unexpected_children_and_placement_state`
in
[`rollback_guards.rs`](../packages/server-rs/src/worktrees/linked/rollback_and_race_tests/rollback_guards.rs)).

The shared physical-checkout deletion fence drains admitted operations and
holds the removal target against overlapping opens. An admitted proxy write
holds its permit while draining the native response, up to 60 seconds after
the observer detaches (`packages/server-rs/src/worktrees/fence.rs`,
`packages/server-rs/src/opencode_proxy/proxy_write.rs`).

On observing a move away from the session's bound directory, the client
cancels the old transport and rejects queued commands. Rune suspends the
old reader, revokes its prefetch and schedules a rebind if the conversation
is still selected (`crates/codenomad-client/src/recovery/transport/`,
`packages/rune-app/src/chat/events/workspace.rs`).

Rune retains the draft and reading anchor when rebinding a verified move.
After an acknowledged move response, releasing the UI hold requires a
complete native-project inventory, an exact placement read for the selected
session, and activity reads covering the directories of both the surviving
affected members and the current family. When the move left no event stream
vouching for the server, the client attests it again, then repeats those
reads; only a failed attestation or read asks the user to retry. After a lost
acknowledgement or a server error (5xx), the family stays held. Once an event
stream vouches for the server again, **Retry** does the same reads, then releases
the family where it is found. If the server is still moving it, it refuses to
change its conversations
(`fence::try_block` in `packages/server-rs/src/worktrees/linked/placement.rs`).
Never replay the move to infer its outcome
(`packages/rune-app/src/launcher/placement.rs`,
`packages/rune-app/src/git/binding.rs`).
