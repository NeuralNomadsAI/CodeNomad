# External right-panel extensions

CodeNomad loads independently distributed Rune panel scripts. **Customize right panel → Extensions** in `packages/rune-app/src/shell/right_panel_customize.rs` opens one searchable list for installed and offered packages, with refresh and ZIP import. The disclosure starts collapsed. Scope changes and dismissal drop pending review. Each installed package's checkbox above the disclosure is its native activation control; layout reset leaves grants intact. The connected backend owns packages and grants profile-wide.

## Rune panel scripts

PsychoScript runs JavaScript/TypeScript panels using Rune elements. The host lives in `packages/rune-app/src/panel_scripts/`; the permission-scoped bridge and `@rune/ui` helpers live in `crates/codenomad-panel-script/src/lib.rs`. Rune Web can browse, inspect and install on its connected backend. Loading and activating scripts use the native Rune host.

### Package layout and limits

A ZIP contains `manifest.json` (`apiVersion: 1`, at most 4 KiB) and exactly one nonempty entry module, `init.js`, `init.ts`, `init.jsx` or `init.tsx`. Additional root files match `^[a-z][a-z0-9_-]{0,39}\.(?:js|ts|jsx|tsx|json)$`. With `opencode.agents`, include at least one `opencode/agents/<id>.md` or `opencode/skills/<id>/SKILL.md`; notices may use `opencode/<name>.md` or `.txt`. At most 16 files besides the manifest, including agents, skills and notices. ZIP and expanded content are each bounded to 2 MiB.

Use a stable `namespace.name` ID (each lowercase letter/digit/hyphen segment starts with a letter and has 2–40 characters), a version in `major.minor.patch` form with optional prerelease, name, author, license, HTTPS GitHub repository and permissions. Inspection is an in-memory parse and validation of package data; it rejects duplicate entries, symlinks, encryption, invalid UTF-8 and unrecognised paths or manifest fields.

### Permissions and `@codenomad` API

Every manifest includes `session.context` plus any unique subset of the optional capabilities below. Use only `require("@codenomad")` and the supported Rune APIs; never add ambient filesystem, network or OpenCode access.

| Permission | Script surface |
|---|---|
| `session.context` | `context()` returns `sessionId`, `locale`, `appearance`, `layout` and `wide`. |
| `session.images.read` | `images.status()`, `images.list(cursor?)`, `images.changed`, themed `ui.image`. |
| `session.images.prompts` | Adds prompt metadata to gallery reads only for a root session marked `codenomad.companion: design`. Requires `session.images.read`. |
| `composer.prefill` | `composer.prefill({ text, refs? })` fills the draft. `{{1}}`, `{{2}}`, … refer to `refs` in order. Rune validates every supplied reference before substituting backtick-quoted project-relative paths; any failed reference returns `invalid` for the whole prefill. Never send or run the draft from the panel. |
| `images.conversation` | `conversation.status()`, `conversation.open()`, `conversation.startNew()`. |
| `opencode.agents` | The enabled package supplies OpenCode agents and skills through the session-pruning lease. The user's own definitions take precedence. |
| `panel.preferences` | `preferences.get()`, `preferences.set(object)`; one JSON object per package, at most 4 KiB. |
| `repository.workItems.read` | `workItems.list({ kind, query, page })`, `workItems.open({ kind, number, repository })`. |
| `repository.worktrees.read` | `worktrees.list()` returns `{ repository, links }`; `worktrees.changed` signals changes. Requires `repository.workItems.read`. |
| `repository.worktrees.write` | `worktrees.open({ kind, number, repository })` requests a worktree move. Rune sends the mutation only after the user approves its confirmation dialog. Requires `repository.worktrees.read`. |
| `panel.notes` | `notes.get()`, `notes.set({ text, revision, sessionID? })`, `notes.list(cursor?)`, `notes.delete({ sessionID, revision })`, `notes.open(sessionID)`, `notes.changed`. |
| `integration.viewport` | `viewport.state(input)`, `viewport.frame(input)`, `viewport.input(input)`, `viewport.changed`, themed `ui.viewport`. |

`packages/server-rs/src/extensions/scripts.rs` serves only the enabled exact digest's modules at `/api/panel-scripts/{id}/sources`. `/call` checks permission and digest and rechecks the grant after daemon work. Daemon work starts with a 19-second deadline; viewport RPCs use it through response headers, then read the body separately with a 16 MiB limit. Rune owns window actions such as composer prefill, opening a repository item and displaying a conversation (`packages/rune-app/src/panel_scripts/runtime.rs`).

Themed controls from `@rune/ui`:

- `ui.button(text, { label, disabled, onPress })` invokes `onPress()`; `label` optionally sets the accessible name.
- `ui.choice({ label, options, selected, onChange })` invokes `onChange({ index })`; indices are zero-based.
- `ui.field({ key, value, label, placeholder, rows, disabled, onChange })` invokes `onChange({ text })` after an edit. Text, caret and undo state follow the package ID and field key; echoing the current text preserves that state.

- Images use the bounded [gallery](SESSION_PRUNING_RPC.md#image-gallery) and image-read RPCs for the displayed conversation. `packages/opencode-plugins/src/opencode/session-pruning/assets-gallery.ts` enforces the Design companion restriction. Image conversation actions use the pruning plugin's Images conversation RPC.
- `packages/server-rs/src/git/work_items.rs` reads the current checkout's forge (GitHub, GitLab or Gitea), with pages of at most 20 up to page 50. `packages/server-rs/src/git/repository_source.rs` prefers `upstream`, then `origin`, then other remotes. `packages/server-rs/src/git/work_items/transport.rs` tries the signed-in `gh`, `glab` or `tea` CLI first; only `github.com`, `gitlab.com`, `codeberg.org` and `gitea.com` allow anonymous fallback. Item open uses a host-derived URL and checks the requested repository against the checkout.
- Worktree lists report the `"host/path"` repository and up to 200 `{ kind, number, branch, worktree, current }` links (`packages/server-rs/src/worktrees/linked.rs`, `packages/server-rs/src/git/work_items/branches.rs`). After [Rune's confirmation](../packages/rune-app/src/panel_scripts/confirmation.rs), `packages/server-rs/src/worktrees/linked/panel_items.rs` revalidates the repository, checkout plan and grant before applying branch/worktree creation and a family move.
- Notes (`packages/server-rs/src/extensions/script_notes.rs`) live in `panel-script-notes/<id>/<project>.json`, keyed by [agent-memory project identity](AGENT_MEMORY.md#project-identity): one per conversation, up to 256 notes of at most 32 KiB each and 9 MiB of encoded JSON per package and project. A nonempty save advances the project's revision and returns `{ status: "saved", revision }`. Empty text deletes and returns `{ status: "saved", revision: 0 }`; either delete path preserves the project's revision counter for the next nonempty save. A deferred save can name another owned conversation in the same project.
  - `notes.get()` returns `{ note }`: `{ text, revision }` or `null` for a missing note. A failed call is unavailable.
  - A stale `notes.set()` returns `{ status: "conflict", note }` with the current note or `null`. Other save statuses are `too-large` for oversized text, `full` for the note-count or encoded-size limit, and `no-session` when neither a target nor a displayed conversation is available. `notes.delete()` returns `{ status: "deleted" }` or `{ status: "conflict" }`.
  - `notes.list()` returns `{ notes: [{ sessionID, title, text, revision, updated, orphan }], cursor }`, newest first, at most 50 per page. Pass the returned string cursor to the next call; `null` ends the list.
  - `notes.open()` needs a note for a conversation still in the project. Note events carry only the package ID; Rune refreshes that package's panels. Package removal deletes its notes on a best-effort basis after committing removal.
- Integration viewport services are fixed host operations. Rune can use a native loopback stream offered by the displayed conversation's integration state, or request frames through the bounded route in `packages/server-rs/src/extensions/scripts_integration.rs`. A stream's optional `inputs` list routes only those input kinds directly; others use the integration RPC. Rune closes old streams on a conversation change, when the panel closes, or when the latest state stops offering the stream (`packages/rune-app/src/panel_scripts/viewport_stream.rs` and `packages/rune-app/src/panel_scripts/runtime.rs`).

### Inspection and installation

- **ZIP**: `packages/rune-app/src/panel_scripts/import.rs` picks and uploads the file to `POST /api/panel-scripts/inspect`. Review shows manifest, permissions and SHA-256; `POST /api/panel-scripts` sends the exact bytes, reviewed digest, observed installed digest (or `null`) and explicit trust.
- **Catalogue**: `GET /api/panel-scripts/catalog` merges compatible entries from the [CodeNomad-Panels catalogue](https://github.com/NeuralNomadsAI/CodeNomad-Panels) with bundles found through OpenCode. The public index read is bounded to 256 KiB and 64 accepted entries. `POST /api/panel-scripts/catalog/install` rereads the index, checks the requested digest and verifies the exact release archive's digest and manifest against the fresh entry. It also checks the reviewed `manifest` and observed `installed` digest when supplied. Rune sends both fields, with `installed: null` for a new install (`crates/codenomad-client/src/panel_scripts.rs`). Downloads are bounded, credential-free HTTPS, with redirects restricted to the GitHub release hosts. Use immutable release assets with a stable package ID. A catalogue outage leaves ZIP import and installed scripts usable.
- **Integration bundles**: `packages/server-rs/src/extensions/scripts_integration.rs` probes `panelBundle` on up to 16 active integrations, with four seconds for each response's headers and a separate 4 MiB body limit. Discovery returns a manifest, description and deterministic digest. `POST /api/panel-scripts/integrations/install` fetches the bundle again and compares its reviewed manifest, package ID and digest before storing with explicit consent.

New or changed packages start disabled; an identical digest leaves the existing grant in place. Replacement keeps preferences and notes. Installation, activation and removal write under `panel-scripts.lock`, which also covers any installed-digest comparison. The `panel-scripts.json` store holds at most 32 records and 16 MiB. Records this host cannot run stay out of the list and persist until a same-ID replacement. OpenCode agent and skill definitions are excluded from panel sources; the session-pruning lease reader is `packages/opencode-plugins/src/opencode/extension-agents.ts`.

## HTML package endpoints

`packages/server-rs/src/extensions/mod.rs` serves a separate `panel-extensions.json` store through `/api/panel-extensions`. Its ZIP format is exactly `manifest.json` and `panel.html`, bounded to 2 MiB of ZIP, 4 KiB of manifest and 2 MiB of HTML. The API accepts `apiVersion: 1` with `session.context`, and the [API 4 manifest below](#api-4). Inspect returns manifest and digest. Install requires trust and the observed installed digest; activation and removal compare the exact digest. `/api/panel-extensions/{id}/panel` requires an existing workspace and the enabled exact digest and returns `{ html }`. Rune's Extensions manager uses the separate panel script store.

### API 4

The HTML package endpoint accepts API 4 with exactly `session.context` and `opencode.designAgent`. The latter serves only as a manifest compatibility field. The Design agent comes from enabled Rune scripts with `opencode.agents` through the session-pruning lease (`packages/server-rs/src/extensions/lifecycle.rs`).

## Checks

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml extensions` covers ZIP limits, manifest, grants, catalogue installation, stored packages, notes and bundle parsing.
- `cargo +1.99.1 test -p codenomad-panel-script` covers the script bridge and Rune controls.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml panel_scripts` covers the native panel host and ZIP review.
- For authoring, the `panel-preview` example (`crates/codenomad-panel-script/examples/panel-preview.rs`) reloads a panel from `PANEL_DIR` and can use `preview.json` for host replies. Run `PANEL_DIR="/path/to/panel" cargo +1.99.1 run -p codenomad-panel-script --features preview --example panel-preview` in a POSIX shell.
