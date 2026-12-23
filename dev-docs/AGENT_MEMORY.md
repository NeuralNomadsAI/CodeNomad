# Agent memory contracts

## Entry model

Creation is capped at 60 entries in `global` and 200 in `project`. Storage reads load all valid entries in an over-capacity scope, with the usual flag filtering for agents. `packages/server-rs/src/memory/model.rs` validates each `fact`, `preference` or `reference`: a nonblank title of at most 60 Unicode code points and a Markdown body of at most 2,000. Titles reject ASCII controls and DEL; Unicode separators such as U+2028 and U+2029 are allowed in a nonblank title. The UTF-8 entry has YAML frontmatter with `id`, `title`, `type`, `createdAt`, `updatedAt` and `sessionId`; dates are ISO timestamps with a timezone. The ID is a portable filename segment of 1–128 ASCII letters, digits, underscores or hyphens, beginning with a letter or digit; Windows device names are refused.

The revision is SHA-256 over all fields. Human review includes `flagged` and, for flagged entries, `warning: suspected_injection`. Agent lists contain safe headers and revisions; reads add the safe text. Save acknowledges ID, revision and flag. Errors expose fixed business codes and optional capacity titles.

Mutation input is strict `{ title, type, text }`; header validation also requires a nonempty `sessionId` of at most 200 code points. Memory business errors are `invalid` (400), `disabled` (403), `full` or `conflict` (409), `malformed` (422), and `unreadable` or `git_unavailable` (503). Capacity errors advise merging or deleting entries.

## Project identity

`packages/server-rs/src/memory/identity.rs` starts with the server-authorized directory. It selects `origin`, otherwise the lexically first Git remote. It trims the whole remote string before matching, removing any trailing path whitespace. HTTP(S), SSH and Git URLs and SCP-style addresses normalize to `authority/repository-path`: lowercase the host, strip the terminal `.git`, preserve path case, and decode and re-encode path segments as UTF-8. URL-form remotes use the parsed path and discard credentials, queries and fragments. Explicit ports normally carry through, but `https://example.com:8443\org\repo.git` normalizes to `example.com/org/repo`. SCP-style remotes pass the path after the colon in the trimmed string directly to segment normalization: `git@example.com:org/repo#tag` becomes `example.com/org/repo%23tag`. The URL parser resolves `.` and `..` in HTTP(S) paths first. The resolver trims leading and trailing path slashes before splitting into segments, so `https://host//org/repo.git/` and `https://host/org/repo.git` share an identity. Validation rejects empty or dot-only segments and ASCII controls, DEL, `/` or `\` that remain in decoded segments. Equivalent HTTPS and SSH/SCP addresses without an explicit port share an identity.

With no selected remote or a successfully read remote that cannot be normalized, use the canonical shared repository root (the parent of `.git`, or the Git common directory for other layouts). A remote with an unsupported URL scheme can still match SCP syntax: `mailto:user@example.com` normalizes to `mailto/user%40example.com`. A failed `git remote get-url` is an error. A verified non-Git folder uses its canonical path; other discovery failures remain errors. Git runs on the backend host with inherited `GIT_*` redirections cleared. On Windows, the resolver hashes the canonical path after applying Rust's `to_lowercase()`.

The resolver returns only the SHA-256 of `remote:<normalized-remote>` or `local:<canonical-path>` as the namespace. Linked worktrees using the local fallback share it. Effective Git remotes are read from each worktree's directory, so linked worktrees can resolve to different namespaces. Clones with the same normalized network remote share a namespace. Re-resolve on authoritative operations so moves and remote changes take effect.

## Local storage and Git transactions

`packages/server-rs/src/memory/store.rs` stores `<settings-base>/memory/global/<id>.md` and `memory/projects/<projectId>/<id>.md` in a private local Git repository. Empty reads leave pristine storage uncreated. Files and journals are capped at 16 KiB; validation rejects malformed frontmatter, duplicate keys, filename/header mismatch, symbolic links and case collisions. Missing folders read as empty; unreadable or malformed scopes remain explicit errors. Markdown bodies preserve literal content.

The frontmatter is a block mapping of string fields between `---` lines, followed immediately by the literal body (`packages/server-rs/src/memory/yaml.rs`). The reader accepts quoted or plain string scalars and their folded continuations; it rejects unsupported YAML forms and unknown header fields. Keep one Markdown file per ID; the store ignores its own temporary-file names.

The repository lock covers recovery, the fresh scope read and the write decision. A synced, same-directory temporary is atomically renamed to publish `.transaction.json`; execution continues if the caller loses its acknowledgement. After an initial entry replacement or deletion failure, the store attempts to discard the journal. If journal removal also fails, the request returns a storage error and recovery can retry the pending operation on the next access. A failed Git commit retains the journal for recovery. Recovery validates the repository-wide journal before the requested operation, so a malformed journal blocks reads of otherwise valid entries in either scope. Recovery uses the transaction ID and tree to avoid duplicate commits.

`packages/server-rs/src/memory/git.rs` initializes the repository without templates and bypasses hooks, signing, system/global Git configuration and content filters. It uses a private transaction index and exact-byte Git plumbing. Every new transaction commits even when its tree is unchanged. The ordinary index is published after the compare-and-swap branch update, or after verifying the existing commit during recovery. Git history retains prior versions and deleted text; treat it as sensitive.

Git commits use the local identity `CodeNomad Memory <memory@codenomad.local>` on `refs/heads/main`, with automatic GC and fsmonitor disabled. The `git --version` probe has a five-second deadline. Missing host Git reports `git_unavailable`; another probe failure, including timeout, reports a retryable `conflict`. For a resolved scope with no pending journal, list and read can load Markdown even if the private memory repository's Git metadata is corrupt. Writes, the cleanup writability probe, and recovery of a pending transaction depend on usable Git metadata.

`packages/server-rs/src/memory/lock.rs` publishes a populated `memory.lock/` beside the repository. The owner records host, platform, PID, start identity and nonce. Windows and Linux qualify process generations natively; where unavailable the current process uses a private lifetime nonce. Recover only after confirmed exit or a proven different process generation. A matching live owner has a 30-second wait budget; unknown or foreign ownership fails closed. Recovery rechecks the exact owner and retains fencing markers while earlier contenders may resume. Release verifies ownership before retiring the public name and cleaning the private directory.

Linux qualifies the process with boot ID and start ticks; Windows uses creation time. Recovery validates the owner nonce before probing the PID. An owner with a valid nonce but an omitted `startIdentity` qualifies only after confirmed PID exit. Recovery retires the lock to a nonce-specific marker and prunes markers only after checking outstanding acquisition candidates. Release retries sharing failures before retirement for up to 30 seconds; private cleanup after retirement leaves the public lock name available. Age bounds an attempt; use process evidence to decide owner death.

## Duplicate, capacity and safety rules

`packages/server-rs/src/memory/rules.rs` resolves duplicates under the repository lock. Exact titles after NFKC, lowercase and whitespace normalization win. Otherwise distinct significant words compare by Jaccard similarity (at least four words on each side, threshold 0.75); closest wins, ties by ID. `packages/server-rs/src/memory/text.rs` applies Unicode word boundaries and ten locales' stopwords; a comparison requiring unsupported word segmentation returns `invalid`. A save replaces at most one entry and keeps its ID and creation time. An explicit edit whose duplicate is a different entry conflicts. Flagged entries count toward capacity; replacements remain possible at capacity.

The server recomputes injection flags from title and text, including external file edits. Flagged content stays visible in human review. The base `full` error includes all titles; the agent's capacity error includes only unflagged titles. Agent lists and reads also filter flagged entries. Treat all entries as untrusted; never discover or import another agent's memory automatically. The memory service treats reference values as literal text.

Word comparison counts only unique tokens containing a Unicode letter. The flag heuristic checks normalized title and body for suspicious instruction, credential and role-spoofing patterns, with invisible format controls removed. An agent's explicit edit or delete of a flagged entry is refused; humans review the original text. An implicit save considers every stored entry for duplicate matching and can replace a flagged entry when it is the selected duplicate.

## Authorized HTTP operations

`POST /api/memory` takes `{ operation, context? }`. The strict operation in `packages/server-rs/src/memory/service.rs` names `scope` and one action: `list`, `read` with `query` (exact ID first, then exact title), `save` with `{ title, type, text }` in `content`, or `delete`. Explicit saves and deletes require an ID and revision and return HTTP 409 with `code: "conflict"` if that ID is missing from the scope. Duplicate selection precedes Git replay verification, so an edit retry returns HTTP 409 if another entry wins the match (among equal normalized titles, the lowest ID wins). A save matching the selected entry's content and session provenance verifies the entry against `refs/heads/main` before rejecting a stale revision. A verified replay returns the committed ID and revision with its timestamp intact, without creating another commit. Without a replay match, a stale revision returns HTTP 409. Git errors during verification propagate first and can return HTTP 503. Explicit agent edits of flagged entries are refused before replay verification. Human saves edit existing entries and preserve their session provenance; native tool saves record the invoking session. Project UI calls use `{ workspaceId, directory? }`, resolving the owned workspace before deriving its namespace. Native calls require an owned session even for global memory.

`GET`/`PUT /api/memory/settings` read and write `server.memoryEnabled` (`{ enabled }`), default off. The dedicated setting write holds the repository and config write locks. The general storage-config PATCH takes the config write lock. Locked mutation decisions recheck the revision and preference, and revalidate the target when the scope or caller requires ownership. Human review remains readable through the API while memory itself is disabled; entry mutations require enablement. Each repository-lock waiter checks its own cancellation token. The store checks that token again after syncing and closing the temporary journal, immediately before the rename that admits the transaction. Principal revocation suppresses late replies. The store emits data-free `memory.changed` after the Git commit step, including during journal recovery, before removing the journal. The dedicated settings PUT also emits `memory.changed` after writing the setting. Both settings write paths publish `storage.configChanged` with `memoryEnabled` omitted (`packages/server-rs/src/settings/mod.rs`).

The remote gate (`packages/server-rs/src/auth/remote.rs`) admits paired browsers to the memory routes only with explicit `ui.settings.multiBackend: true` on the host. Browser reads and writes recheck the opt-in under the repository lock, and memory mutations check it again before journal publication. The direct HTTPS listener also accepts those requests from live credentials registered as server devices. The saved-profile relay returns HTTP 404 for both routes before contacting the destination. The opt-in governs the memory API surface; workspace file operations follow the authorized file scope, which can include configuration or memory files the host exposes there.

Agent lists return `{ entries }` with headers; reads return `{ entry }` with `entry: null` for a miss. Human lists additionally return `scopeKey`, `observedAt` captured before the read, and `cleanupWritable`. A human list with project context, including a global-scope list, separately authorizes and rechecks the context to return `cleanupDirectory`, the canonical execution-host directory. Lists, reads and delete acknowledgements recheck namespace, ownership and applicable enablement after storage work. Saves acknowledge the Git result for the target authorized under the repository lock, even if the session subsequently moves. Human global reads, saves and deletes use the global namespace independently of any supplied project context. The dedicated preference write merges the current server owner on disk and can disable memory even if a scope is malformed.

## Native tool

`tools.codenomad.memory` reaches OpenCode by two paths with one definition (`packages/opencode-plugins/src/memory/tool.json`), one set of errors and one storage service: the bundled plugin, and the server itself over `client-mcp`. While both serve a folder, OpenCode keeps one registration.

The server's path is `packages/server-rs/src/agent_tools.rs` on `tool_link.rs`. It gives [`direct`](DIRECT_CHANNEL.md#the-tool-without-the-plugin), [`session_search`](SESSION_HISTORY_QUERIES.md#the-tool-without-the-plugin), and `memory` while memory is enabled, under the name `codenomad`: a changed list takes new links. It links each folder where a conversation worked in the last 30 minutes, in an open project or in another folder the server serves. While the server runs Missions, it also links the folders Missions link, which OpenCode holds loaded anyway. A prompt or command the server forwards, a Direct reply and a voice request link their folder first and wait until OpenCode lists the tools: at most 5 seconds, a quarter of the time left to a proxied send, then they go anyway. Nothing waits for a linked folder, for one that cannot be linked (gone, not served, being deleted, or a link that just failed), or while there is no OpenCode. Opening a conversation in the app (its `window` read with `x-codenomad-history-placement`) counts its folder as worked in, so the link is usually there before the next send; session lists, searches and other reads link nothing. A turn started elsewhere, such as from OpenCode's TUI, links within one three-second check, so its first request can precede the tools; the plugin covers that request.

While another running server advertises an automation bridge, each server links the folders of its open projects only, and writes the memory titles and the preview guide only in conversations of its open projects. Servers of one configuration folder read the same memory and setting, so they write the same bytes, which OpenCode ignores when unchanged. Two servers with different configuration folders on one OpenCode, the same project open in both, may replace each other's titles. The plugin wants one owner: it removes the titles of such a conversation at each prompt.

The calling conversation is the one in `_meta["ai.opencode/sessionID"]`; its arguments cannot name one. Calls run four at a time per folder, 64 wait, and one more is refused. A call OpenCode cancels gets no answer: a change not yet journaled is not made. The result is the plugin's JSON after one space, so that OpenCode hands a script a text and not an object. Both paths refuse a result over 512 KiB with the same words. OpenCode asks the `codenomad_memory` permission for this path.

`packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts` supplies `tools.codenomad.memory` (`list`, `read`, `save`, `delete`) in Code Mode under namespace `codenomad` while a live backend lease requests memory. `packages/server-rs/src/bundled_plugins/lifecycle/lease.rs` publishes that request when the automation bridge is published and memory is enabled. The plugin reloads its tool registration on request changes; runtimes without tool reload keep the registration and let execution enforce enablement.

Every action requires `scope: "global" | "project"`. Read takes `query`; save takes top-level `title`, `type` and `text`, plus `id` and `revision` for an explicit edit; delete takes `id` and `revision`. Both paths nest the save fields in `content` when constructing the operation.

`packages/opencode-plugins/src/opencode/automation-plugin.ts` probes the authenticated loopback bridge for exactly one backend that owns the session. The Rust bridge in `packages/server-rs/src/memory/routes.rs` checks ownership for `memory-probe` and again for the actual operation. Use fresh ID/revision for explicit writes; after an unconfirmed mutation, list/read the result before deciding on another write.

The backend includes `"memory": true` in the unified `codenomad` JSON lease (`{"version":1,…}`) when memory is requested, omitting it (or writing an empty lease when no `codenomad` feature is requested) when unavailable or disabled. Tool cancellation fences bridge discovery and dispatch, and a dropped bridge request cancels its write up to the journal; an admitted storage transaction follows journal recovery. Enablement changes are picked up by the plugin's presence cycle.

For a plugin running inside WSL, shared bridge discovery can include the Windows registration directory. The plugin resolves it with cancellable interop commands, caches a successful path, and retries failed discovery on later cancellable calls. The receiving backend still verifies native session ownership.

## Session instruction synchronization

[routes.rs](../packages/server-rs/src/memory/routes.rs) prepares the single named
instruction `codenomad.memory`, and
[session_instructions.rs](../packages/server-rs/src/session_instructions.rs)
writes it for the server:

- before a prompt or command the proxy forwards
  ([pre_send.rs](../packages/server-rs/src/opencode_proxy/mutation/pre_send.rs));
- before a turn the server starts itself: Direct reply, voice, Missions and a
  restart after a quota limit;
- when a conversation starts working (`session.execution.started`) in a folder
  this server serves; while another running server advertises an automation
  bridge, in an open project only. This covers OpenCode's TUI, subagents and scheduled sends: the entry can
  then reach only the second model request of the turn. OpenCode appends a changed
  entry after the history, so the beginning of the prompt stays cached.

The server remembers what it last wrote for 512 conversations, and an unchanged
entry makes no request. It forgets on a settings change, a client write through
the proxy, a new OpenCode connection, or a different value handed to the plugin;
a removal made by anything else stands until the titles change or the server
restarts. The plugin's [native prompt hook](#native-child-session-admission)
writes the same key and text before the first model request. The two-second memory
budget is advisory; the caller's ownership and connection fences remain mandatory.

After reading the titles, `session_titles` (`packages/server-rs/src/memory/service.rs`) rechecks the session's owned Location, re-resolves any project identity it obtained before the read, then checks the session Location and enablement again. A move, a changed remote identity or disabled memory invalidates the prepared title list.

The instruction contains recording and safety rules plus sorted safe title/type pairs in an escaped JSON block, never memory bodies. It uses round-robin scope selection under an 8,000 UTF-16-unit budget. `omittedTitles` is the integer count of safe titles left out: the total in readable scopes minus the number included. Unreadable scopes are absent; readable empty scopes are empty lists. Disablement, failed preparation or an uncertain put trigger best-effort removal of the named entry within the available budget. Preserve every other instruction key.

Recording rules cover user corrections and preferences, successful unusual approaches and costly facts absent from code or docs. They exclude one-off approvals, resolved incidents and ongoing work. Agent memory writes require the user's opt-in, as specified by the native tool. Record one fact per entry, save before the final response and acknowledge the save in one sentence. Designate other memory with a literal `reference` entry pointing to it. Read and verify stored claims before acting on them. Use `list` for the whole title set when the instruction omits entries. If cleanup itself fails, a later admission can reconcile the named entry.

### Two conversations after a save

With memory enabled, open A and B on the same backend and in the same
[project](#project-identity). In A, save a project fact titled `Build`
with the text `Run bun run build.`.

- **After A's save**: Git storage commits `Build` and `memory.changed` fires. B's
  `codenomad.memory` entry stays unchanged until B's next synchronized turn.
- **B's next proxied prompt or command**: A successful refresh includes
  `{"title":"Build","type":"fact"}` if it fits the title budget. OpenCode
  delivers the entry in the first model request's system instructions and
  reports changes through a context-update notice on resumed turns.
  [Session shells](SESSION_ENVIRONMENT.md#two-conversations-after-a-settings-change)
  skip this refresh.
- **B needs the text**: Even before that refresh, B can call
  `tools.codenomad.memory({action:"read",scope:"project",query:"Build"})`
  for the [committed text and revision](../packages/server-rs/src/memory/service.rs).
  The [tool fixture](../scripts/test-memory-tool-native.mjs) checks reads by
  exact ID and title. `list` includes safe headers even for omitted titles.

For a [native child](../scripts/test-memory-instructions-native.mjs), look for
the child's own instruction entry. Child prompts and
[Mission prompts](../packages/opencode-plugins/src/missions-v3/runtime-instruction.ts)
sent through `ctx.session.prompt` use the [prompt hook](#native-child-session-admission).
[Synthetic continuations](../packages/opencode-plugins/src/missions-v3/autonomy.ts)
use `ctx.session.synthetic` and bypass that hook; the server writes the entry as
the conversation starts working.

### Optional native instructions capability

The Rust backend checks `server.memoryEnabled` before looking up instruction support. Disabled memory prepares removal of the named entry regardless of the cached capability; dispatch still checks ownership. With memory enabled, the backend checks the authenticated `/openapi.json` for GET on `/api/experimental/session/{sessionID}/instructions/entries` and PUT/DELETE on the `/{key}` item. A valid document can confirm support or absence; authentication and unavailable results remain retryable. Authoritative outcomes are retained by connection generation. An unsupported result on the enabled path keeps the saved preference and skips instruction synchronization.

### Native child-session admission

The presence-owned memory plugin
([desktop-plugin.ts](../packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts))
registers only a `prompt` session hook when `session.hook`,
`session.instructions.entry.put` and `session.instructions.entry.remove` are
callable. This registration check is separate from the backend's OpenAPI check.
The hook covers prompts started outside the proxy; it requests `memory-context`
for the event's own `sessionID` and awaits the named put or remove within its
two-second budget. It stays registered while the backend is present to clear
stale memory context on disablement. A transport or ownership failure can trigger
best-effort cleanup while normal admission continues.

The bridge verifies session ownership before preparing `memory-context`. With one
registered backend,
[bridge-services.ts](../packages/opencode-plugins/src/opencode/automation/bridge-services.ts)
sends the context request directly; with multiple backends it probes for exactly
one owner. The server checks exact opened roots before resolving worktree
inventory. Discovery, publication and cleanup share the hook's two-second budget.
Content-free warnings distinguish retrieval timeout from instruction publication
timeout or failure and cleanup failure.

## Preferences review, editing and badges

Rune's **General → Memory** (`packages/rune-app/src/settings/memory.rs` and `packages/rune-app/src/settings/memory/`) binds settings and review to the owning backend. With Memory enabled, **About you** selects global memory; an authorized project adds its scope. The **Entries** summary shows the count and scope limit as `{count}/{limit}`, alongside review badges. An empty scope shows **No memories yet** after a successful read. The editor shows **Excluded from agent context** for flagged entries, which remain editable under the usual write checks. Save uses the displayed revision. **Forget** submits the entry shown for confirmation only if the review still matches its target, namespace, ID and revision. An unchanged refresh preserves consent; a changed entry blocks deletion. Authority changes fence late results, and conflicts preserve edits for review or reload.

Memory and **Tidy up** use the owning backend on local and direct connections. Both are unavailable for projects reached through the saved-profile relay.

`packages/rune-app/src/settings/memory/seen.rs` records the successful read's `observedAt` while Entries is expanded, including when opening Entries displays a snapshot fetched while folded. The consultation mark is keyed by backend and namespace and advances monotonically in the native preference store or Web local storage. A visit keeps the prior mark as its baseline across refreshes. An entry shows **New** if its creation is after that baseline, or **Modified** if only its update is after the baseline. Flagged entries retain **Needs review**.

The disclosure starts folded and renders rows when expanded. Its summary repeats **New**, **Modified** and **Needs review** badges from the rows. Failed reads leave the previous consultation mark intact and report a retryable error. The editor asks for confirmation on explicit dismissal of a draft with unsaved edits or on reload of a conflicting entry. The native and embedded Preferences close flows also prompt for an unsaved memory draft after checking configuration and palette drafts. A backend owner change resets the editor immediately, including any unsaved edits (`packages/rune-app/src/settings/memory/editor.rs`). Review reads revalidate backend identity across asynchronous work. `memory.changed` and connection recovery invalidate the relevant review.

If transport or backend verification is lost, Rune retains the last verified snapshot and open drafts in state. **Entries** is read-only while Preferences can retry and the selected scope is available, and hidden when reauthentication is required. In Project scope, an offline target hides **Entries** and shows **Memory is unavailable.** while retaining the snapshot and draft. Reauthentication to the same server and scope keeps the draft and refreshes the snapshot to confirm revisions.

### When does General read the Memory setting?

If `GET /api/memory/settings` appears while another section is opening,
compare three paths through Preferences:

- **Poll only.** In the [Missions fixture](../packages/rune-app/src/settings/preferences/tests/missions.rs),
  `make_window` constructs the window and `tick` polls it without running
  `setup`. `settle_meta` expects `GET /api/meta` first. The default General
  selection leaves Memory hidden and `memory_deferred` clear.
- **Open Servers.** In the [desktop fixture](../packages/rune-app/src/settings/view/tests/mobile_responsive.rs),
  [`setup`](../packages/rune-app/src/settings/view/lifecycle.rs) sets
  `memory_deferred` while General waits for the [host check](COMMAND_PALETTE.md#why-did-preferences-open-on-general-instead-of-servers).
  Expect one read each for metadata, Config and State, in any order.
  Entering Servers clears the flag and keeps Memory hidden.
- **Cancel closing.** In the [inline fixture](../packages/rune-app/src/settings/web_tests/navigation_and_drafts.rs),
  request Config Files from a closed panel and create a palette while
  waiting. The first **Escape** cancels the pending navigation and asks
  about the draft. Memory stays hidden. The second **Escape** dismisses
  the confirmation and leaves General open with Memory visible.

[`sync_general_memory`](../packages/rune-app/src/settings/web/navigation.rs)
consumes the deferred flag once General can show Memory again.
[`restore_general_memory`](../packages/rune-app/src/settings/connection.rs)
skips relayed targets and already visible settings. On a new visit,
[`Setting::show`](../packages/rune-app/src/settings/memory.rs) marks the
setting for refresh. With a verified connection and no pending write or
request in flight, `Setting::poll` can then start the read.

### Why did Save report a read error?

Check which operation reached `/api/memory`. Both `list` and `save` use POST.
[`Action::Write`](../packages/rune-app/src/settings/memory/review/actions.rs)
queues the edit with the current Preferences authority. If the list becomes
stale before dispatch, [the review](../packages/rune-app/src/settings/memory/review/sync.rs)
refreshes it before deciding whether to send `save`.

In the [pre-write refresh test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
the user submits `Updated text` for `entry-1`. The `list` request returns
503 with `code: "unreadable"`. The cached revision still matches, so the
[editor](../packages/rune-app/src/settings/memory/editor.rs) keeps the draft,
leaves the busy state and shows **Memory cannot be read.** Save stays
disabled until the entry is writable again.

A successful refresh that finds a different revision triggers a conflict.
If `save` reached the server and its reply was lost, check the fresh list
against the submitted fields as described below.

### Did the memory change survive a lost reply?

Follow the two [Preferences tests](../packages/rune-app/src/settings/preferences/tests/memory.rs)
that drop the HTTP response after receiving the write. In both, the
[review](../packages/rune-app/src/settings/memory/review/sync.rs) records an
`Uncertain` outcome, checks the session directory again and fetches the list.
[`confirmed_by`](../packages/rune-app/src/settings/memory/review.rs) first
checks the server, scope, project context and `scopeKey`.

- **Save.** The entry at `/repo` changes from `Before` to `After`. The
  [editor](../packages/rune-app/src/settings/memory/editor.rs) stays submitted
  [during the read](../packages/rune-app/src/settings/memory/review/actions.rs).
  The same ID now has a different revision and exactly the submitted title,
  type and text. The review confirms the save and the editor closes without
  a discard prompt. If the same target returns mismatched fields, the editor
  keeps the draft and shows the error.
- **Forget.** An absent ID confirms deletion only in the original namespace.
  Here the Git remote changes while the directory remains `/repo`. The new
  `scopeKey` comes with an empty list. The [review panel](../packages/rune-app/src/settings/memory/review/view.rs)
  shows **No memories yet** while
  [native Preferences](../packages/rune-app/src/settings/preferences/drain.rs)
  still counts the deletion as unconfirmed.

### Did the Memory switch take effect?

In the [switch test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
two invalidations during the first `GET /api/memory/settings` produce one
follow-up read. Both return `enabled: false`. Turn Memory on and leave the
section before the `PUT` returns 503.

The [setting](../packages/rune-app/src/settings/memory.rs) finishes the
pending change even while hidden. With the same verified server and valid
authority, it reads the setting back once. `enabled: true` confirms the
choice. A later invalidation waits until the section becomes visible again.

## Cleanup sessions from Preferences

**Tidy up** captures the authorized project directory and selected scope, including for global memory, and asks for confirmation. Changing project or scope suspends the review, clears the confirmation and invalidates the cleanup token, revoking unsent consent. Cleanup requires enabled memory, a safe entry and a fresh `cleanupWritable` probe. The probe verifies the branch through Git, accepting loose and packed refs, creates and removes temporary files in required storage directories, and opens existing entries and the index for update while preserving bytes and history. Rune requires the fresh list's `cleanupDirectory` to match the captured directory before creating a session; recheck write authority again on actual mutations.

### Where did the cleanup conversation go?

The [confirmation handler](../packages/rune-app/src/settings/memory/review/actions.rs)
consumes consent once. Follow the [cleanup request](../packages/rune-app/src/settings/memory/cleanup.rs)
through three decisions:

1. **Create a session?** The client rereads the setting and the selected
   scope. In the [project change test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
   the directory stays `/repo` but `scopeKey` changes. The request stops
   before the session creation POST.
2. **Send the prompt?** The [client](../crates/codenomad-client/src/settings/memory.rs)
   checks the returned session ID and Location. The app rechecks ownership
   and consent before sending. If a check fails after creation, look for the
   session in the project list. The prompt asks the agent to verify claims,
   edit only the chosen scope using fresh revisions, preserve external
   references and unverifiable claims, and report the results.
3. **Open the session?** A current `Prompted` result can request navigation
   even when delivery remains unconfirmed. [`choose_after`](../packages/rune-app/src/launcher/sessions/select.rs)
   respects a newer navigation, a pending selection or a pending history
   search destination. In the [navigation test](../packages/rune-app/src/launcher/session_switch_ux_tests/selection.rs),
   a pending `ses-warm` wins over `ses-other`; a later `ses-a` opens when
   the selection has settled and the navigation ticket still matches.

An unconfirmed attempt leaves **Tidy up** unavailable for that scope during
the current visit. Check the project's sessions before retrying. Leaving
General and returning starts a fresh visit.

## Agent conventions

- Keep entry validation, storage, identity, admission and review projections separate. Decide capacity and duplicates under the repository lock for every entry point.
- Surface unreadable scopes as unavailable. Keep references literal and leave their targets to explicit user-directed work.

## Validation

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml memory` covers storage, recovery, identity, rules, HTTP admission and instructions.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml memory` covers Preferences state, write fencing and consultation marks.
- `bun run --cwd packages/opencode-plugins build` builds the unified `codenomad/plugin.mjs` payload.
- `bun test ./packages/opencode-plugins/src/opencode/memory/desktop-plugin.test.ts` exercises tool registration, native prompt hooks and stale-key cleanup.
- `bun scripts/test-memory-instructions-native.mjs <absolute-opencode-cli>` uses an isolated daemon, a loopback provider and a stand-in memory hook to verify native instruction delivery on a child's first and resumed prompts. The synthetic-turn check covers the browser guide.
- `bun run test:native:memory-tool -- <absolute-opencode-cli>` exercises the shipped tool and hook through the [isolated Rust fixture](NATIVE_FIXTURES.md#plugins-integrations-and-settings), including ten timed first-child context calls and bridge failures.
