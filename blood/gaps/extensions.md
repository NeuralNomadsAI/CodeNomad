# Panel extensions: what is missing

- `/api/panel-scripts/{id}/call` answers `preferences.*` and global `plugin.getData`; every other method answers 503 until the server reaches OpenCode. `/worktree` and `/viewport-frame` are not routed.
- Integration bundles and their updates are not fetched or routed (`bundle`, `viewport` hold the checks): they need `plugin_controls`. The catalogue lists published packages only, not those of integrations.
- `/dev-folder` is not routed (`dev_folder` is ported): needs the workspace Location checks.
- OpenCode agent and skill files are not published (`opencode_files` plans and applies them): a package holding some is refused at install (503). Needs the OpenCode global folder and configuration.
- `storage.stateChanged` goes to the core's `publish`, which sends nothing yet.
- Work items, worktree preparation and image status (`work_items.rs`, `scripts/capabilities.rs`) and the follow queue merge are not ported.
- The script store is reparsed at each read; the reference caches it.
