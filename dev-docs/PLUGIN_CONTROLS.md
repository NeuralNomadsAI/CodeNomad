# OpenCode V2 plugin controls

**Status → Plugins** in Rune shows activation by scope, package versions and updates, source add/remove and integration actions. The panel state and views live in `packages/rune-app/src/shell/status_services/`; `crates/codenomad-client/src/plugins/` owns HTTP and snapshot parsing. CodeNomad edits plugin declarations; OpenCode resolves, installs and loads them.

Rune starts display reads while the panel is visible, expanded and connected. Session changes within the same checkout can reuse its plugin snapshot. Configuration/plugin events, reconnect and explicit refresh reconcile that snapshot. The panel fences reads and mutations by backend, Location and write generation; a durable write may still be waiting for native reload. Uncertain actions require reconciliation before a fresh action.

The client uses the owning backend's raw workspace ID. A missing controls route falls back to native inventory for display, with mutation controls unavailable; a failed authoritative read remains an error. Scoped plugin events invalidate the matching Location; config changes and reconnect invalidate the panel's snapshot. A hidden panel keeps its display state and pauses its read.

## Source declarations

`packages/server-rs/src/plugin_controls/mod.rs` serves `GET`/`PATCH /api/workspaces/{id}/plugin-controls` and `POST`/`DELETE /api/workspaces/{id}/plugin-sources`. The workspace owns the requested directory. Activation takes `{ location, pluginId, scope, enabled, managedBy? }`; use `{ directory }` for `location` and `global` or `project` for `scope`.

- **Add** takes `{ location, scope, spec }` and appends the exact string to the selected `plugins` array. The Rust validator in `packages/server-rs/src/plugin_controls/spec.rs` accepts printable ASCII registry specs (versions, ranges, tags and npm aliases) and remote Git specs, up to 512 characters. It refuses local paths, tarball URLs, `{env:…}`/`{file:…}` variables and activation selectors. A bare spec matching a known plugin ID or configured rule selector is refused as `plugin-id`. Existing local declarations can still be displayed and removed.
- **Duplicates** compare registry names without version, both sides of aliases and Git repositories without committish, across effective declarations and raw writable documents. Recognised integration specs also compare by catalog identity, and a matching integration plugin ID in runtime inventory returns `duplicate` on its own. A recognised native integration requires Global ([recognition](OPENCODE_INTEGRATIONS.md#recognition-and-state)). In `packages/server-rs/src/plugin_controls/sources.rs`, adds share a server-wide queue and each admitted turn has a 20-second deadline plus a five-second cancellation grace. A `timeout` means the file rename was never admitted; an admitted rename returns its own outcome.
- **Remove** takes `{ location, scope, target, entryIndex, expectedRevision }` for a source, or `{ location, scope, pluginId, expectedRevision }` for an orphan rule. The current snapshot must still classify the exact indexed target as a source in that writable document. An unknown source ID leaves rules untouched. For a known ID, removal deletes bare rules in the same document that would become package specs, and deletes its exact disable rules only with [loader proof](#loader-proof). A dependent bare rule in the other writable scope is removed first; a dependent rule in an inherited, inline or other non-writable document refuses the request (`dependent-rule`). The analysis covers documents applied at the requested Location. Other scopes' disable rules, wildcard rules and OpenCode's package cache stay intact.
- **Orphan** means an exact rule names an ID with no runtime entry, verified managed descriptor, builtin status or other possible loader. Its row offers only removal in scopes with writable exact rules. The backend recomputes the proof inside the write operation.

The strict routes return `{ scope, spec, reloadPending: true }` after a source edit. Stable source refusals include `invalid-spec`, `local-path`, `plugin-id` and `global-only` (422), `duplicate` and `stale` (409), `dependent-rule` (422) and `timeout` (503). Removal validates a string or object entry's exact target at the selected index. Inherited, inline and external documents supply display and order; only the scope's own write target supplies removal authority. For Global removal the dependency check covers the requesting Location, so a separate project's configuration is outside its reach.

Rune defaults to Global; its Project add form exposes the project/GUI caveat on demand. When native inventory reports desktop app parts for a plugin with a matching non-Global declaration, the row details warn that those parts load only from Global (`packages/rune-app/src/shell/status_services/plugins_view.rs`). A confirmed source add displays **Installing** until the exact package target appears in native inventory; after 120 seconds an outstanding declaration is **Not confirmed**. Failed packages keep their native error and reference in the details.

An unmatched declaration keeps its own row. An ID-less failed package keeps its package action and matching scoped source removal by exact target. An ID-less failed local module shows its failure separately; its declaration keeps its own removal. Activation switches require a plugin ID. A verified integration can join its exact disable rule and declaration on one row.

Scoped removal initially focuses **Close** and warns about interrupted availability and connections, including affected conversations in other projects for Global. Consent becomes available after 600 ms and expires after 120 seconds; navigation, invalidation and disconnection revoke unsent consent. A submitted request goes out once. Reconcile a lost acknowledgement with a fresh snapshot.

### Loader proof

`packages/server-rs/src/plugin_controls/snapshot.rs` treats an unidentified declaration, another declaration of the same ID or package identity, an independent inventory entry of that ID or an uncertain discovery child as a possible loader. `packages/server-rs/src/plugin_controls/discovery.rs` inspects immediate children of reported `plugin/` and `plugins/` directories (256 entries per directory). A child is excluded only when it provably cannot load or its selected entrypoint is attributed exclusively to other IDs.

Package sources correlate by exact native target. Explicit local declarations qualify by selected entrypoint only when the target resolves to a directory and the inventory reports a unique ID there. Verified managed installations have their own correlation path. Discovery also accepts direct `.ts`/`.js` file children. Directory resolution considers `server` before `index` and verifies a single unambiguous entrypoint inside the directory. Display uses a cheaper entrypoint shape check for discovered runtime entries; activation and removal verify the actual entrypoint.

`file://`, absolute and document-relative `./`/`../` targets take the local path of correlation. For directory discovery, select one exact-case `server.<ext>` or, if its group is empty, one exact-case `index.<ext>`; supported extensions are `.ts`, `.tsx`, `.js`, `.jsx`, `.mts`, `.mjs`, `.cts` and `.cjs`. An ambiguous case or extension, path escape, unreadable listing or unrelated inventory module leaves the child a possible loader. A matching named or canonical entrypoint can identify the child, including through a link. The server lists children for display only if an ID lacks runtime, verified managed and builtin provenance. Activation uses discovery proof for safe positive rules; explicit enablement can remove matching disables as part of the requested state change.

## CodeNomad-managed plugins

`packages/server-rs/src/plugin_controls/discovery.rs` recognises generated `plugins/codenomad-<feature>.ts` entries by the lifecycle marker, exact `desktopPlugin` call shape, related presence paths and the SHA-256 of their content-addressed `.mjs` payload. It uses bounded regular-file reads through `packages/server-rs/src/extensions/artifact.rs`. The first line `// CodeNomad plugin IDs: ["..."]` supplies exported IDs even when native inventory omits a disabled plugin. Emit the true IDs in each runtime builder; never infer managed identity from the displayed name, plugin ID or prefix.

Reads require regular single-link artifacts. The payload can live in retained storage that matches the generated layout. Missions' optional runtime/provider descriptors must match its generated paths and digest names. Validated shim and payload paths identify managed runtime sources; synthesizing a control for an absent runtime plugin requires the verified ID header.

Managed plugins stay out of ordinary rows and actions. Rune's attention card (`packages/rune-app/src/shell/status_services/plugins_cards.rs`) shows disabled, failed and loading-unconfirmed entries with scope, rule origin and native error/reference details on demand. Only a disabled entry offers **Re-enable**, in the deciding writable scope or via a writable Project override. Re-enable uses the ordinary scoped rule edit and waits for inventory reconciliation. The Missions toggle (`packages/rune-app/src/shell/right_panel_customize.rs`) requires managed identity and an exact Global rule; an intentional disable by that rule stays out of the attention card.

## V2 contract

OpenCode applies ordered activation rules and declarations: `-id` disables, `id` can re-enable, and `*` and `prefix.*` match multiple IDs. A bare positive string without a preceding definition can be a package to install. Reserved `opencode.*` IDs are selectors.

### Applied order

`packages/server-rs/src/plugin_controls/order.rs` and `packages/server-rs/src/plugin_controls/snapshot.rs` model builtin, SDK and verified discovered IDs first, then daemon-reported document order and each document's array order. An exact native package target can identify its first source even when it failed before exporting an ID. Object-form entries remain declarations and can re-enable the ID they load. Disable rules act on IDs defined before their position.

A positive bare write requires a verified preceding definition or a reserved OpenCode selector. Ordinary activation tries removing eligible exact rules, removing and appending, then appending alone. The managed Global Missions toggle considers only candidates that append its exact rule. Only exact rules in the selected document qualify for replacement; broad rules and source declarations remain. Each candidate must reach the requested state through that scope; if none can do so safely, the route returns HTTP 403 before writing. When the scope's document prefix has no verified definition for the ID, state evaluation treats it as defined at the start so matching disables still count. The Global switch uses the enabled baseline, and Project inherits the resolved Global switch when it has no rule of its own.

Daemon-normalized entries own activation semantics. While OpenCode reloads, `packages/server-rs/src/plugin_controls/snapshot.rs` pairs the raw and normalized prefixes positionally and projects authorized concrete trailing rules after the normalized entries. This lets a subsequent toggle account for a durable rule awaiting native reload. A no-op needs the complete normalized prefix followed only by projected rules. Raw placeholders consume a normalized position without contributing a concrete rule; a placeholder, unmatched edit or unprojected entry limits a mutation to append. Removing existing exact rules additionally requires identical raw and projected arrays.

## Authority and precedence

`packages/server-rs/src/plugin_controls/engine.rs` reads the authenticated native configuration and inventory for the canonical, owned Location. The Rust backend uses execution-host paths. `packages/server-rs/src/subagent_depth/mod.rs` selects write targets from the native global directory and the active Location:

- **Global:** prefer an existing `opencode.jsonc` over `opencode.json`; otherwise create `opencode.jsonc` on mutation.
- **Project:** prefer an existing `.opencode` layer over direct files, and JSONC over JSON within a layer; default to `.opencode/opencode.jsonc`. An inherited `.opencode` layer forces the active Location's `.opencode` layer. Project is unavailable if the Location is the global root, both scopes resolve to the same file, or the inherited-layer override resolves outside the Location.

Use daemon-reported discovery roots and the selected canonical Location; callers supply a directory, never a write path. Reads reacquire config and plugin inventory. The snapshot keeps external and virtual rule origins and controls for exact configured IDs omitted from inventory; builtins and reserved `opencode.*` IDs stay hidden from ordinary rows. A broad wildcard alone needs an inventory ID, exact rule or verified managed header to produce a control.

Rune uses an inventory package target for native check/update through `crates/codenomad-client/src/plugins/http.rs`. The proxy checks Location and request shape; OpenCode owns the package cache and validates the target. For Git targets, the presence-scoped `codenomad.plugin-versions` RPC (`packages/opencode-plugins/src/opencode/plugin-package-versions.ts`) reads at most 64 inventory targets via the daemon's read-only `@opencode/Npm.resolve` capability, with a two-second deadline and a 64 KiB limit per regular single-link manifest. It requires a callable resolver, an absolute returned directory and the matching installed revision to supply a manifest version; otherwise the row uses the short commit and retains the full commit in details.

## Mutation guarantees

`packages/server-rs/src/plugin_controls/engine/pin.rs` issues an opaque HMAC revision bound to the workspace, canonical Location, scope, logical and physical destinations, authenticated connection and raw document state (existence, mode, BOM and text). A read grants it only when the daemon's plugin array matches the raw document, including options. A mutation overlay needs a new authoritative read to recover removal authority. Stale revisions or a changed target require a fresh selection and confirmation.

`packages/server-rs/src/plugin_controls/engine/mutate.rs` verifies the document again under mutation queues and the worktree deletion fence. The shared decoder accepts at most 4 MiB of UTF-8 JSON/JSONC with an optional, unique array-valued `plugins` key. Physical path resolution includes symlinked parents and refuses circular links or filesystem errors. `packages/server-rs/src/plugin_controls/doc.rs` uses parse-tree positions, verifies the edited entries and preserves unrelated keys, options, comments, line endings and BOM.

The shared replacement primitive (`packages/server-rs/src/subagent_depth/fs.rs`) syncs a same-directory temporary, restores source mode, and checks destination, bytes, Unix mode and the per-file lock nonce before atomic rename. Stale lock paths can be reaped after 30 seconds; a superseded owner fails the nonce check. These checks cover writers participating in the lock; an external editor can race the last check and rename.

Source removal edits configuration only. Multi-document removal takes Global then Project mutation queues, locks the files in physical path order, prepares and verifies all affected files before any rename, and commits dependent cleanup before the source. A failure between renames leaves remaining bare IDs after their definitions. Connection and workspace authority are checked at commit. Watcher events and refresh reconcile `reloadPending`; never restart OpenCode to confirm a configuration write.

Missions depth uses the same physical replacement primitive and requests strict target discovery: simultaneous JSON and JSONC files in one layer cause a conflict. Plugin controls use the selected precedence target (`packages/server-rs/src/subagent_depth/mod.rs`).

## Agent conventions

- Keep row actions scope- and target-specific. Package checks and updates use native inventory targets; removal uses a confirmed writable declaration or proven orphan. Use row details for provenance, native errors and the shared-cache effect of package updates.
- Keep managed recognition content-based and package qualification capability-based. Never guess discovery paths or require a daemon version solely because it was used in a fixture.

## Validation

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml plugin_controls` covers applied order, discovery, confirmed revisions and the source and activation routes, including dependency cleanup and the add deadline.
- `node scripts/test-plugin-runtime-native.mjs <absolute-opencode-cli> [absolute-bundle]` checks managed source and descriptor identity with an isolated OpenCode runtime. Pass an existing bundle or first run `npm run build:pruning --workspace @codenomad/opencode-plugins` to produce the default `packages/opencode-plugins/dist/plugins/session-pruning/plugin.mjs`.
- `node scripts/test-plugin-packages-native.mjs <absolute-opencode-cli>` checks native package check/update and live reload against a loopback registry.
- `node --import tsx --test packages/opencode-plugins/src/opencode/plugin-package-versions.test.ts` checks the Git manifest resolver and revision checks.
- Fixtures can pass the registry from `scripts/fixtures/fake-npm-registry.mjs` as `withProductRuntime`'s `registry` option in `scripts/native-product-fixture.mjs`.
