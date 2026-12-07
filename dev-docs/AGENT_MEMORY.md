# Agent memory contracts

## Entry model

`packages/server-rs/src/memory/model.rs` validates `global` (60 entries) and `project` (200) memory. Each `fact`, `preference` or `reference` has a nonblank title of at most 60 Unicode code points and a Markdown body of at most 2,000. Titles reject ASCII controls and DEL; Unicode separators such as U+2028 and U+2029 are allowed in a nonblank title. The UTF-8 entry has YAML frontmatter with `id`, `title`, `type`, `createdAt`, `updatedAt` and `sessionId`; dates are ISO timestamps with a timezone. The ID is a portable filename segment of 1–128 ASCII letters, digits, underscores or hyphens, beginning with a letter or digit; Windows device names are refused.

The revision is SHA-256 over all fields. Human review includes `flagged` and, for flagged entries, `warning: suspected_injection`. Agent lists contain safe headers and revisions; reads add the safe text. Save acknowledges ID, revision and flag. Errors expose fixed business codes and optional capacity titles.

Mutation input is strict `{ title, type, text }`; header validation also requires a nonempty `sessionId` of at most 200 code points. Memory business errors are `invalid` (400), `disabled` (403), `full` or `conflict` (409), `malformed` (422), and `unreadable` or `git_unavailable` (503). Capacity errors advise merging or deleting entries.

## Project identity

`packages/server-rs/src/memory/identity.rs` starts with the server-authorized directory. It selects `origin`, otherwise the lexically first Git remote. It trims the whole remote string before matching, removing any trailing path whitespace. Network remotes normalize to `authority/repository-path`: lowercase the host, strip the terminal `.git`, preserve explicit ports and path case, and decode and re-encode path segments as UTF-8. URL-form remotes use the parsed path and discard credentials, queries and fragments. SCP-style remotes pass the path after the colon in the trimmed string directly to segment normalization: `git@example.com:org/repo#tag` becomes `example.com/org/repo%23tag`. The URL parser resolves `.` and `..` in HTTP(S) paths first; validation rejects empty or dot-only segments and ASCII controls, DEL, `/` or `\` that remain in decoded segments. Equivalent HTTPS and SSH/SCP addresses without an explicit port share an identity.

With no selected remote or a successfully read URL that cannot be normalized, use the canonical shared repository root (the parent of `.git`, or the Git common directory for other layouts). A failed `git remote get-url` is an error. A verified non-Git folder uses its canonical path; other discovery failures remain errors. Git runs on the backend host with inherited `GIT_*` redirections cleared. On Windows, the resolver hashes the canonical path after applying Rust's `to_lowercase()`.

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

`POST /api/memory` takes `{ operation, context? }`. The strict operation in `packages/server-rs/src/memory/service.rs` names `scope` and one action: `list`, `read` with `query` (exact ID first, then exact title), `save` with `{ title, type, text }` in `content`, or `delete`. Explicit saves and deletes require the current ID and revision; a missing entry or mismatched revision returns HTTP 409 with `code: "conflict"`. Human saves edit existing entries and preserve their session provenance; native tool saves record the invoking session. Project UI calls use `{ workspaceId, directory? }`, resolving the owned workspace before deriving its namespace. Native calls require an owned session even for global memory.

`GET`/`PUT /api/memory/settings` read and write `server.memoryEnabled` (`{ enabled }`), default off. The dedicated setting write holds the repository lock. Locked mutation decisions recheck the revision and preference, and revalidate the target when the scope or caller requires ownership. Human review remains readable through the API while disabled; entry mutations require enablement. Principal revocation fences work before journal publication and suppresses late replies. The service emits data-free `memory.changed` only after a save or delete succeeds in the store or the dedicated settings PUT writes the setting. Reads can also commit a pending transaction through journal recovery. Both settings write paths publish `storage.configChanged`; for a general `PATCH /api/storage/config/server`, that is the notification even when the patch changes `memoryEnabled` (`packages/server-rs/src/settings/mod.rs`).

The remote gate (`packages/server-rs/src/auth/remote.rs`) admits paired browsers to the memory routes only with explicit `ui.settings.multiBackend: true` (`packages/server-rs/src/previews/backend.rs`). Authenticated server-device requests use the direct HTTPS listener.

Agent lists return `{ entries }` with headers; reads return `{ entry }` with `entry: null` for a miss. Human lists additionally return `scopeKey`, `observedAt` captured before the read, and `cleanupWritable`. A human list with project context, including a global-scope list, separately authorizes and rechecks the context to return `cleanupDirectory`, the canonical execution-host directory. Project-scope and native-session operations recheck namespace and ownership after storage work; agent replies also recheck enablement. Human global reads, saves and deletes use the global namespace independently of any supplied project context. The dedicated preference write merges the current server owner on disk and can disable memory even if a scope is malformed.

## Bundled native tool

`packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts` supplies `codenomad_memory` (`list`, `read`, `save`, `delete`) while a live backend lease requests memory. `packages/server-rs/src/extensions/lifecycle.rs` publishes that request when the automation bridge is published and memory is enabled. The plugin reloads its tool registration on request changes; runtimes without tool reload keep the registration and let execution enforce enablement.

Every action requires `scope: "global" | "project"`. Read takes `query`; save takes top-level `title`, `type` and `text`, plus `id` and `revision` for an explicit edit; delete takes `id` and `revision`. The tool nests the save fields in `content` when constructing the bridge operation.

`packages/opencode-plugins/src/opencode/automation-plugin.ts` probes the authenticated loopback bridge for exactly one backend that owns the session. The Rust bridge in `packages/server-rs/src/memory/routes.rs` checks ownership for `memory-probe` and again for the actual operation. Use fresh ID/revision for explicit writes; after an unconfirmed mutation, list/read the result before deciding on another write.

The backend publishes `{"version":1,"memory":true}` for a requested memory lease, or an empty lease when unavailable or disabled. Tool cancellation fences bridge discovery and dispatch; an admitted storage transaction follows journal recovery. Enablement changes are picked up by the plugin's presence cycle.

For a plugin running inside WSL, shared bridge discovery can include the Windows registration directory. The plugin resolves it with cancellable interop commands, caches a successful path, and retries failed discovery on later cancellable calls. The receiving backend still verifies native session ownership.

## Session instruction synchronization

`packages/server-rs/src/memory/routes.rs` prepares the single named instruction `codenomad.memory`. The authorized proxy (`packages/server-rs/src/opencode/proxy/mutation.rs`) refreshes it before prompt and command sends. Missions refresh it before independent-root assignment prompts and report and recovery synthetic inputs (`packages/server-rs/src/missions/inputs.rs`), before lifecycle start/resume synthetic dispatch (`packages/server-rs/src/missions/run.rs`), and before briefing prompts (`packages/server-rs/src/missions/agent_control.rs`). Native task assignments use the [native prompt hook](#native-child-session-admission). The two-second memory budget is advisory; the caller's ownership and connection fences remain mandatory.

After reading the titles, `session_titles` (`packages/server-rs/src/memory/service.rs`) rechecks the session's owned Location, re-resolves any project identity it obtained before the read, then checks the session Location and enablement again. A move, a changed remote identity or disabled memory invalidates the prepared title list.

The instruction contains recording and safety rules plus sorted safe title/type pairs in an escaped JSON block, never memory bodies. It uses round-robin scope selection under an 8,000 UTF-16-unit budget. `omittedTitles` is the integer count of safe titles left out: the total in readable scopes minus the number included. Unreadable scopes are absent; readable empty scopes are empty lists. Disablement, failed preparation or an uncertain put trigger best-effort removal of the named entry within the available budget. Preserve every other instruction key.

Recording rules cover user corrections and preferences, successful unusual approaches and costly facts absent from code or docs. They exclude one-off approvals, resolved incidents and ongoing work. Agent memory writes require the user's opt-in, as specified by the native tool. Record one fact per entry, save before the final response and acknowledge the save in one sentence. Designate other memory with a literal `reference` entry pointing to it. Read and verify stored claims before acting on them. Use `list` for the whole title set when the instruction omits entries. If cleanup itself fails, a later admission can reconcile the named entry.

### Optional native instructions capability

The Rust backend checks `server.memoryEnabled` before looking up instruction support. Disabled memory prepares removal of the named entry regardless of the cached capability; dispatch still checks ownership. With memory enabled, the backend checks the authenticated `/openapi.json` for GET on `/api/experimental/session/{sessionID}/instructions/entries` and PUT/DELETE on the `/{key}` item. A valid document can confirm support or absence; authentication and unavailable results remain retryable. Authoritative outcomes are retained by connection generation. An unsupported result on the enabled path keeps the saved preference and skips instruction synchronization.

### Native child-session admission

The presence-owned memory plugin registers a native prompt hook when `session.hook`, `session.instructions.entry.put` and `session.instructions.entry.remove` are callable. This registration check is separate from the backend's OpenAPI check. The hook covers children started outside the proxy, requests context for the event's own `sessionID` and awaits the named put/remove within its two-second budget. An installed entry appears in the first model request's system instructions; a resumed request receives changes through a context-update notice. The hook stays registered while the backend is present so it can clear stale memory context on disablement. A transport or ownership failure can trigger best-effort cleanup while normal admission continues.

## Preferences review, editing and badges

Rune's **General → Memory** (`packages/rune-app/src/settings/memory.rs` and `packages/rune-app/src/settings/memory/`) binds settings and review to the owning backend. With Memory enabled, **About you** selects global memory; an authorized project adds its scope. The **Entries** summary shows the count and scope limit as `{count}/{limit}`, alongside review badges. An empty scope shows **No memories yet** after a successful read. Save and Forget use the displayed revision; Forget requires confirmation. Authority changes fence late results, and conflicts preserve edits for review or reload.

`packages/rune-app/src/settings/memory/seen.rs` records the successful read's `observedAt` while Entries is expanded, including when opening Entries displays a snapshot fetched while folded. The consultation mark is keyed by backend and namespace and advances monotonically in the native preference store or Web local storage. A visit keeps the prior mark as its baseline across refreshes. An entry shows **New** if its creation is after that baseline, or **Modified** if only its update is after the baseline. Flagged entries retain **Needs review**.

The disclosure starts folded and renders rows when expanded. Its summary repeats **New**, **Modified** and **Needs review** badges from the rows. Failed reads leave the previous consultation mark intact and report a retryable error. The editor asks for confirmation on explicit dismissal of a draft with unsaved edits or on reload of a conflicting entry. The native and embedded Preferences close flows also prompt for an unsaved memory draft after checking configuration and palette drafts. A backend owner change resets the editor immediately, including any unsaved edits (`packages/rune-app/src/settings/memory/editor.rs`). Review reads revalidate backend identity across asynchronous work; unknown write outcomes reconcile through the current scope snapshot (`packages/rune-app/src/settings/memory/review.rs`). `memory.changed` and connection recovery invalidate the relevant review.

If transport or backend verification is lost, Rune keeps the last verified snapshot and open drafts visible read-only. Reauthentication to the same server and scope keeps the draft and refreshes the snapshot to confirm revisions.

## Cleanup sessions from Preferences

**Tidy up** captures the authorized project directory and selected scope, including for global memory, and asks for confirmation. Changing project or scope suspends the review, clears the confirmation and invalidates the cleanup token, revoking unsent consent. Cleanup requires enabled memory, a safe entry and a fresh `cleanupWritable` probe. The probe checks the local Git branch, creates and removes temporary files in required storage directories and opens existing entry/index/ref files for update while preserving bytes and history. Rune requires the fresh list's `cleanupDirectory` to match the captured directory before creating a session; recheck write authority again on actual mutations.

`packages/rune-app/src/settings/memory/cleanup.rs` rechecks backend, project, preference and scope before one session-creation attempt. It verifies the returned Location before activating the conversation and sending the fixed prompt. The prompt asks the agent to verify claims and tidy the chosen scope, preserve external references and unverifiable claims, and report its changes. An uncertain attempt is marked failed; **Tidy up** stays unavailable for that scope during the current **General → Memory** visit on that backend. Switching away from General and back resets the attempt state within the same Preferences window. Check the project's conversation list before retrying.

The cleanup prompt restricts edits to the selected scope, requires fresh revisions, and asks for created, modified, merged, deleted, unchanged and unverifiable entries in the result. A failed post-creation check leaves the new conversation in the project's inventory.

## Agent conventions

- Keep entry validation, storage, identity, admission and review projections separate. Decide capacity and duplicates under the repository lock for every entry point.
- Surface unreadable scopes as unavailable. Keep references literal and leave their targets to explicit user-directed work.

## Validation

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml memory` covers storage, recovery, identity, rules, HTTP admission and instructions.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml memory` covers Preferences state, write fencing and consultation marks.
- `npm run build:memory --workspace @codenomad/opencode-plugins` builds the memory payload.
- `node --import tsx --test packages/opencode-plugins/src/opencode/memory/desktop-plugin.test.ts` exercises tool registration, native prompt hooks and stale-key cleanup.
- `node --import tsx scripts/test-memory-instructions-native.mjs <absolute-opencode-cli>` uses an isolated daemon, a loopback provider and a stand-in memory hook to verify native instruction delivery on a child's first and resumed prompts. The synthetic-turn check covers the browser guide.
