# OpenCode V2 plugin controls

**Status → Plugins** in Rune shows activation by scope, package versions and updates, source add/remove and integration actions. The panel state and views live in `packages/rune-app/src/shell/status_services/`; `crates/codenomad-client/src/plugins/` owns HTTP and snapshot parsing. CodeNomad edits plugin declarations; OpenCode resolves, installs and loads them.

Rune starts display reads while the panel is visible, expanded and connected. Session changes within the same checkout can reuse its plugin snapshot. Configuration/plugin events, reconnect and explicit refresh reconcile that snapshot. The panel fences reads and mutations by backend, Location and write generation; a durable write may still be waiting for native reload. Uncertain actions require reconciliation before a fresh action.

## Source declarations

`packages/server-rs/src/plugin_controls/mod.rs` serves `GET`/`PATCH /api/workspaces/{id}/plugin-controls` and `POST`/`DELETE /api/workspaces/{id}/plugin-sources`. The workspace owns the requested directory. Activation takes `{ location, pluginId, scope, enabled, managedBy? }`; use `{ directory }` for `location` and `global` or `project` for `scope`.

- **Add** takes `{ location, scope, spec }`. The Rust validator in `packages/server-rs/src/plugin_controls/spec.rs` accepts printable ASCII registry specs (versions, ranges, tags and npm aliases) and remote Git specs, up to 512 characters. It refuses local paths, tarball URLs, configuration variables and activation selectors. A bare spec matching a known plugin ID or configured rule selector is refused as `plugin-id`. Existing local declarations can still be displayed and removed.
- **Duplicates** compare registry names without version, both sides of aliases and Git repositories without committish, across effective declarations and raw writable documents. Recognised integration specs also compare by catalog identity, and a matching integration plugin ID in runtime inventory returns `duplicate` on its own. A recognised native integration requires Global ([recognition](OPENCODE_INTEGRATIONS.md#recognition-and-state)). In `packages/server-rs/src/plugin_controls/sources.rs`, adds share a server-wide queue and each admitted turn has a 20-second deadline plus a five-second cancellation grace. A `timeout` means the file rename was never admitted; an admitted rename returns its own outcome.
- **Remove** takes `{ location, scope, target, entryIndex, expectedRevision }` for a source, or `{ location, scope, pluginId, expectedRevision }` for an orphan rule. The current snapshot must still classify the exact indexed target as a source in that writable document. An unknown source ID leaves rules untouched. For a known ID, removal deletes bare rules in the same document that would become package specs, and deletes its exact disable rules only with [loader proof](#loader-proof). A dependent bare rule in the other writable scope is removed first; a dependent rule in an inherited, inline or other non-writable document refuses the request (`dependent-rule`). The analysis covers documents applied at the requested Location. Other scopes' disable rules, wildcard rules and OpenCode's package cache stay intact.
- **Orphan** means an exact rule names an ID with no runtime entry, verified managed descriptor, builtin status or other possible loader. Its row offers only removal in scopes with writable exact rules. The backend recomputes the proof inside the write operation.

Rune defaults to Global; its Project add form exposes the project/GUI caveat on demand. When native inventory reports desktop app parts for a plugin with a matching non-Global declaration, the row details warn that those parts load only from Global (`packages/rune-app/src/shell/status_services/plugins_view.rs`). A confirmed source add displays **Installing** until the exact package target appears in native inventory; after 120 seconds an outstanding declaration is **Not confirmed**. Failed packages keep their native error and reference in the details.

Scoped removal initially focuses **Close** and warns about interrupted availability and connections, including affected conversations in other projects for Global. Consent becomes available after 600 ms and expires after 120 seconds; navigation, invalidation and disconnection revoke unsent consent.

### Loader proof

`packages/server-rs/src/plugin_controls/snapshot.rs` treats an unidentified declaration, another declaration of the same ID or package identity, an independent inventory entry of that ID or an uncertain discovery child as a possible loader. `packages/server-rs/src/plugin_controls/discovery.rs` inspects immediate children of reported `plugin/` and `plugins/` directories (256 entries per directory). A child is excluded only when it provably cannot load or its selected entrypoint is attributed exclusively to other IDs.

Package sources correlate by exact native target. Explicit local declarations qualify by selected entrypoint only when the target resolves to a directory and the inventory reports a unique ID there. Verified managed installations have their own correlation path. Discovery also accepts direct `.ts`/`.js` file children. Directory resolution considers `server` before `index` and verifies a single unambiguous entrypoint inside the directory. Display uses a cheaper entrypoint shape check for discovered runtime entries; activation and removal verify the actual entrypoint.

## CodeNomad-managed plugins

`packages/server-rs/src/plugin_controls/discovery.rs` recognises generated `plugins/codenomad-<feature>.ts` entries by the lifecycle marker, exact `desktopPlugin` call shape, related presence paths and the SHA-256 of their content-addressed `.mjs` payload. It uses bounded regular-file reads through `packages/server-rs/src/extensions/artifact.rs`. The first line `// CodeNomad plugin IDs: ["..."]` supplies exported IDs even when native inventory omits a disabled plugin. Emit the true IDs in each runtime builder; never infer managed identity from the displayed name, plugin ID or prefix.

Managed plugins stay out of ordinary rows and actions. Rune's attention card (`packages/rune-app/src/shell/status_services/plugins_cards.rs`) shows disabled, failed and loading-unconfirmed entries with details on demand. Only a disabled entry offers **Re-enable**, in the deciding writable scope or via a writable Project override. The Missions toggle (`packages/rune-app/src/shell/right_panel_customize.rs`) requires managed identity and an exact Global rule; an intentional disable by that rule stays out of the attention card.

## V2 contract

OpenCode applies ordered activation rules and declarations: `-id` disables, `id` can re-enable, and `*` and `prefix.*` match multiple IDs. A bare positive string without a preceding definition can be a package to install. Reserved `opencode.*` IDs are selectors.

### Applied order

`packages/server-rs/src/plugin_controls/order.rs` and `packages/server-rs/src/plugin_controls/snapshot.rs` model builtin, SDK and verified discovered IDs first, then daemon-reported document order and each document's array order. An exact native package target can identify its first source even when it failed before exporting an ID. Object-form entries remain declarations and can re-enable the ID they load. Disable rules act on IDs defined before their position.

A positive bare write requires a verified preceding definition or a reserved OpenCode selector. Activation tries removing the scope's verified exact rules, removing and appending, then appending alone. Each candidate must reach the requested state through that scope. When the scope's document prefix has no verified definition for the ID, state evaluation treats it as defined at the start so matching disables still count. An uncertain watcher-lag projection or configuration placeholder permits append only. The Global switch uses the enabled baseline, and Project inherits the resolved Global switch when it has no rule of its own.

## Authority and precedence

`packages/server-rs/src/plugin_controls/engine.rs` reads the authenticated native configuration and inventory for the canonical, owned Location. The Rust backend uses execution-host paths. `packages/server-rs/src/subagent_depth/mod.rs` selects write targets from the native global directory and the active Location:

- **Global:** prefer an existing `opencode.jsonc` over `opencode.json`; otherwise create `opencode.jsonc` on mutation.
- **Project:** prefer an existing `.opencode` layer over direct files, and JSONC over JSON within a layer; default to `.opencode/opencode.jsonc`. An inherited `.opencode` layer forces the active Location's `.opencode` layer. Project is unavailable if the Location is the global root, both scopes resolve to the same file, or the inherited-layer override resolves outside the Location.

Rune uses an inventory package target for native check/update through `crates/codenomad-client/src/plugins/http.rs`. The proxy checks Location and request shape; OpenCode owns the package cache and validates the target. For Git targets, the presence-scoped `codenomad.plugin-versions` RPC (`packages/opencode-plugins/src/opencode/plugin-package-versions.ts`) reads at most 64 inventory targets via the daemon's read-only resolver, with a two-second deadline and a 64 KiB limit per manifest. Only the matching installed revision supplies a manifest version; otherwise the row uses the short commit and retains the full commit in details.

## Mutation guarantees

`packages/server-rs/src/plugin_controls/engine/pin.rs` binds the removal revision to the confirmed workspace, canonical Location, scope, destination, authenticated connection, and raw document state. A read grants it only when the daemon's declaration array matches the raw document, including options. Stale revisions or a changed target require a fresh selection and confirmation.

`packages/server-rs/src/plugin_controls/engine/mutate.rs` verifies the document again under mutation queues and the worktree deletion fence. `packages/server-rs/src/plugin_controls/doc.rs` applies bounded JSONC edits to the relevant entries and preserves unrelated configuration, formatting and BOM. The shared replacement primitive (`packages/server-rs/src/subagent_depth/fs.rs`) uses a same-directory synced temporary, restores source mode, and checks destination, bytes, mode and lock nonce before atomic rename. These checks cover writers participating in the lock; an external editor can race the last check and rename.

Source removal edits configuration only. Multi-document removal locks in physical path order, prepares and verifies all affected files before any rename, and commits dependent cleanup before the source. Connection and workspace authority are checked at commit. Watcher events and refresh reconcile `reloadPending`; never restart OpenCode to confirm a configuration write.

## Validation

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml plugin_controls` covers applied order, discovery, confirmed revisions and the source and activation routes, including dependency cleanup and the add deadline.
- `node scripts/test-plugin-runtime-native.mjs <absolute-opencode-cli> [absolute-bundle]` checks managed source and descriptor identity with an isolated OpenCode runtime. The default bundle is `packages/opencode-plugins/dist/plugins/session-pruning/plugin.mjs`.
- `node scripts/test-plugin-packages-native.mjs <absolute-opencode-cli>` checks native package check/update and live reload against a loopback registry.
- Fixtures can pass the registry from `scripts/fixtures/fake-npm-registry.mjs` as `withProductRuntime`'s `registry` option in `scripts/native-product-fixture.mjs`.
