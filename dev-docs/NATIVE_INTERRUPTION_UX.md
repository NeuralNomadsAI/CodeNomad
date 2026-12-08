# Native interruption UX

The shell slots `InterruptionDock` into the active session or the no-session
composer; navigating sessions moves it without recreating request editors, and
the composer stays mounted with its draft. The dock is non-modal; accent tokens
also colour its icon and leading border. Clicking the collapsed external-request
badge expands the selected request in place, like the project badge.

For keyboard heights too short for the whole stack, a measured minimum reserves
the header, footer and one usable input; the session stack then scrolls as a
whole instead of clipping controls, and field scrolling can chain into it.

## Ownership and navigation

The `codenomad-rs` workspace relay (`packages/server-rs/src/opencode/controls.rs`,
`packages/server-rs/src/sessions/pending.rs`, `packages/server-rs/src/sessions/receipts.rs`)
validates permission decisions (`once`, `always`, `reject`) and their optional
reason (4096 UTF-16 units), and validates the interruption query's optional
boolean `resume`. Permission and session Form actions check the exact pending
request and retain native not-found and already-settled responses. An owned
refusal permits targeted reconciliation during compaction. Permission receipt
preparation reuses the admitted snapshot; session identity and workspace
attachment are revalidated before forwarding.

- Native pending queues are authoritative; never decide from a transcript scan
  whether a request can be answered. Requests without a tool source use the same panel.
- External previews are labelled “Other conversation”; the label and strong title
  carry provenance independently of colour.
- Global Forms have no owning conversation. Their compact preview uses a distinct
  project-request label, supports in-place expansion and never invents a source link.
- Session-row selection with pending requests targets that session's request
  through `interruptionFocus`.
- The dock shows the request kind and source session; with several requests the
  position/count and arrows appear, disabling at the first/last request without
  wrapping. Selection stays pinned even when a permission arrives ahead of a
  question; only explicit navigation or settlement changes it. Keyed editors keep
  partial answers and rejection reasons through native object replacement.
- Collapse hides only the panel body; never cancel or refuse on collapse.
- Deferred session-activation focus must recheck the current input and modal owner
  when it runs, and expire when the pane deactivates or unmounts. An answer field
  focused during navigation retains keyboard input instead of yielding to the composer.
- Only the dock submits replies; transcript tools never register permission
  shortcuts, render response forms or keep interruption reveal state.
- Replies/cancellations go through the native stores, with their mutation error
  handling, pending-request reconciliation and global location headers. A global
  Form keeps the location of its live event or recovery snapshot, which those
  headers address. A failed request remains editable. Never replay a mutation
  automatically.
- Large permission diffs use bounded source access and the usual approval rules. Request/diff identity fences late clipboard completions.

## Transcript history

The `question` renderer displays question/answer pairs from native tool input and
`metadata.answers`. It works for live tool completion and rehydrated history; it
never invents a local assistant/user message or persists a parallel transcript.
Native completed answers remain readable there and are the authority; native
errors use the tool error renderer.

A provider/auth Form never gets a synthetic transcript receipt.

Permission decisions have a separate CodeNomad-owned durable receipt: request,
resources, confirmed decision (`once`, `always`, `reject`), and the supplied reason
when known. Receipts are read-only transcript annotations. A source message
anchors the receipt; requests without one remain available as session receipts.
Each page is bounded and ownership-checked. The transcript offers the next page
for as long as the server returns a continuation cursor.

Native permission events are ephemeral and replies omit the reason. CodeNomad
therefore captures confirmed replies and observed native settlements separately,
since a native settlement can come from another client or a cascade. Stored
automatic decisions retain their original provenance. A failed or ambiguous reply never becomes
a fabricated decision and is never replayed automatically. Decisions made while
CodeNomad was offline have no receipt; never reconstruct one from a tool's
success/error or from saved permission rules.

Permission snapshots and receipts live under the CodeNomad profile's
`permission-receipts` directory, in atomic per-request files. The namespace uses
the execution host, native discovery root and authenticated service channel;
credential rotation starts a new namespace. Session deletion removes its receipts.
Stored text is capped at 4096 characters and resources at 64 entries, without
native metadata or diffs. Reads return up to 100 receipts and scan at most
500 records per page, so an empty page can still have a continuation cursor.
Reconnect recovery enumerates loaded native Locations and filters them through
registered-only workspace ownership before querying pending permissions. This
includes descendant directories inside the project and its worktrees; it never
uses the daemon's default directory as a substitute or triggers strategy discovery.

## Conversation permissions

`GET`/`PUT /api/workspaces/:id/sessions/:sessionId/permission-mode` reads or sets
`{ mode: "autonomous" | "supervised" }` for the root of an owned conversation
family. Resolve `parentID` through owned sessions in the same native project;
a fork starts a separate family. A subagent response includes `rootSessionID`.
Read the route on selection, reconnect, and on a native `session.permissions`
event for the root. OpenCode owns evaluation and settlement from the session’s
ordered native `permissions` array (`action`, `resource`, `effect`) regardless
of client, including the TUI on the same service and session. CodeNomad replies
only to explicit decisions; stored automatic receipts remain readable.

**Status → Permissions** reads while the selected section is shown, including
when folded. The Autonomous and Supervised buttons and the folded header icon
share one family-mode snapshot. Reads use the secondary budget and coalesce
invalidations. A write preserves the last confirmed value until confirmation,
settles with an authoritative refresh and is never replayed after failure.
A failed read or disconnect marks the last value unconfirmed in either layout.
Reload permissions in the expanded section reads it again before editing is
available. Status customization normalizes saved section IDs before applying
order and visibility.

On the root, Autonomous contributes no rules. Supervised preserves the original session array
and appends `ask edit *` and `ask shell *`, then projects the effective global and
project configuration onto those two actions in order, followed by the session's
own matching rules. The projection preserves `deny` and `ask` and turns `allow`
into `ask`, keeping native ordering. Home-relative edit resources that need
expansion by the native config loader are refused if their native absolute path
cannot be established. The block takes precedence over agent-specific rules where
they overlap. CodeNomad reads the effective configuration at the conversation's
native Location when enabling Supervised and before forwarding a prompt, command
or shell from CodeNomad when the block can be verified. A send uses the native
rules as they stand when ownership cannot be verified. On first native
connection, reconnection, and `config.updated`, the backend also refreshes saved
Supervised sessions in the affected Locations in the background. A native
`session.permissions` event refreshes the block, projecting any changed root
rules before it and leaving trailing rules in place. An unchanged block
requires no write, including when the event echoes the backend's own update.
Native clients use the stored rules until the refresh completes.

Matching saved project **Always Allow** approvals can still settle an `ask`.
Reads, external-directory actions, MCP and delegation retain their own rules.
Open requests keep their original decision context. This gates agent tool requests;
approved tools run under the same OS account and isolation as in Autonomous.

Private backend state records an exact contiguous block and its native session
identity. Hash-only records are matched against scoped native session metadata.
Confirmed deletions remove tracked records. Empty observations need no record.
OpenCode copies the immediate parent's rules when it creates a subagent. A mode
change updates the root alone, so a new child of an existing subagent copies that
subagent's current rules. A child creation event with the same full rules as the
verified direct source authorizes only adding configuration denies to the copied
span: the native event cannot distinguish an explicit identical array from
inheritance. Existing child rules are preserved in order.

A fork's creation response or native `session.forked` event can record the
direct source's exact block when the complete copied array matches as of creation.
Copying history can advance the fork's update timestamp. A copied block is
rewritable and removable only when the source is a root with a verified owned
block. A matched copy from a subagent or an unowned fork permits additive deny
refreshes; an unmatched copy keeps its native rules. Sends can proceed with the
stored rules if an optional additive fork refresh fails.

Returning to Autonomous with only a copied, unverified block returns an explicit
conflict and leaves the array intact. An explicit Supervised write can append a
separately identifiable block; returning to Autonomous removes exactly that
block and reports the remaining native mode. Rules have no per-entry native identity.
Mode writes, projection refreshes and native session PATCHes through the same
backend share a per-session lock and read fresh state before forwarding. Mode
writes and refreshes verify the resulting rules and retry a detected concurrent
change from fresh rules. A native PATCH keeps OpenCode's whole-array replacement
semantics. An independent native client can still write between a backend read
and update because OpenCode offers no compare-and-swap.

`ui.settings.newConversationPermissions` defaults to Autonomous. The workspace
proxy, paused Mission creation, managed independent roots and the Images
conversation creation path send the selected rules at creation. Existing
conversations, imports and forks keep their native rules. Mission roots created
by the native schedule runtime start in Autonomous regardless of this preference.

## Validation

`tests/browser/interruption-dock.test.ts` exercises real Solid session, transcript,
composer and panel components, the native event dispatcher and isolated HTTP fixtures:
native answer rendering and history rehydration, dock-only pending questions,
draft retention, stable selection, bounded navigation, failure/retry, in-flight
submission, remote settlement, source-less permissions, global Forms and narrow-screen
geometry with reachable footer actions.

`permission-fallback-diff.test.ts` keeps the dock's full-source access,
changed-diff and late-copy regressions. Both run on isolated fixtures only.

`permissions/receipts.test.ts` exercises disk reload, all decisions and their
provenance, cascades, ownership, deletion and mutation failure paths.
`session-permission-mode.test.ts` covers config and session-event projection,
unchanged echoes, exact root removal, additive child and fork refresh, late fork
timestamps, refusal to remove unowned fork copies, concurrent mode and proxy
writes, and deletion of private state.
`npm run test:native:session-permission-mode -- <isolated-cli>`
exercises the route and proxy, native child and fork copies, and native config
and session permission events against a private OpenCode process.
`tests/browser/conversation-permissions.test.ts` exercises the Status buttons
and folded summary, root-to-child updates across windows, reconnect, saved
customization and General settings.
`tests/browser/permission-receipts.test.ts` covers reload, hidden tools, empty-page
pagination, SSE refresh, stale reads and long receipts in light/dark mobile layouts.
`npm run test:native:permission-receipts -- <isolated-cli>` runs isolated native
recovery at initial attach, after an in-process OpenCode SSE reconnect and after
a backend restart. It checks project/worktree roots, descendant Locations,
external replies and disk reload. See the [Rust fixture setup](NATIVE_FIXTURES.md#rust-server-fixtures).

`tests/browser/mobile-interruption.test.ts` exercises the real instance shell with
Android touch emulation, session navigation, saved maximum composer height,
portrait/landscape/short layouts, simulated keyboard resize/pan, global/background
Forms and permission actions. Never substitute width-only component captures for
this shell-level geometry regression.
It also covers local and recursive-subagent provenance, compact external previews,
explicit in-place expansion, retained hidden drafts, explicit source navigation,
global Forms and late-arriving ancestry on desktop and mobile.

## Agent conventions

- Incomplete recovery claims share a project only within its backend. The
  unsupported-plugin claim is shared across projects on the same backend;
  only complete recovery on that backend re-arms it.

- Omit transcript-source and answer-in-dock links. Key selection by request kind/id; hide previous/next navigation for a single request. Keep square, height-bounded dock chrome in `styles/components/interruption-dock.css`, with a token-based accent header and fixed action footer outside the scrolling request content.
- Keep disclosure chevrons leading without changing their directions, and retain the normal question/permission icon for every source. Collapsed unrelated-conversation requests show the full shared red `session-permission` badge (shield and localized request-status text) at the trailing end of the header, separate from the request icon.
- Requests from the open conversation and its recursive descendants can expand normally. Other conversations first appear as a compact, explicitly expandable preview; answering stays in place. Keep persistent textual provenance prominent (other conversation, subagent with parent, or sessionless project request), with an explicit View conversation action for session-owned requests. Arrival never replaces the request being edited or navigates sessions. Newly selected external requests after settlement remain compact until explicitly opened. Hidden/inert keyed editors retain drafts, and only an expanded editor compacts the composer. Project badges open the dock in place rather than silently navigating to another conversation.
- Durable permission decisions render through `components/permission-receipts.tsx` outside native tool visibility, with bounded mounted-row reads and a paginated session disclosure for unanchored receipts. Virtualized rows remount continuously: `stores/permission-receipt-cache.ts` retains each row's completed snapshot (no re-read on remount) and shares in-flight reads among mounted rows on the dedicated one-slot `receiptReads` lane; a read no mounted row awaits is cancelled. Receipt-change events (mounted or not) and reconnects invalidate; pagination writes are fenced by the invalidation generation. Keep receipts out of native message/copy/search/speech projections; styles live in `styles/messaging/permission-receipts.css`.
- An expanded interruption temporarily reduces the composer to its minimum without changing its saved height or draft; resizing resumes after collapse/settlement. `instance/shell/useInterruptionViewport.ts` bounds the request/composer stack to the visual viewport during keyboard resize/pan. Keep the dock non-shrinking and its footer reachable on short mobile layouts.
- Completed question receipts share native answer decoding with text projection through `tool-call/renderers/question-data.ts`. Preserve selected-option descriptions and verbatim free text; keep remaining choices in a native disclosure. Receipt styles live in `styles/messaging/tool-call/question.css`.
- Automatic pending-request recovery uses the authenticated loaded-only broker in `packages/server/src/server/routes/pending-requests.ts`; it must never fall back to ordinary lists across inactive worktrees, on any daemon version. Validate directory ownership before querying and every returned placement before publishing, using registered-only (`purpose: "event"`) ownership and filesystem checkout-root discovery (`discoverCheckoutRoot`) so recovery never runs native `worktree.refresh` discovery or spawns Git for normal roots; retain execution-host authority even for cold/empty coverage, including WSL and path aliases. Preserve idle/global Forms, per-kind mutation fences and settled-request tombstones. Initial recovery runs as soon as the session inventory and worktree metadata settle, in parallel with catalogue and config reads; activating a session whose directory the last completed scan never covered starts a fresh scan immediately (`stores/instances.ts` `requestPendingRequestScanForActiveSession`). Missing capability, errors or incomplete coverage retain known queues/drafts immediately. Transient incomplete recoveries are logged (`stores/instances.ts`) and retried silently in the background without creating toasts or Notification History entries; the 30-second liveness timer (`App.tsx`) skips idle projects and hidden windows unless recovery is still incomplete (`needsPendingRequestLiveness`) so cold Locations are not woken needlessly while background windows still retry failed recoveries. After two consecutive incomplete attempts when the latest failure is an unavailable plugin, `stores/pending-recovery-notices.ts` shows one connection-wide notice per backend naming no project, in plain words with what still works and what to try; session storage keeps the claim across reconnects and reloads in the same browser tab until a complete recovery started after the claim re-arms it. Never add a permanent banner or dedicated icon. Compaction deferral, invalidation and rehydration do not notify, count toward or rearm the notice. Rehydration does not clear queues. Only explicit settlement reconciliation uses an ordinary list at that request's authorized location. Capability is negotiated per connection, never inferred from a version label; validate actual private graph/queue contracts, never an untested-version allowlist.
- Pending recovery reconciles a missing/not-owned inventory-only candidate with one explicit fresh worktree read before retrying the loaded-only broker. A removed display descriptor never proves queue absence: historical exclusions still require the broker's fresh ownership/filesystem proof. Root, selected catalogue, active sessions and known requests remain required. Unreconciled session-family moves retain source/target directory authority after failed post-move reads or inventory removal; a complete owned native project inventory plus fresh activity, begun after the native mutation returned, releases that hold, including members authoritatively absent/deleted/moved outside the scope. Do not pin holds to historical member IDs. Selector busy/target state is separate: the latest actual move task clears it on settlement even if directory recovery remains uncertain. Failed fresh reads must reject, never be disguised as success by a cached trailing read. Never replay a move, infer idle from a vanished checkout, or clear history/drafts to silence the warning. See `dev-docs/CACHE_REFRESH_CONVENTIONS.md`.
- Pending discovery admission lives in `workspaces/pending-discovery.ts`. Observe authenticated compaction events before ownership routing; this backend-only state never grants event visibility. Defer legacy full lists and unverified broker reads with non-authoritative 503s before inventory reads and recheck at forwarding. Verified loaded-only capability is connection-scoped. Settlement reconciliation headers require an exact, workspace-bound grant from an authorized mutation attempt and still undergo normal ownership checks. Bounded shared `session.active` probes recover missed ends only when the session becomes inactive; failures retain the hold, and a client-side hold older than ten minutes stops deferring (the backend deferral stays the authoritative fence). UI coalesces deferred refreshes without clearing unscanned queues or replaying mutations. Already-admitted reads, already-loaded Locations and wholly unobserved compactions remain mitigation limits.
- Pending recovery treats idle historical session directories as optional hints only. Root, catalogue, inventoried worktrees (except those lacking the opened nested folder, `nestedFolderMissing`), active sessions and known permission/Form placements remain required. The broker may exclude an optional hint rejected by directory ownership, but still queries valid idle subdirectories and negotiates the actual loaded-only RPC at the owned root for an all-excluded batch. Exclusion never provides empty coverage or clears queues; transport, identity and returned-placement failures remain errors. Recheck required placements when responses arrive so live requests cannot be hidden by stale optional classification. A candidate's ownership/deletion-fence failure or a rejected placement reports only that directory's non-authoritative error (and a rejected placement withholds capability verification); root/origin/connection changes, malformed native coverage and timeouts still fail the batch. Ownership fans must not spawn Git per candidate: common-directory reads use the checkout's administrative files (`workspaces/git-common-directory.ts`), because the shared worker runs two Git processes and each Windows spawn can cost up to a second, which starves recovery across hundreds of worktrees. Each response carries phase-only `Server-Timing`.
- The broker reports a per-directory error reason (`stores/pending-recovery-cause.ts` classifies failures for diagnostics and distinguishes `unsupported` from transient errors) and logs failed batch phases and native HTTP status through the server logger, without paths or queue contents. Server deadlines remain logged if the client disconnects afterward.
- A request of a nested checkout of another repository stays in the owning folder's queue, but the dock, its banner and header counts show it only where it belongs (`stores/interruption-scope.ts` `getInterruptionQueue`): in an open project that lists its directory (folder or registered worktree) and holds the request in its own queue, else in the owning folder, so it is never left without a dock; a request of a session in the project's workspace scope (its session list or the active session's family, excluding sessions located elsewhere; see `WORKTREE_SESSION_PLACEMENT.md`) stays with that session (`stores/interruption-scope.test.ts`). Answering, recovery and receipts keep the full native queues.
- Pending recovery admits exactly what the workspace manager owns for prompts and live events, including a nested checkout of another repository inside the opened folder; each admitted directory's own Git common directory must be unchanged after native IO. Unowned optional historical hints may be excluded when fresh filesystem evidence proves an unrelated Git common directory, or an absent path outside the checkout under a canonical existing parent. Revalidate the exact negative evidence, resolver result and any known identity/fence after native IO. An exclusion never queries the foreign path, publishes empty queue coverage or deletes a session; all-excluded batches still negotiate through the owned root. Unknown ownership, access errors and required/active/known-request locations remain errors. Keep these distinctions covered by the pending route and client recovery tests.
- The same presence-owned bundle exposes only `codenomad.pending-requests.snapshot` for loaded-only Form/Permission recovery. Its private native-service reader checks native RPC capability and actual graph, existing-only lease, queue, codec and identity contracts without a version allowlist; keep tested evidence distinct from incompatibility and do not raise the global minimum speculatively. The authenticated pending broker uses one established owned execution-host root and fixed RPC POST, never candidate `location.get`, ordinary queue GETs, debug inventory or the unreleased `/api/location/pending` API. Validate origin, full coverage and every placement before connection-scoped capability admission; only an HTTP 400 strict `RpcError` envelope of type `rpc.unavailable`/`rpc.method_not_found` with a bounded message denotes unsupported, never authorization for a worktree-wide fallback. Other failures retain queues non-authoritatively. Preserve compaction admission, deletion/connection fences, global Forms and settlement tombstones. See `dev-docs/OPENCODE_COMPATIBILITY.md` for bootstrap warming and snapshot limits.
