# Panel extensions: what is missing

- `/api/panel-scripts/{id}/call` is not routed (grants, notes, preferences and plugin calls are ported): needs session and project checks against the OpenCode connection. `/data`, `/worktree` and `/viewport-frame` are not routed either.
- The extension catalogue, integration bundles and their updates are not fetched or routed (`catalog`, `bundle`, `viewport` hold the checks): needs the release client with its redirect checks and `plugin_controls`.
- `/dev-folder` is not routed (`dev_folder` is ported): needs the workspace Location checks.
- OpenCode agent and skill files are not published (`opencode_files` plans and applies them): a package holding some is refused at install (503). Needs the OpenCode global folder and configuration.
- No `storage.stateChanged` event follows a change: `App` has no event publisher for areas.
- Work items, worktree preparation and image status (`work_items.rs`, `scripts/capabilities.rs`) and the follow queue merge are not ported.
- The script store is reparsed at each read; the reference caches it.
