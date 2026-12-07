# Agent memory contracts

## Entry model

`packages/server-rs/src/memory/model.rs` validates `global` (60 entries) and `project` (200) memory. Each `fact`, `preference` or `reference` has a nonblank single-line title of at most 60 Unicode code points and a Markdown body of at most 2,000. The UTF-8 entry has YAML frontmatter with `id`, `title`, `type`, `createdAt`, `updatedAt` and `sessionId`; dates are ISO timestamps with a timezone. The ID is a portable filename segment of 1–128 ASCII letters, digits, underscores or hyphens, beginning with a letter or digit; Windows device names are refused.

The revision is SHA-256 over all fields. Human review includes `flagged` and, for flagged entries, `warning: suspected_injection`. Agent lists contain safe headers and revisions; reads add the safe text. Save acknowledges ID, revision and flag. Errors expose fixed business codes and optional capacity titles.

## Project identity

`packages/server-rs/src/memory/identity.rs` starts with the server-authorized directory. It selects `origin`, otherwise the lexically first Git remote. Network remotes (HTTP(S), SSH, Git and SCP-style) normalize to `authority/repository-path`: lowercase the host, discard credentials and URL query/fragment, strip the terminal `.git`, preserve explicit ports and path case, and decode and re-encode path segments as UTF-8. Equivalent HTTPS and SSH/SCP addresses without an explicit port share an identity. Invalid or absent remote URLs fall back to the canonical shared repository root (the parent of `.git`, or the Git common directory for other layouts). A verified non-Git folder uses its canonical path; other discovery failures remain errors. Git runs on the backend host with inherited `GIT_*` redirections cleared. Windows local identities are case-folded.

The resolver returns only the SHA-256 of `remote:<normalized-remote>` or `local:<canonical-path>` as the namespace. Linked worktrees share it, and clones with the same normalized network remote share it. Re-resolve on authoritative operations so moves and remote changes take effect.

## Local storage and Git transactions

`packages/server-rs/src/memory/store.rs` stores `<settings-base>/memory/global/<id>.md` and `memory/projects/<projectId>/<id>.md` in a private local Git repository. Empty reads leave pristine storage uncreated. Files and journals are capped at 16 KiB; validation rejects malformed frontmatter, duplicate keys, filename/header mismatch, symbolic links and case collisions. Missing folders read as empty; unreadable or malformed scopes remain explicit errors. Markdown bodies preserve literal content.

The repository lock covers recovery, the fresh scope read and the write decision. A synced, same-directory temporary is atomically renamed to publish `.transaction.json`; execution continues if the caller loses its acknowledgement. An initial entry replacement or deletion failure discards the journal; a failed Git commit retains it for recovery on the next access. Recovery uses the transaction ID and tree to avoid duplicate commits.

`packages/server-rs/src/memory/git.rs` initializes the repository without templates and bypasses hooks, signing, system/global Git configuration and content filters. It uses a private transaction index, exact-byte Git plumbing and a compare-and-swap branch update. Git history retains prior versions and deleted text; treat it as sensitive.

`packages/server-rs/src/memory/lock.rs` publishes a populated `memory.lock/` beside the repository. The owner records host, platform, PID, start identity and nonce. Windows and Linux qualify process generations natively; where unavailable the current process uses a private lifetime nonce. Recover only after confirmed exit or a proven different process generation. A matching live owner has a 30-second wait budget; unknown or foreign ownership fails closed. Recovery rechecks the exact owner and retains fencing markers while earlier contenders may resume. Release verifies ownership before retiring the public name and cleaning the private directory.

## Duplicate, capacity and safety rules

`packages/server-rs/src/memory/rules.rs` resolves duplicates under the repository lock. Exact titles after NFKC, lowercase and whitespace normalization win. Otherwise distinct significant words compare by Jaccard similarity (at least four words on each side, threshold 0.75); closest wins, ties by ID. `packages/server-rs/src/memory/text.rs` applies Unicode word boundaries and ten locales' stopwords; a comparison requiring unsupported word segmentation returns `invalid`. A save replaces at most one entry and keeps its ID and creation time. An explicit edit whose duplicate is a different entry conflicts. Flagged entries count toward capacity; replacements remain possible at capacity.

The server recomputes injection flags from title and text, including external file edits. Flagged content stays visible in human review and is withheld from agent results and capacity titles. Treat all entries as untrusted; never discover or import another agent's memory automatically. The memory service treats reference values as literal text.

## Authorized HTTP operations

`POST /api/memory` takes `{ operation, context? }`. The strict operation in `packages/server-rs/src/memory/service.rs` names `scope` and one action: `list`, `read` with `query` (exact ID first, then exact title), `save` with `{ title, type, text }` in `content`, or `delete`. Explicit saves and deletes require the current ID and revision. Human saves edit existing entries and preserve their session provenance; native tool saves record the invoking session. Project UI calls use `{ workspaceId, directory? }`, resolving the owned workspace before deriving its namespace. Native calls require an owned session even for global memory.

`GET`/`PUT /api/memory/settings` read and write `server.memoryEnabled` (`{ enabled }`), default off. The dedicated setting write holds the repository lock. Locked mutation decisions recheck target, revision and preference. Human review remains readable through the API while disabled; entry mutations require enablement. Principal revocation fences work before journal publication and suppresses late replies. Successful commits and memory setting changes emit data-free `memory.changed`.

The remote gate (`packages/server-rs/src/auth/remote.rs`) admits paired browsers to the memory routes only with explicit `ui.settings.multiBackend: true` (`packages/server-rs/src/previews/backend.rs`). Authenticated server-device requests use the direct HTTPS listener.

## Bundled native tool

`packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts` supplies `codenomad_memory` (`list`, `read`, `save`, `delete`) while a live backend lease requests memory. `packages/server-rs/src/extensions/lifecycle.rs` publishes that request when the automation bridge is published and memory is enabled. The plugin reloads its tool registration on request changes; runtimes without tool reload keep the registration and let execution enforce enablement.

Every action requires `scope: "global" | "project"`. Read takes `query`; save takes top-level `title`, `type` and `text`, plus `id` and `revision` for an explicit edit; delete takes `id` and `revision`. The tool nests the save fields in `content` when constructing the bridge operation.

`packages/opencode-plugins/src/opencode/automation-plugin.ts` probes the authenticated loopback bridge for exactly one backend that owns the session. The Rust bridge in `packages/server-rs/src/memory/routes.rs` checks ownership for `memory-probe` and again for the actual operation. Use fresh ID/revision for explicit writes; after an unconfirmed mutation, list/read the result before deciding on another write.

## Session instruction synchronization

`packages/server-rs/src/memory/routes.rs` prepares the single named instruction `codenomad.memory`. The authorized proxy (`packages/server-rs/src/opencode/proxy/mutation.rs`) refreshes it before prompt and command sends, and the Missions bridge (`packages/server-rs/src/missions/bridge.rs`) refreshes it before its owned input paths. The two-second memory budget is advisory; the caller's ownership and connection fences remain mandatory.

The instruction contains recording and safety rules plus sorted safe title/type pairs in an escaped JSON block, never memory bodies. It uses round-robin scope selection under an 8,000 UTF-16-unit budget and reports omitted titles. Unreadable scopes are absent; readable empty scopes are empty lists. Disablement, failed preparation or an uncertain put trigger best-effort removal of the named entry within the available budget. Preserve every other instruction key.

### Optional native instructions capability

The Rust backend checks the authenticated `/openapi.json` for GET on `/api/experimental/session/{sessionID}/instructions/entries` and PUT/DELETE on the `/{key}` item. A valid document can confirm support or absence; authentication and unavailable results remain retryable. Authoritative outcomes are retained by connection generation. An unsupported capability keeps the saved preference and skips instruction synchronization.

### Native child-session admission

The presence-owned memory plugin registers a native prompt hook when `session.hook`, `session.instructions.entry.put` and `session.instructions.entry.remove` are callable. This registration check is separate from the backend's OpenAPI check. The hook covers children started outside the proxy, requests context for the event's own `sessionID` and awaits the named put/remove within its two-second budget. It stays registered while the backend is present so it can clear stale memory context on disablement. A transport or ownership failure can trigger best-effort cleanup while normal admission continues.

## Preferences review, editing and badges

Rune's **General → Memory** (`packages/rune-app/src/settings/memory.rs` and `packages/rune-app/src/settings/memory/`) binds settings and review to the owning backend. With Memory enabled, **About you** selects global memory; an authorized project adds its scope. The Entries disclosure shows count and review badges. Save and Forget use the displayed revision; Forget requires confirmation. Authority changes fence late results, and conflicts preserve edits for review or reload.

`packages/rune-app/src/settings/memory/seen.rs` records the successful read's `observedAt` only while Entries is expanded. The consultation mark is keyed by backend and namespace and persisted through the native preference store or Web local storage. A visit uses the prior mark to label new and modified entries. Flagged entries retain **Needs review**.

## Cleanup sessions from Preferences

**Tidy up** captures the authorized project directory and selected scope, including for global memory, and asks for confirmation. It requires enabled memory, a safe entry and a fresh `cleanupWritable` probe. The probe checks the local Git branch and required storage paths without changing entries or history.

`packages/rune-app/src/settings/memory/cleanup.rs` rechecks backend, project, preference and scope before one session-creation attempt. It verifies the returned Location before activating the conversation and sending the fixed prompt. The prompt asks the agent to verify claims and tidy the chosen scope, preserve external references and unverifiable claims, and report its changes. After an uncertain attempt, check the project's conversation list before starting another cleanup.

## Validation

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml memory` covers storage, recovery, identity, rules, HTTP admission and instructions.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml memory` covers Preferences state, write fencing and consultation marks.
- `npm run build:memory --workspace @codenomad/opencode-plugins` builds the memory payload.
- `node --import tsx --test packages/opencode-plugins/src/opencode/memory/desktop-plugin.test.ts` exercises tool registration, native prompt hooks and stale-key cleanup.
- `node --import tsx scripts/test-memory-instructions-native.mjs <absolute-opencode-cli>` uses an isolated daemon, a loopback provider and a stand-in memory hook to verify native instruction delivery on a child's first and resumed prompts. The synthetic-turn check covers the browser guide.
