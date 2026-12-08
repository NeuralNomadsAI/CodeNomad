# Authoritative session recovery

## Contract

Rune reconciles catalogue metadata, current native activity and pending
requests separately. `crates/codenomad-client/src/catalog/inventory.rs`
projects an explicit interrupted outcome when active, retrying and
pending-request facts permit. The idle boundary comes from native
`time.idle` and defaults to zero when absent. Interruption requires native
outcome or event evidence.

`packages/rune-app/src/workspace/state/idle_markers/` combines live events
and bounded activity/ancestry reads. An active snapshot can clear a working
marker by omission only when complete; newer activity events take precedence.
Pending requests keep their own coverage and override stale interruption
attention. Reconnect revalidates native state through read-only recovery.

## Display acknowledgement

Acknowledging an Interrupted badge clears its in-memory marker. Rune also
saves the per-tab, per-session `seenInterruptions` boundary if the catalogue
already has a native idle boundary newer than any saved acknowledgement.
A newer native boundary can show Interrupted again. Viewing the conversation
in the focused window with no pending interruption clears its ordinary Idle
marker across tracking tabs and marks its notifications read. These markers
drive display only; native activity, pending requests and send admission keep
their own authority
(`packages/rune-app/src/workspace/state/idle_markers/api.rs`,
`packages/rune-app/src/workspace/state/idle_markers/poll.rs`).

Remote tab Retry preserves its saved descriptor and validates its backend
again. See [remote opening ownership](PROJECTS.md#remote-opening-ownership).

## Blank-session cleanup

Automatic cleanup and confirmed **Scrub Sessions** share
`POST /api/workspaces/:id/session-cleanup/:sessionId`. Rune protects local
drafts, attachments and pending generation. A held slash or shell command
receipt or a pending conversation rebind also protects the session
(`packages/rune-app/src/workspace/state/cleanup.rs`). Rune skips candidates
with incomplete native preflight. Capturing a newly protected draft aborts
that session's pending cleanup preflight. Rune waits for the outcome of an
already dispatched delete
(`packages/rune-app/src/workspace/state/drafts/capture.rs`).
The server verifies exact placement and a
worktree deletion permit. It excludes favorites, archived sessions, forks,
schedule carriers and staged reverts, and requires complete empty child and
message pages, an empty candidate Form queue and inbox, and inactive native
execution. The permission read must match the candidate's directory. A
permission row blocks cleanup if its `sessionID` matches the candidate or
is missing or non-string. Permissions with another string ID can remain
queued. The final message and favorite checks precede removal
(`packages/rune-app/src/shell/blank_cleanup/`,
`packages/server-rs/src/sessions/cleanup.rs`).

The backend reserves a session across workspace occurrences and checks
addressed proxy mutations against that reservation. A proxy write acquires
the session's cleanup guard before dispatch, so cleanup skips a session
with an admitted write. The guard stays held while the native response
drains, up to 60 seconds after the observer detaches
(`packages/server-rs/src/opencode/proxy/prepare.rs`,
`packages/server-rs/src/opencode/proxy_write.rs`).

Favorites in every stored scope protect the favorited sessions and their
recorded ancestors. Adding a
favorite holds cleanup mutation guards for the target and each ancestor
through the saved write. An unreadable or changing protection store fails
closed; the backend verifies the state-file identity, length and timestamps
around the read (`packages/server-rs/src/sessions/favorites.rs`).
Client disconnect cancels preflight; after dispatch the reservation outlives
the observer. The native delete has a 60-second response deadline. HTTP
200 or 204 confirms deletion; every other result, including an explicit
upstream error or timeout, is uncertain unless absence was already observed.
While the backend runs, its in-memory hold blocks further cleanup and
addressed mutations until exact native absence or a deletion event proves
settlement. A backend restart clears the hold; settling deletion still
requires native evidence. The native delete
accepts the session ID, so other native clients can still write between proof
and removal.
Keep explicit row deletion on its own confirmed mutation path.
See [busy-session revert recovery](SESSION_HISTORY_NAVIGATION.md#busy-session-revert-recovery)
for staged undo.

## Draft recovery

Confirmed deletion recovers unsent text and attachments together. An active
editor can defer transfer until leaving the conversation. Recovery places
the bundle in the new-conversation slot if free, otherwise in a separate
recoverable local draft; it preserves sibling drafts and clear authority.
When creating a blank conversation, Rune adopts the new-conversation draft
if present, otherwise the first queued recovery by draft key. If the
new-conversation slot is free across matching tabs, Rune promotes the next
queued bundle into it (`packages/rune-app/src/workspace/state/drafts/deletion.rs`,
`packages/rune-app/src/workspace/state/drafts/closed.rs`).

When unselecting or switching conversations, or closing a tab and keeping
its drafts, Rune drains queued confirmations and captures the draft state
before processing deletion recovery. This keeps a confirmed prompt from
resurfacing as an unsent draft
(`packages/rune-app/src/workspace/state/lifecycle.rs`,
`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/tabs.rs`). If recovery cannot reserve a
destination for an unsent draft during tab close, Rune leaves the tab open
and keeps the deletion pending for retry
(`packages/rune-app/src/workspace/state/drafts/recovery.rs`).

An observed `session.deleted` event or a typed `NotFound` from an owned-session
probe authorizes transfer. The probe requires HTTP 404 with `_tag` set to
`SessionNotFoundError` and the exact `sessionID`; a generic 404 leaves the
draft associated with its session (`crates/codenomad-client/src/catalog/binding.rs`).
Reopening carries matching closed-occurrence deletion markers into the tab,
where they remain evidence for deferred recovery
(`packages/rune-app/src/workspace/state/lifecycle.rs`,
`packages/rune-app/src/workspace/state/drafts/recovery.rs`). Startup and
reopen probes require the same backend and current connection generation.
A current binding or presence evidence newer than the probe supersedes its
result (`packages/rune-app/src/workspace/state/drafts/probes.rs`). Partial
inventories, a verified move elsewhere and uncertain reads retain the
original association.

A closed occurrence stashes its draft bundles in memory. Each window retains
up to 16 ordinary closed occurrences and evicts the oldest first. Pending
prompts or commands exempt an occurrence from this eviction rule
(`packages/rune-app/src/workspace/state/tabs.rs`). The snapshot saves a
standalone closed occurrence only if it has pending prompts or commands,
or if it is marked for prompt receipts and has a saved draft
(`packages/rune-app/src/workspace/mod.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`). Ordinary closed drafts
can enter the snapshot through an eligible matching tab. Snapshot persistence
caps prompt and command receipts at 24 combined, preferring the active
conversation, then other open conversations, and trimming older receipts
first within each priority. Trimming a receipt can leave its draft text in
the snapshot without the corresponding send or command hold
(`packages/rune-app/src/workspace/save_snapshot.rs`).

Opening in the same project can claim eligible bundles after loading its
own snapshot. An exact saved workspace ID establishes precedence for that
occurrence; folder-only fallback fills untouched slots. While delivery is
pending, snapshots preserve each distinct eligible claimed bundle once for
restart, reconciling pending copies across matching open and stashed tabs
(`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`). A failed or early close
returns undelivered bundles, and a delivered bundle follows the receiving
occurrence.

An unconfirmed prompt blocks further ordinary sends in that conversation.
Unconfirmed slash and shell receipts block matching commands in the same
conversation. These holds survive reopening in the same window; after
restart, only receipts retained in the snapshot restore their holds. Rune
restores the attempted draft only when the composer can accept it without
displacing newer edits.
Never replay an unconfirmed attempt. A late confirmation clears only an
unchanged draft owned by that attempt. On reopening, an independent draft
from another tab inherits only the send hold, so the draft survives
confirmation even if its text is identical
(`packages/rune-app/src/composer/command_receipts.rs`,
`packages/rune-app/src/composer/actions/reconcile.rs`,
`packages/rune-app/src/workspace/state/drafts/delivery.rs`,
`packages/rune-app/src/workspace/state/drafts/receipts.rs`).

**Keep as draft** is enabled once the local prompt POST settles and no check
is pending. It releases the hold without sending only when the message
lookup returns `MessageNotFoundError` for the exact conversation and message
and a fresh activity read finds the conversation idle. A check that finds
the message, reports `Running` or fails leaves the hold in place. If a
newer running event arrives before Rune applies `MissingWhileIdle`, Rune
releases the hold and preserves the newer running state. On release, Rune
warns that the original message may still arrive or may have run and tells
the user to check the conversation and prompt queue before sending again
(`packages/rune-app/src/composer/actions/recover_draft.rs`,
`crates/codenomad-client/src/prompt_recovery.rs`).

Clearing a draft derived from a restored copy retires matching copies and
preserves independent sibling edits. The snapshot keeps a clear marker or
omits the matching copies directly when the marker would
exceed snapshot limits or a sibling has independent edits
(`packages/rune-app/src/workspace/state/drafts/capture.rs`,
`packages/rune-app/src/workspace/state/snapshot.rs`).
