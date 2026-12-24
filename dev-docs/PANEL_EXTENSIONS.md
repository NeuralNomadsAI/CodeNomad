# External right-panel extensions

CodeNomad loads independently distributed Rune panel scripts. **Customize right panel → Extensions** in `packages/rune-app/src/shell/right_panel_customize/` opens one searchable list for installed and offered packages, with refresh and ZIP import. The disclosure starts collapsed. Collapsing it, changing scope or dismissing the customizer discards any pending package review, removal confirmation and ZIP import. Each installed package's checkbox above the disclosure is its native activation control; layout reset leaves grants intact. The connected backend owns packages and grants profile-wide.

Installed rows take precedence over offers with the same package ID. Discovery deduplicates integration IDs, so two integrations can offer the same panel ID. For an uninstalled ID, each offer is searchable by its own name, ID and description. **Install** opens review for that row's integration and digest. An installed row offers replacement when the first matching offer has a different digest, and a separate removal confirmation tied to the installed ID and digest. Review shows the selected version, permissions and explicit trust, with repository and digest in expandable details. **Install** enables a new tab across the connected profile. Rune sends the observed digest with each mutation and reconciles the backend inventory afterward. Reconnect revalidates installed packages. A failed inventory refresh, including a non-array reply, keeps the last successful installed rows visible and blocks review and mutations until a read succeeds. The catalog loads on opening Extensions when it is unread or failed, and on explicit refresh. A backend or workspace change discards the old review (`packages/rune-app/src/panel_scripts/`).

## Rune panel scripts

PsychoScript runs JavaScript/TypeScript panels using Rune elements in both native apps and Rune Web (`wasm32`). The host lives in `packages/rune-app/src/panel_scripts/`; the permission-scoped bridge and `@rune/ui` helpers live in `crates/codenomad-panel-script/src/lib.rs`. On any backend admitting `/api/panel-scripts` (including saved servers through the saved-profile relay), both native apps and Rune Web can browse, inspect, install, toggle activation, remove and run panel scripts in the right panel; floating detached panel windows and direct loopback viewport streams use the native desktop host (Rune Web uses encoded HTTP viewport frames). The server-device route catalogue (`packages/server-rs/src/auth/remote.rs`) and saved-profile relay (`packages/server-rs/src/previews/backend/relay.rs`) admit the `/api/panel-scripts/*` routes (constraining `{id}` segments to the manifest ID format) and forward the `x-frame-{format,width,height,seq}` headers for `/viewport-frame`. Both remote HTTPS calls and the saved-profile relay strip host-local `direct_stream` and `local_rgba` descriptors from viewport `call` responses, remote HTTPS refuses raw RGBA on `/viewport-frame`, and Rune only dials direct loopback viewport streams or requests raw RGBA frames on local plain-HTTP loopback native backends.

### Package layout and limits

A ZIP contains `manifest.json` (`apiVersion: 1`, at most 4 KiB) and exactly one of `init.js`, `init.ts`, `init.jsx` or `init.tsx`. A second entry filename is rejected even if its file is empty. The sole entry must contain non-whitespace text. Additional root files match `^[a-z][a-z0-9_-]{0,39}\.(?:js|ts|jsx|tsx|json)$`. With `opencode.agents`, include at least one `opencode/agents/<id>.md` or `opencode/skills/<id>/SKILL.md`; notices may use `opencode/<name>.md` or `.txt`. At most 16 files besides the manifest, including agents, skills and notices. ZIP and expanded content are each bounded to 2 MiB.

Rune and HTML ZIPs share the manifest metadata validator (`packages/server-rs/src/extensions/mod.rs`). Use a stable `namespace.name` ID: each segment starts with a lowercase ASCII letter and contains 2–40 lowercase ASCII letters, digits or hyphens. Versions use three numeric components of 1–5 digits each and an optional prerelease of 1–40 ASCII letters, digits, dots or hyphens. The nonempty name, author, license and repository are capped at 80, 120, 80 and 512 UTF-16 units respectively. The repository must be an HTTPS `github.com` owner/repository URL without credentials, query or fragment. The namespace and publisher metadata are self-declared. Include `apiVersion` and `permissions`. Inspection parses in memory and rejects duplicate entries, symlinks, encryption, invalid UTF-8 and unrecognised paths or manifest fields.

### Permissions and `@codenomad` API

Every manifest includes `session.context` plus any unique subset of the optional capabilities below. Use `require("@codenomad")` and the supported Rune APIs. Scripts can also load bundled modules with `require("./helpers")` relative to the calling file or `require("@self/helpers")` from the package root. Never add ambient filesystem, network or OpenCode access.

| Permission | Script surface |
|---|---|
| `session.context` | `context()` returns `sessionId`, `locale`, `appearance`, `layout` and `wide`; `contextChanged` signals a new context and carries the same fields. |
| `session.images.read` | `images.status()`, `images.list(cursor?)`, themed `ui.image`. |
| `session.images.prompts` | Adds prompt metadata to gallery reads only for a root session marked `codenomad.companion: design`. Requires `session.images.read`. |
| `composer.prefill` | `composer.prefill({ text, refs? })` inserts text into the existing draft and resolves to `"added"`. A floating panel returns `"added"` when it queues the insertion for the main window. With a nonempty `refs` array, `{{1}}`, `{{2}}`, … refer to its entries in order. Rune validates all entries before substituting backtick-quoted paths relative to the displayed conversation's Location; a failed entry returns `invalid`. Each substitution runs on the result of the previous one, so the second substitution also rewrites `{{2}}` inside a first path such as `images/{{2}}.png`. An absent, empty or non-array `refs` inserts the text as given. Never send or run the draft from the panel. |
| `images.conversation` | `conversation.status()`, `conversation.open()`, `conversation.startNew()`. |
| `opencode.agents` | An enabled ZIP package can supply OpenCode agents and skills, as [OpenCode files](#agents-and-skills-as-opencode-files) and through the `codenomad` lease. The user's own definitions take precedence. |
| `panel.preferences` | `preferences.get()`, `preferences.set(object)`; one JSON object per package, at most 4 KiB. |
| `panel.clipboard` | `clipboard.writeText(text)` copies UTF-8 text (up to 64 KiB) to the host clipboard and resolves `"copied"`, `"invalid"`, `"too-large"` or `"unavailable"`. |
| `panel.links` | `links.open(target)` opens `{ url }` (external `http:`/`https:`, rate-limited to 1/s), `{ file, line? }` (relative path inside the active workspace), `{ preview }` (session web preview) or `{ sidecar }` (configured SideCar ID or name) and resolves `"opened"`, `"invalid"`, `"rate-limited"`, `"not-found"` or `"unavailable"`. |
| `repository.workItems.read` | `workItems.list({ kind, query, page })` returns `{ status: "ok", repository, items, page, hasMore }` with `total` (number or `null`) on paginated results, or `{ status: "unavailable", reason }`. Reasons include `no_remote`, `unsupported_host`, `sign_in` and `rate_limited`. `workItems.open({ kind, number, repository })` requests opening the item. |
| `repository.worktrees.read` | `worktrees.list()` returns `{ repository, links }`; `worktrees.changed` fires on worktree changes and native stream connections, including reconnects, for the panel's workspace. Requires `repository.workItems.read`. |
| `repository.worktrees.write` | `worktrees.open({ kind, number, repository })` requests a worktree move. Rune sends the mutation only after the user approves its confirmation dialog. Requires `repository.worktrees.read`. |
| `panel.notes` | `notes.get()`, `notes.set({ text, revision, sessionID? })`, `notes.list(cursor?)`, `notes.delete({ sessionID, revision })`, `notes.open(sessionID)`, `notes.changed`. |
| `integration.viewport` | `viewport.state(input)`, `viewport.frame(input)`, `viewport.input(input)`, `viewport.changed`, themed `ui.viewport`. When the direct stream ends, `changed` delivers `{ integration, disconnected: true }` without `state`. |
| `plugin.data` | `plugin.getData({ scope?: "session" \| "global" })` reads the latest pushed JSON snapshot (up to 256 KiB) for this panel's bound OpenCode plugin (`session` verifies workspace ownership of the displayed session; `global` reads without a session); `plugin.changed` signals `{ scope, sessionId }` on push or invalidation. |
| `plugin.actions` | `plugin.action({ action, payload? })` invokes `<pluginId>/panelAction` on this panel's bound OpenCode plugin (up to 64 KiB payload, 256 KiB output) and resolves to `{ status: "ok", result }` or `{ status: "unavailable" }`. |

Both `workItems.open()` and `worktrees.open()` take `repository` as a `"host/path"` string. From the `workItems.list()` result, join `repository.host` and `repository.path` with `/`.

`packages/server-rs/src/extensions/scripts.rs` serves only the enabled exact digest's modules at `/api/panel-scripts/{id}/sources`. `POST /api/panel-scripts/{id}/call` checks permission and digest up front, and checks the grant again before returning daemon results. Revocation of the caller's principal during the call returns HTTP 401 independently of the package grant. For calls without a session, `images.list` and viewport operations return an empty page or `unavailable`, respectively, after daemon acquisition and preparation and before the final grant check. Daemon work starts with a 19-second deadline; viewport RPCs use it through response headers, then read the body separately with a 16 MiB limit. Rune owns window actions such as composer prefill, opening a repository item and displaying a conversation (`packages/rune-app/src/panel_scripts/runtime/actions.rs`).

Store order determines which package supplies a duplicate agent or skill path: the first accepted package wins. The serialized `codenomad` lease sorts definitions by path key. `packages/server-rs/src/extensions/scripts.rs` skips all additions from a package if they would make the serialized lease exceed 1 MiB, independently of the 2 MiB ZIP budget. `packages/opencode-plugins/src/opencode/extension-agents.ts` parses the definitions and reloads them on a lease change through OpenCode's agent/skill capabilities. Agent and skill files travel through the lease; panel source reads return script modules only.

### Agents and skills as OpenCode files

A served server (and a fixture or development launch that sets `CNRS_PROVISION_PLUGINS`) also writes the same definitions as OpenCode's own files, `agents/<id>.md` and `skills/<id>/SKILL.md`, in the global configuration folder of the connected OpenCode (`packages/server-rs/src/extensions/opencode_files.rs`), when its extensions or that connection change, and again every 30 s while that fails. OpenCode reads them without a restart, and they stay while CodeNomad is closed. Each file is rebuilt from the fields the plugin reads, header comments (the licence notices) kept. With the plugin loaded, OpenCode applies the file over the plugin's registration: one agent and one skill. Without it, the agent's name is its id (`design`).

`extension-files.json`, in the data folder beside that configuration and shared by the CodeNomad servers using it, records what each server wants and the fingerprints written:

- a file with another content is the user's, never replaced or deleted; line endings do not count, and the content is read again just before each change;
- servers that differ keep each other's files; for a path several provide, the last change wins, and a restart changes nothing;
- a file is removed once no recorded server wants it; a server whose extension store is gone no longer counts;
- no file is written over the user's definition of the same name, found as OpenCode finds it: an agent file or header `name` under `agent(s)/` and `mode(s)/`, an `agents.<id>` in the global JSON configuration (a chosen model aside), a skill at any depth under `skill(s)/`, `~/.claude/skills` or `~/.agents/skills`;
- a file the user deletes comes back while the extension is enabled;
- a project's `.claude` or `.agents` skill of the same name ranks below the global file.

Themed controls from `@rune/ui`:

- `ui.button(text, { label, disabled, onPress })` invokes `onPress()`; `label` optionally sets the accessible name.
- `ui.choice({ label, options, selected, onChange })` invokes `onChange({ index })`; indices are zero-based.
- `ui.field({ key, value, label, placeholder, rows, disabled, onChange })` invokes `onChange({ text })` after an edit. Edit state follows the package ID and field key. A new `value` that differs from the current text replaces it and resets caret and undo state while preserving focus. Reusing the last `value` or echoing the current text preserves the edit state.
- `ui.badge(label, { tone? })` renders a themed pill badge (`neutral`, `muted`, `accent`, `success`, `warning`, `danger`).
- `ui.section(title, { open?, count?, onToggle? }, children)` shows a title and an optional count chip. Without `onToggle`, the title is a static heading and the children stay visible and accessible even with `open: false`. With `onToggle`, activating the disclosure button calls `onToggle()`; the script controls child visibility through `open` (default `false`).
- An optional `badge()` export on the panel module returns a short tab badge (up to 8 characters) displayed on the right-panel tab strip (including while detached). `codenomad.formatTime(ms, "relative")` formats localized relative timestamps alongside `"time"` and `"date"`.
- Local development: `POST /api/panel-scripts/dev-folder` (`packages/server-rs/src/extensions/script_dev_folder.rs`, strictly loopback-only) loads or hot-reloads an unpacked panel folder (`{ path, enabled? }`), rejecting symlinks and preserving `enabled` and `preferences` on safe reload without new permissions. Ambient TypeScript types live in `docs/panel-scripts/codenomad.d.ts`, and `crates/codenomad-panel-script/examples/session-docs/` provides a starter `.tsx` panel runnable with `panel-preview`.

- Images use the bounded [gallery](SESSION_PRUNING_RPC.md#image-gallery) and image-read RPCs for the displayed conversation. `images.list()` returns `{ status: "page", entries, cursor }` or `{ status: "blocked", reason }`. On `{ status: "blocked", reason: "conflict" }`, discard the cursor and call `images.list()` without one to restart at the first page. Without a displayed conversation, the list returns `{ status: "page", entries: [], cursor: null }`. `packages/opencode-plugins/src/opencode/session-pruning/assets-gallery.ts` enforces the Design companion restriction. With `composer.prefill`, the backend accepts 1–16 cited targets for `composer.references` and calls `imageReference` for each. Each call opens its own read transaction, so references in one prefill can be verified against different snapshots.
- The bridge exposes `images.changed` for `session.images.read` (`crates/codenomad-panel-script/src/lib.rs`). Rune leaves the signal idle, so panels refresh images by calling the read methods.
- `images.status()` reports the owned Location's `generation` (`available`, `disabled` or `unsupported`), `imageModels` (whether any image models are listed), `designAgent` (`present`, `absent` or `user`) and `contentVersion` (the Design content marker's numeric version or `null`). `chatModelSeesImages` is `null`.
- `conversation.status()` returns `lookup` (`found`, `absent` or `unknown`) and the boolean `displayedIsImages`; `imageCount`, `lastUsed` and `gitExclusion` are `null`. The server finds or creates the [Images conversation](SESSION_PRUNING_RPC.md#images-conversation) itself. `conversation.open()` and `conversation.startNew()` resolve to `{ opened, created, sessionID }`, with `sessionID: null` if no conversation is returned. Rune queues display when the reply has a session ID. A failed conversation call resolves to `null`.
- Panel preferences are replaced as one plain JSON object under the store lock; the save outcome is `saved`, `invalid` or `too-large`. Saving writes the store directly, leaving the catalogue unchanged and emitting no `storage.stateChanged` event for `panelScripts`. A stored value of the wrong shape reads as `{}`. Rune resolves a failed preferences read or save to `null`. Disabling keeps preferences; removal drops them. Treat preference data as display settings.
- `packages/server-rs/src/git/work_items.rs` reads the current checkout's forge (GitHub, GitLab or Gitea). `kind` selects `issue` or `pullRequest` (merge request on GitLab). A query of one to nine ASCII digits, optionally prefixed by `#`, selects that item in any state. Other queries, including longer numbers, search open items, with GitHub terms quoted after stripping operators. Pages hold at most 20 through page 50. Results carry repository provider, host, path and access; item rows carry kind, number, title, state, draft, labels, author and update time. The backend accepts forge items only when their reported URL agrees with the expected repository page.
- `packages/server-rs/src/git/repository_source.rs` prefers `upstream`, then `origin`, then other remotes. `packages/server-rs/src/git/work_items/transport.rs` tries the signed-in `gh`, `glab` or `tea` CLI first; only `github.com`, `gitlab.com`, `codeberg.org` and `gitea.com` allow anonymous fallback. The `tea` login's parsed host and port must match the repository authority. Forge CLI calls run without a shell and cap stdout at 4 MiB and stderr at 64 KiB; the HTTP body cap is also 4 MiB. Listing uses four admission slots and a 14-second deadline. Item open resolves a host-derived URL after checking the requested repository against the checkout. After either operation produces a result, the server rechecks the session directory (workspace path without a session), owned checkout identity and current OpenCode connection, then the package grant before returning the result (`packages/server-rs/src/extensions/scripts.rs`).
- For `worktrees.list()` and `worktrees.open()`, see [opening a work item in a worktree](#opening-a-work-item-in-a-worktree).
- Notes (`packages/server-rs/src/extensions/script_notes.rs`) live in `panel-script-notes/<id>/<project>.json`, keyed by [agent-memory project identity](AGENT_MEMORY.md#project-identity): one per conversation, up to 256 notes of at most 32 KiB each and 9 MiB of encoded JSON per package and project. A duplicate conversation or a note revision above the project revision counter makes the entire file unavailable; the backend leaves the file intact. Resolve identity from the displayed conversation's Location, or from the workspace's Location directory (falling back to its path) when no conversation is displayed. Every notes call needs backend host Git to resolve that identity, including to establish the fallback for a non-Git folder.
  - `notes.get()` returns `{ note: { text, revision } }`, or `{ note: null }` when there is no note or no displayed conversation. A failed call resolves to `null` in Rune.
  - `notes.set()` takes `revision: 0` for a conversation without a note, or the note's current revision. A nonempty save advances the project's revision and returns `{ status: "saved", revision }`. Empty text deletes and returns `{ status: "saved", revision: 0 }`; either delete path preserves the project's revision counter for the next nonempty save. A deferred save can name another owned conversation in the same project.
  - A stale `notes.set()` returns `{ status: "conflict", note }` with the current note or `null`. Other save statuses are `too-large` for oversized text, `full` for the note-count or encoded-size limit, and `no-session` when neither a target nor a displayed conversation is available.
  - `notes.delete({ sessionID, revision })` matches the stored note by conversation ID and current revision in the package's resolved project, without looking up the target conversation. Orphan notes can also be deleted. The result is `{ status: "deleted" }` or `{ status: "conflict" }`.
  - `notes.list()` returns `{ notes: [{ sessionID, title, text, revision, updated, orphan }], cursor }`, newest first, with descending revision breaking timestamp ties and at most 50 notes per page. `title` is the conversation title captured at the last note save, capped at 256 Unicode code points; renaming the conversation leaves the saved title intact. A native session lookup returning HTTP 404 keeps the note with `orphan: true`. Pass the returned string cursor to the next call; `null` ends the list.
  - A successful `notes.open(sessionID)` call returns `{ opened: true, sessionID }` for a noted conversation the workspace still owns in the same project, or `{ opened: false }` when the server declines to open it. Rune resolves a failed call to `null`. Writes take `panel-scripts.lock`, recheck the package grant and compare the note revision under the lock. `storage.stateChanged` with `owner: "panelScriptNotes"` carries only the package ID; Rune signals `notes.changed` to that package's panels through the conversation stream or, for a project without an active conversation, the launcher catalogue stream. Disabling a package keeps its notes. Package removal attempts to delete them after committing removal.
- Integration viewport services are fixed host operations. Before sending a state, frame or input RPC, including from the binary frame endpoint, the backend resolves the displayed conversation's native Location and checks that the workspace owns its checkout. Rune can use a native loopback stream offered by the displayed conversation's integration state, or request frames through the bounded route in `packages/server-rs/src/extensions/scripts_integration.rs`. A direct stream accepts every input kind by default; an `inputs` list restricts it to the listed kinds. Rune falls back to the integration RPC when it cannot queue an input on the stream. A successful enqueue returns `{ status: "ok", direct: true }`; a later socket write or flush failure ends the writer and discards unsent inputs. Rune closes old streams on a conversation change, when the panel closes, or when the latest `viewport.state` RPC result stops offering the stream. A state packet on an active direct stream updates the cache and emits `viewport.changed` with `{ integration, state }` to the panel script while the stream stays open (`packages/rune-app/src/panel_scripts/viewport_stream.rs` and `crates/codenomad-panel-script/src/lib.rs`).
  - On redock (`Lent::refresh_viewport` in `packages/rune-app/src/panel_scripts/runtime/viewport.rs`), seed the HTTP `viewport.state` snapshot via `Shared::publish_viewport_state` inside `viewport_stream::ensure_connected` after `forget_pictures` and strictly before `tokio::spawn(run_stream(...))`, keeping the lock order `viewport_epochs -> direct_streams -> pushed_states -> viewport_states -> arrived`, so an immediate `TAG_STATE_JSON` packet from the direct stream always supersedes the HTTP snapshot. When an active matching stream already exists (`existing.matches(...)`), seed via `Shared::publish_viewport_state_if_absent` only when `viewport_states` has no entry yet so redundant refreshes never overwrite live stream state; when no direct stream is offered (including `wasm32`), close any previous stream and then call `Shared::publish_viewport_state`. Real regression witnesses: `panel_scripts::viewport_stream::tests::ensure_connected_seeds_initial_state_before_stream_pushes_supersede_it` and `panel_scripts::detached::tests::viewport_stream_recovers_after_detach_and_reattach`.
- Plugin data snapshots and actions (`packages/server-rs/src/extensions/script_plugin_data.rs`):
  - Active OpenCode plugins can push per-session or global JSON snapshots (up to 256 KiB; `data: null` clears) by emitting `rpc.<pluginId>.panel_data` on their RPC event channel, or send an invalidation-only `rpc.<pluginId>.panel_changed` (carrying `scope` or `sessionID`). Authenticated clients can also write snapshots for enabled `plugin.data` packages via `PUT /api/panel-scripts/{id}/data`. Snapshots live as compact serialized JSON bytes in a bounded in-memory store (at most 64 plugins, 64 session snapshots + 1 global snapshot per plugin, 16 MiB total, LRU-evicted) and broadcast compact `storage.stateChanged` (`owner: "panelPluginData"`, without foreign `sessionID`s); raw upstream `panel_data` and `panel_changed` events are consumed at the bridge and never relayed verbatim.
  - Panels holding `plugin.data` read only their own bound plugin's snapshots (`pluginId` stored on plugin install, else `manifest.id`) via `plugin.getData({ scope?: "session" | "global" })`; session-scoped reads verify workspace ownership of the displayed session, while global reads work without an active session. Panels holding `plugin.actions` invoke `<pluginId>/panelAction` via `plugin.action({ action, payload? })`. Removing a package clears its stored snapshots.

### Opening a work item in a worktree

Two branches point at the same commit, yet the panel lists only `issue-43`.
Opening `issue-42` returns `conflict` before the confirmation dialog appears.
Follow the [recreated branch fixture](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs):
deleting only the `issue-42` ref leaves its Git configuration behind. Creating
a new branch of that name gives it a different creation record. `issue-43`
retains the record written by CodeNomad.

#### Why a link disappears

In [the Git adapter](../packages/server-rs/src/git/work_items/branches.rs),
`list` filters candidates while `revision` resolves one requested branch.
An absent branch allows preparation for creation. An existing branch with
invalid provenance is omitted from the list and conflicts on direct lookup.
Inspect these in order, from the checkout used by the panel:

1. **Repository and name.** Match the selected forge's `host/path`, item kind
   and number to the exact branch name. A competing name differing only in
   ASCII case conflicts.
2. **Local configuration.** `git config --local --get-all branch.issue-42.codenomad-work-item`
   should yield one value of the form `github.com/team/project#issue/42@<start>/issue-42`.
   `<start>` is the starting commit. A pull request uses `pullrequest` in
   Git config and `pr-N` for the branch.
3. **Creation history.** Inspect `git reflog show --format=%gs refs/heads/issue-42`.
   `verified_links` checks for copies and renames and examines the oldest
   retained entry. The marker `codenomad: work item issue/42` supports reuse
   across rebases. An ordinary `branch: Created ...` entry excludes the
   recreated branch even when its tip equals the recorded start. When the
   marker is missing, `starts_at_creation` also checks the previous object ID
   in the files-backend reflog. An all-zero ID there proves a different
   creation. With inconclusive history, the recorded start must still be an
   ancestor of the branch tip.

[`panel_work_item_branches`](../packages/server-rs/src/extensions/work_items.rs)
joins verified links to the checkout inventory. `worktrees.list()` returns
the `host/path` repository and up to 200 `{ kind, number, branch, worktree, current }`
links. `worktree` indicates a checkout for that branch; `current` compares
its registered path with the request's checkout. A linked branch can have
both flags false.

#### What approval covers

[Rune](../packages/rune-app/src/panel_scripts/runtime/services.rs) translates
`worktrees.open()` into `worktrees.prepare`. With a displayed conversation,
[`plan`](../packages/server-rs/src/extensions/work_items.rs) records the source
session directory and HEAD, target branch, optional branch revision and
optional worktree slug. Selecting a checkout in [Files](FILES_PANEL.md) changes
what the user browses; the session directory determines the source here.

Both dialogs focus **Cancel** first. The [docked dialog](../packages/rune-app/src/panel_scripts/confirmation.rs)
checks the active backend, session and enabled package's ID and digest, and
refuses while another worktree dialog is open. The [floating dialog](../packages/rune-app/src/panel_scripts/detached/floating.rs)
checks its own pending dialog and displayed session; approval rechecks the
session and requires the panel to stay detached.

On approval, [the client](../crates/codenomad-client/src/panel_scripts.rs)
sends the target and plan to `POST /api/panel-scripts/{id}/worktree`.
[`confirm_worktree`](../packages/server-rs/src/extensions/scripts/capabilities.rs)
checks the package digest and write grant. `apply` rebuilds the plan and
compares it with the approved one. For example, committing in the source
checkout while the dialog is open changes `sourceHead` and causes a conflict.

Branch creation serializes per Git common directory. `issue-N` starts at
the source HEAD. `pr-N` fetches `refs/merge-requests/<n>/head` on GitLab or
`refs/pull/<n>/head` on GitHub and Gitea into a scratch ref. The explicit
refspec and empty `--refmap=` leave configured remote-tracking refs untouched.
The fetch runs in a dedicated process group (a Job Object on Windows), killed
if execution is dropped, including at the 30-second deadline. The backend
attempts scratch-ref cleanup after success or failure. Before creating the
branch it rechecks the repository, remote, session location, source HEAD and grant.

`apply` uses the approved checkout or looks again for one matching the resolved
branch and revision before creating a checkout. [Placement](../packages/server-rs/src/worktrees/linked/placement.rs)
checks the destination branch and HEAD and the conversation's source directory
before the [family move](WORKTREE_SESSION_PLACEMENT.md#family-transactions).
A failed move leaves a successfully created checkout in place. Refresh the
inventory and check session placement before retrying.

`worktrees.open()` resolves a status string:

| Status | Where to look |
|---|---|
| `no-session`, `busy`, `changed`, `cancelled` | Check the displayed conversation, competing dialogs, selection changes and dismissal. |
| `conflict` | Before the dialog, check branch provenance and checkout ownership. After approval, compare the plan and live placement. |
| `current`, `opened` | The source already matched the destination, or the move succeeded, respectively. |
| `unavailable` | Check the request and response, including the package grant and connection. |

### Inspection and installation

`GET /api/panel-scripts` returns an array of `{ manifest, digest, enabled }` objects for installed packages the host recognises.

- **ZIP**: `packages/rune-app/src/panel_scripts/import.rs` picks and uploads the file to `POST /api/panel-scripts/inspect`. The picker filters by MIME type `application/zip` on Android and by the `.zip` extension elsewhere. Review shows manifest, permissions and SHA-256; `POST /api/panel-scripts` sends the exact bytes, reviewed digest, observed installed digest (or `null`) and explicit trust.
- **Catalogue**: `GET /api/panel-scripts/catalog` lists OpenCode integration bundles first, then adds entries from the [CodeNomad-Panels catalogue](https://github.com/NeuralNomadsAI/CodeNomad-Panels) only if their package IDs are still absent. The public index is a JSON object with a required `extensions` array, bounded to 256 KiB and 64 accepted entries. Each entry requires `manifest`, `digest` and `release: { tag, asset }`; `description` defaults to an empty string when omitted. The backend GET projects `manifest`, `description` and `digest`, with `integrationId` for a discovered bundle. `POST /api/panel-scripts/catalog/install` requires `acknowledged: true`, rereads the index and returns HTTP 404 if the package ID is absent. It checks the requested digest and verifies the exact release archive's digest and manifest against the fresh entry. It also checks the reviewed `manifest` and observed `installed` digest when supplied. Rune sends the acknowledgement and both review fields, with `installed: null` for a new install (`crates/codenomad-client/src/panel_scripts.rs`). Use immutable release assets with a stable package ID. Installed inventory and ZIP import use the local store independently of the catalogue. Removing a package from the public index leaves any installed copy and its activation grant intact.
- **Integration bundles**: `packages/server-rs/src/extensions/scripts_integration.rs` filters inventory to active `neuralnomads.<id>` integrations and active third-party OpenCode plugins advertising `features.rpc: true` with a valid plugin ID. It probes `<pluginId>/panelBundle` for up to 32 distinct qualifying plugins, with a four-second deadline for headers and body and a 4 MiB body limit. Discovery returns the integration/plugin ID, manifest, description and deterministic digest. The combined catalogue probes the first ready workspace, or the first workspace if none is ready. `GET /api/panel-scripts/integrations?instanceId=…` discovers bundles for the specified workspace. `POST /api/panel-scripts/integrations/install` takes `{ instanceId, integrationId, id, digest, manifest, installed?, acknowledged: true }` and enforces the request deadline across headers and body. The repeat `panelBundle` call uses the supplied workspace's root directory, so an offer visible in the combined catalogue can fail to revalidate there. Before storing, the server compares the returned manifest, package `id` and digest with the reviewed selection, records the supplying `pluginId`, and checks `installed` against the current digest (absent or `null` expects a new install).

Integration bundle discovery and installation use the same module validator as ZIP imports and installed inventory (`valid_files` in `packages/server-rs/src/extensions/scripts.rs`). Integration bundles accept only root-level script and JSON modules. Use a ZIP to ship `opencode.agents`, which requires at least one agent or skill file under `opencode/`.

All three reviewed installation routes accept the query `?enableByDefault=true` to enable new packages and preserve the current activation choice on replacement. Catalogue activation requires the reviewed manifest and observed `installed` field. An omitted flag leaves changed code disabled. Identical packages retain their grant. On an installation receipt without `activationHandled`, the client enables a new package or a changed, previously enabled package by exact digest through the activation route.

Replacement keeps notes and copies preferences from an installed record the host recognises. A same-ID install over an incompatible hidden record starts with empty preferences. Installation, activation and removal write under `panel-scripts.lock`, which also covers any installed-digest comparison. The `panel-scripts.json` store holds at most 32 records and 16 MiB. Records this host cannot run stay out of the list and persist until a same-ID replacement.

Enable or disable with `PATCH /api/panel-scripts/{id}` and `{ digest, enabled }`; remove with `DELETE /api/panel-scripts/{id}` and `{ digest }`. Both require the current installed digest and return `{ changed: true }` on success.

Installed integration or plugin panels can follow their own OpenCode plugin without a separate review. An authenticated successful integration inventory read (`packages/server-rs/src/integrations/mod.rs`) queues a background check at the validated Location. It considers installed `neuralnomads.<id>` panels and panels with a recorded `pluginId`, and accepts a runnable bundle from that same plugin with a higher semantic version, the same panel ID, author and repository, and a permission set contained in the installed one. Under the store lock, the old digest must still match. The replacement keeps activation and preferences and publishes a store change so Rune can reload the installed list. On an inventory refresh, Rune disposes a running docked panel and its transient field state if its exact enabled digest is absent, whether the package was disabled, removed or replaced (`packages/rune-app/src/panel_scripts/poll.rs`). A floating panel keeps the installed list in demand even while the right pane is hidden; Rune closes the floating window when its running digest is revoked (`packages/rune-app/src/panel_scripts/detached.rs`). Other changes use explicit review.

The public index is fixed to `https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad-Panels/main/catalog.json`. Publish catalog ZIPs as release assets in `NeuralNomadsAI/CodeNomad-Panels`: the backend downloads `https://github.com/NeuralNomadsAI/CodeNomad-Panels/releases/download/<tag>/<asset>` using the validated index entry. Both downloads use bounded, credential-free HTTPS with a 15-second request limit. The index request stops at a redirect. Release downloads starting on `github.com` follow at most three redirects to `github.com`, `release-assets.githubusercontent.com` or `objects.githubusercontent.com` on the standard HTTPS port. Digest and manifest comparisons establish package integrity; publisher identity and ownership of the declared repository require separate verification. Never add arbitrary URL installation or a generic script RPC bridge.

## HTML package endpoints

`packages/server-rs/src/extensions/mod.rs` serves a separate `panel-extensions.json` store (up to 32 records and 16 MiB) through `/api/panel-extensions`. The ZIP contains exactly two UTF-8 root files, `manifest.json` and `panel.html`, bounded to 2 MiB of ZIP, 4 KiB of manifest and 2 MiB of HTML. The parser rejects duplicate entries, encryption and symlinks. The API accepts `apiVersion: 1` with exactly `["session.context"]` as `permissions`, and the [API 4 manifest below](#api-4). Inspect returns manifest and digest. Install requires trust; omit `previousDigest` or pass `null` for a new ID, and supply the exact installed digest for an existing ID. New or changed packages start disabled; an identical digest preserves the existing record. Activation and removal compare the exact digest. Rune's Extensions manager uses the separate panel script store.

One stored API 2, API 3 or unsupported API 4 record makes the entire HTML store unavailable. The backend leaves the file intact and returns HTTP 503 for listing, retrieval and mutations, including activation, removal and replacement of the incompatible record. ZIP inspection validates the archive independently of the store.

HTML package activation is profile-wide: each package has one enable flag shared across the backend's workspaces. `GET /api/panel-extensions/{id}/panel?instanceId=…&digest=…` validates both query fields before checking the workspace or grant. An incomplete query returns `panel-extension-invalid` (HTTP 400). The route checks that the workspace exists, then checks the exact digest and enable flag before returning `{ html }`. Any workspace on that backend can retrieve the enabled package.

The [HTML panel package example](../examples/panel-extension/README.md) shows inspection, installation, activation and retrieval through this API. The endpoint returns HTML as data; Rune's panel host executes PsychoScript ZIPs.

The manifest requires `id`, `version`, `name`, `author`, `license`, `repository`, `apiVersion` and `permissions`; unknown fields are rejected. The HTML endpoint uses the same [manifest metadata rules](#package-layout-and-limits) as the Rune ZIP endpoint.

### API 4

The HTML package endpoint accepts API 4 with exactly `session.context` and `opencode.designAgent`. The latter serves only as a manifest compatibility field. The Design agent comes from enabled Rune scripts with `opencode.agents` through the `codenomad` lease (`packages/server-rs/src/bundled_plugins/lifecycle.rs`).

## Checks

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml extensions` covers ZIP limits, manifest, grants, catalogue installation, stored packages, notes and bundle parsing.
- `cargo +1.99.1 test -p codenomad-panel-script` covers the script bridge and Rune controls.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml panel_scripts` covers the native panel host and ZIP review.
- For authoring, the `panel-preview` example (`crates/codenomad-panel-script/examples/panel-preview.rs`) reloads a panel from `PANEL_DIR` and can use `preview.json` for host replies. Run `PANEL_DIR="/path/to/panel" cargo +1.99.1 run -p codenomad-panel-script --features preview --example panel-preview` in a POSIX shell.
