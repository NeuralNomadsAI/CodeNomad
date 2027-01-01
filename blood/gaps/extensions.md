# Panel extensions: what is missing

- `/api/panel-scripts/{id}/call` answers `preferences.*` and global `plugin.getData`; every other method answers 503 until the server reaches OpenCode. `/worktree` and `/viewport-frame` are not routed.
- Integration bundles and their updates are not fetched or routed (`bundle`, `viewport` hold the checks): they need `plugin_controls`. The catalogue lists published packages only, not those of integrations.
- OpenCode agent and skill files are published into the connected OpenCode's global folder (`publish`). The connection is watched once a second; the test benches' folder confinement is not ported.
- `storage.stateChanged` goes to the core's `publish`, which sends nothing yet.
- Work items, worktree preparation and image status (`work_items.rs`, `scripts/capabilities.rs`) and the follow queue merge are not ported.
- The script store is reparsed at each read; the reference caches it.
