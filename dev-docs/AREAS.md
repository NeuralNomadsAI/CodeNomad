# Area documents

Find the area you are about to change and read its document first. Its rules bind like [AGENTS.md](../AGENTS.md).

Paths are under `packages/rune-app/src/` (Rune) or `packages/server-rs/src/` (server) unless stated.

- **What users see** (controls, colours, text, translations): [UI_RULES.md](UI_RULES.md).
- **Native Rune application** (`packages/rune-app/`, `crates/codenomad-client/`, `crates/rune-theme-codenomad/`, `crates/codenomad-host-process/`, `scripts/rune/`; composer, transcript and their Rune modules): [RUNE.md](RUNE.md), UI rules [RUNE_UI.md](RUNE_UI.md), modules [RUNE_MODULES.md](RUNE_MODULES.md).
- **Missions** (server `missions/`; `crates/codenomad-missions/playbooks/`; Rune `missions/`, `settings/missions/`): [MISSIONS.md](MISSIONS.md); Rust engine (`crates/codenomad-missions/`) [MISSIONS_ENGINE.md](MISSIONS_ENGINE.md); calendar rules [MISSIONS_RECURRING.md](MISSIONS_RECURRING.md).
- **Questions, permissions and pending-request recovery** (server `opencode/controls.rs`, `sessions/`; Rune `agent/`, `shell/status_permissions.rs` and `shell/status_permissions/`; theme `crates/rune-theme-codenomad/src/interruption.rs`): [NATIVE_INTERRUPTION_UX.md](NATIVE_INTERRUPTION_UX.md), recovery and permissions [NATIVE_INTERRUPTION_PERMISSIONS.md](NATIVE_INTERRUPTION_PERMISSIONS.md).
- **Long text**: display bounds [TEXT_DISPLAY_BOUNDS.md](TEXT_DISPLAY_BOUNDS.md).
- **Timeline, transcript scrolling and history search** (Rune `timeline/`, `chat/reader/`, `chat/reading/`): [SESSION_HISTORY_NAVIGATION.md](SESSION_HISTORY_NAVIGATION.md), UI [SESSION_HISTORY_UI.md](SESSION_HISTORY_UI.md), search [SESSION_HISTORY_QUERIES.md](SESSION_HISTORY_QUERIES.md).
- **Shell, panels, tabs, session sidebar and native menus** (Rune `shell/`, `platform/titlebar.rs`, `platform/titlebar/`): [UI_SHELL.md](UI_SHELL.md).
- **Session state and recovery** (saved activity reconciliation, blank-session cleanup): [SESSION_RECOVERY.md](SESSION_RECOVERY.md), lifecycle [SESSION_LIFECYCLE_RECOVERY.md](SESSION_LIFECYCLE_RECOVERY.md), drafts and undo [SESSION_DRAFTS_RECOVERY.md](SESSION_DRAFTS_RECOVERY.md).
- **Agent memory** (server `memory/`; Rune `settings/memory.rs`, `settings/memory/`): [AGENT_MEMORY.md](AGENT_MEMORY.md).
- **Direct channel** (server `direct/`; client `crates/codenomad-client/src/direct.rs`; Rune `shell/direct.rs`, `shell/direct/`; theme `crates/rune-theme-codenomad/src/shell/direct.rs`): [DIRECT_CHANNEL.md](DIRECT_CHANNEL.md).
- **Native Telegram bridge** (server `telegram/`; client `crates/codenomad-client/src/telegram.rs`): [TELEGRAM_BRIDGE.md](TELEGRAM_BRIDGE.md).
- **Web Push** (server `push/`; client `crates/codenomad-client/src/push.rs`; PWA `scripts/rune/web-push-sw.mjs`; Rune `platform/push_web.rs`, `settings/web/push.rs`): [WEB_PUSH.md](WEB_PUSH.md).
- **Settings and Preferences** (settings rows/actions, Preferences window and project context, Providers/Web search, Stats, notifications, bug report): [SETTINGS.md](SETTINGS.md), state and drafts [SETTINGS_STATE_AND_DRAFTS.md](SETTINGS_STATE_AND_DRAFTS.md), stats/notifications/updates [SETTINGS_STATS_NOTIFICATIONS_UPDATES.md](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md); provider accounts and usage [PROVIDER_ACCOUNTS.md](PROVIDER_ACCOUNTS.md); hotkeys [HOTKEYS.md](HOTKEYS.md); palettes [PALETTE_SOURCES.md](PALETTE_SOURCES.md); plugin controls [PLUGIN_CONTROLS.md](PLUGIN_CONTROLS.md); right-panel customization and panel extensions [PANEL_EXTENSIONS.md](PANEL_EXTENSIONS.md).
- **Projects and tabs** (closing tabs, temporary workspaces, new-instance launcher, Git-unavailable mode): [PROJECTS.md](PROJECTS.md).
- **Files panel and Git** (Workspace/Changes/Commits, file watches, Git init, whitespace filter; Rune `files/`, `git/`): [FILES_PANEL.md](FILES_PANEL.md), central reader and backend boundaries [FILES_PANEL_READER.md](FILES_PANEL_READER.md).
- **Worktrees and event ownership** (server `worktrees/`, `events/`): [WORKTREE_SESSION_PLACEMENT.md](WORKTREE_SESSION_PLACEMENT.md).
- **OpenCode runtime, setup, upgrades and OpenCode settings**: [OPENCODE_RUNTIME_SETUP.md](OPENCODE_RUNTIME_SETUP.md); the minimum version, the files CodeNomad writes in OpenCode and runtime qualification: [OPENCODE_COMPATIBILITY.md](OPENCODE_COMPATIBILITY.md); the Design agent and skills: [PANEL_EXTENSIONS.md](PANEL_EXTENSIONS.md); connection budget: [CACHE_REFRESH_CONVENTIONS.md](CACHE_REFRESH_CONVENTIONS.md); session environment: [SESSION_ENVIRONMENT.md](SESSION_ENVIRONMENT.md); pruning: [SESSION_PRUNING_RPC.md](SESSION_PRUNING_RPC.md).
- **OpenCode integrations** (server `integrations/`): [OPENCODE_INTEGRATIONS.md](OPENCODE_INTEGRATIONS.md); native fixtures (`scripts/fixtures/fake-npm-registry.mjs`) [NATIVE_FIXTURES.md](NATIVE_FIXTURES.md).
- **Remote Control and Remote Access settings**: [REMOTE_CONTROL.md](REMOTE_CONTROL.md), CLI/admission [REMOTE_ACCESS_ADMISSION.md](REMOTE_ACCESS_ADMISSION.md), relay [REMOTE_RELAY.md](REMOTE_RELAY.md); **SideCars**: [architecture.md](architecture.md).
- **Browser previews and automation**: [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md), page engine [BROWSER_PAGE_ENGINE.md](BROWSER_PAGE_ENGINE.md), native hosts [BROWSER_NATIVE_HOSTS.md](BROWSER_NATIVE_HOSTS.md), [BROWSER_DEVICE_EMULATION.md](BROWSER_DEVICE_EMULATION.md).
- **Desktop hosts**: data profiles [DESKTOP_DATA_PROFILES.md](DESKTOP_DATA_PROFILES.md); updates and update feed [TAURI_UPDATER.md](TAURI_UPDATER.md); vendored crates [vendor/README.md](../vendor/README.md).
- **Public help** (`docs/help/`, help entry points): [USER_HELP.md](USER_HELP.md), build/release/publishing [USER_HELP_RELEASE.md](USER_HELP_RELEASE.md).
- **Rust server** (`packages/server-rs/`): [packages/server-rs/README.md](../packages/server-rs/README.md).
- **Caches and refreshes** (display snapshots, coalesced trailing refreshes, stale-response fencing, authoritative mutation reads): [CACHE_REFRESH_CONVENTIONS.md](CACHE_REFRESH_CONVENTIONS.md). Check existing feature semantics before adding another cache or refresh policy.
- **Tests, probes and qualification drivers**: [TEST_CONVENTIONS.md](TEST_CONVENTIONS.md).
