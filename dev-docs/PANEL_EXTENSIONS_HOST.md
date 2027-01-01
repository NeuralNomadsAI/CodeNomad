# External right-panel extensions: worktrees, host endpoints and checks

Part of [PANEL_EXTENSIONS.md](PANEL_EXTENSIONS.md).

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
before the [family move](WORKTREE_FAMILY_TRANSACTIONS.md#family-transactions).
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

The manifest requires `id`, `version`, `name`, `author`, `license`, `repository`, `apiVersion` and `permissions`; unknown fields are rejected. The HTML endpoint uses the same [manifest metadata rules](PANEL_EXTENSIONS.md#package-layout-and-limits) as the Rune ZIP endpoint.

### API 4

The HTML package endpoint accepts API 4 with exactly `session.context` and `opencode.designAgent`. The latter serves only as a manifest compatibility field. The Design agent comes from enabled Rune scripts with `opencode.agents`, written [as OpenCode files](PANEL_EXTENSIONS.md#agents-and-skills-as-opencode-files).

## Checks

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml extensions` covers ZIP limits, manifest, grants, catalogue installation, stored packages, notes and bundle parsing.
- `cargo +1.99.1 test -p codenomad-panel-script` covers the script bridge and Rune controls.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml panel_scripts` covers the native panel host and ZIP review.
- For authoring, the `panel-preview` example (`crates/codenomad-panel-script/examples/panel-preview.rs`) reloads a panel from `PANEL_DIR` and can use `preview.json` for host replies. Run `PANEL_DIR="/path/to/panel" cargo +1.99.1 run -p codenomad-panel-script --features preview --example panel-preview` in a POSIX shell.
