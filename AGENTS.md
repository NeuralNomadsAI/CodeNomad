# AGENT NOTES

Before changing code in an area listed under [Area conventions](#area-conventions), read its binding document. Rules here apply repository-wide; `dev-docs/INDEX.md` lists all documents.

## UI Guidelines
- Rune's code style, UI rules and component ownership are in `dev-docs/RUNE.md`: style values come from the theme crate (`crates/rune-theme-codenomad`), and `crates/rune-style-policy` rejects style literals in application code.
- User-visible copy stays terse. Never paste explanatory comment/hint prose across UI surfaces (panels, extension frames, dialogs): a label, its states and an actionable error are enough. Genuinely necessary supplementary information is revealed on demand behind an "i"-style info button or a hover tooltip, accessible and keyboard-openable; never as inline prose. Every string ships through the catalogues in every supported locale.
- Corners are square unless the user explicitly requests otherwise for a specific change. Round exceptions: activation switches (MCP, plugins, a lone-setting switch), radio indicators, status dots, scrollbar thumbs, floating message scroll buttons, icon-button background plates (`-4px` inset on controls larger than `26px`, full size on compact controls `<= 26px`, `6px` radius / `4px` up to `20px`, borderless, with active toggles using `accent-primary` at 80% opacity / `accent-hover` at 90% on hover; composer footer controls and timeline start/end corner buttons stay square), and tags and numeric/context/token labels (the theme's chip radius). Other chrome stays square.
- Pick backgrounds by surface role (theme tokens), never by a colour that merely looks close: `surface-field` (the base colour) is reserved for what users type into (composer, inputs, text areas, search rows); `surface-canvas` for reading areas (transcript, read-only viewers, diffs, main panel bodies); `surface-overlay` for floating windows, dialogs, popovers, tooltips and every menu or list picker; `surface-inset` for the editable source editor, code, shell, log and diagnostics output and status cards; `surface-control` for buttons, segmented controls and select triggers; icon controls that rest flush on a canvas (Files panel toolbars, session header buttons) take the canvas they sit on.
- Document new conventions where agents will find them: rules that apply everywhere belong in this file; an area's contract belongs in that area's document, under **Agent conventions** when it fits nowhere else in the body (create the document and add it to the index below when none fits).
- Documentation (this file, `dev-docs/`, skills) describes the current state only. Keep no history: removed features and their names, former behavior ("formerly", "no longer", "replaced by"), PR/commit/date provenance, dated validation logs or abandoned designs; Git holds them. Code that reads older data is described as current behavior. Do not add sentences denying something ("X is not Y", "this does not prove…"); when one would counter a statement elsewhere, correct or delete that statement instead. Prohibitions that tell an agent what never to do remain instructions.

## Coding Principles
- Never add or tighten a security limit (refusal, closed route or list, local-only feature, confirmation, throttle) before Pascal has approved it. Ask him first with the concrete abuse: who, how, and what they would gain that they cannot already do. A device paired over HTTPS has the rights of the host's own application.
- Keep modules narrowly scoped with only the public API callers need (KISS); share helpers through dedicated modules instead of copy/paste (DRY); split files when concerns diverge (state, actions, API, events); isolate platform integrations (HTTP/SSE, IPC, native APIs) in thin adapters surfacing typed events/actions.
- Follow `dev-docs/CACHE_REFRESH_CONVENTIONS.md` for display snapshots, coalesced trailing refreshes, stale-response fencing and authoritative mutation reads. Check existing feature semantics before adding another cache or refresh policy.
- CodeNomad integrates with an independently installed and updated OpenCode service: compatibility depends only on the API/capability contracts actually consumed; the versions pinned to build or test CodeNomad only make its own build reproducible. Never turn tested versions into a daemon allowlist or block a runtime/feature only because its version is untested; a version-specific restriction needs a demonstrated failing test or an identified breaking change in a consumed contract, cited with why the restriction is necessary. Review upstream changes and affected callers rigorously (private API use needs contract scrutiny) instead of exhaustively retesting unchanged contracts. Missing capabilities must fail safely without destructive or mass-loading fallbacks.
- Never stop a process tree with `taskkill /T` or a walk over parent process IDs alone: an orphan keeps its dead parent's ID, which Windows reuses. Use a Job Object or process group created with the process (`crates/codenomad-host-process`), or in Node fixtures `stopFixtureChild`/`processTreeRows` (`scripts/native-fixture-guards.mjs`), which admit a child only when it started no earlier than its parent.
- Never modify OpenCode for Missions autonomy: use and qualify existing native service/plugin mechanisms, and never infer an upstream-extension requirement from the absence of a named scheduling API.
- New qualification drivers, probes and standalone test harnesses follow the project's recorded methods: read [dev-docs/TEST_CONVENTIONS.md](dev-docs/TEST_CONVENTIONS.md) before adding one, and document it in the same method documents.

## Area conventions
Paths are under `packages/rune-app/src/` (Rune) or `packages/server-rs/src/` (server) unless stated.

- **Native Rune application** (`packages/rune-app/`, `crates/codenomad-client/`, `crates/rune-theme-codenomad/`, `crates/codenomad-host-process/`, `scripts/rune/`; composer, transcript and their Rune modules): `dev-docs/RUNE.md`.
- **Missions** (server `missions/`; `crates/codenomad-missions/playbooks/`; Rune `missions/`, `settings/missions/`): `dev-docs/MISSIONS.md`; Rust engine (`crates/codenomad-missions/`) `dev-docs/MISSIONS_ENGINE.md`; calendar rules `dev-docs/MISSIONS_RECURRING.md`.
- **Questions, permissions and pending-request recovery** (server `opencode/controls.rs`, `sessions/`; Rune `agent/`, `shell/status_permissions.rs` and `shell/status_permissions/`; theme `crates/rune-theme-codenomad/src/interruption.rs`): `dev-docs/NATIVE_INTERRUPTION_UX.md`.
- **Long text**: display bounds `dev-docs/TEXT_DISPLAY_BOUNDS.md`.
- **Timeline, transcript scrolling and history search** (Rune `timeline/`, `chat/reader/`, `chat/reading/`): `dev-docs/SESSION_HISTORY_NAVIGATION.md`, `dev-docs/SESSION_HISTORY_QUERIES.md`.
- **Shell, panels, tabs, session sidebar and native menus** (Rune `shell/`, `platform/titlebar.rs`, `platform/titlebar/`): `dev-docs/UI_SHELL.md`.
- **Session state and recovery** (saved activity reconciliation, blank-session cleanup): `dev-docs/SESSION_RECOVERY.md`.
- **Agent memory** (server `memory/`; Rune `settings/memory.rs`, `settings/memory/`): `dev-docs/AGENT_MEMORY.md`.
- **Direct channel** (server `direct/`; client `crates/codenomad-client/src/direct.rs`; Rune `shell/direct.rs`, `shell/direct/`; theme `crates/rune-theme-codenomad/src/shell/direct.rs`): `dev-docs/DIRECT_CHANNEL.md`.
- **Native Telegram bridge** (server `telegram/`; client `crates/codenomad-client/src/telegram.rs`): `dev-docs/TELEGRAM_BRIDGE.md`.
- **Web Push** (server `push/`; client `crates/codenomad-client/src/push.rs`; PWA `scripts/rune/web-push-sw.mjs`; Rune `platform/push_web.rs`, `settings/web/push.rs`): `dev-docs/WEB_PUSH.md`.
- **Settings and Preferences** (settings rows/actions, Preferences window and project context, Providers/Web search, Stats, notifications, bug report): `dev-docs/SETTINGS.md`; provider accounts and usage `dev-docs/PROVIDER_ACCOUNTS.md`; hotkeys `dev-docs/HOTKEYS.md`; palettes `dev-docs/PALETTE_SOURCES.md`; plugin controls `dev-docs/PLUGIN_CONTROLS.md`; right-panel customization and panel extensions `dev-docs/PANEL_EXTENSIONS.md`.
- **Projects and tabs** (closing tabs, temporary workspaces, new-instance launcher, Git-unavailable mode): `dev-docs/PROJECTS.md`.
- **Files panel and Git** (Workspace/Changes/Commits, file watches, Git init, whitespace filter; Rune `files/`, `git/`): `dev-docs/FILES_PANEL.md`.
- **Worktrees and event ownership** (server `worktrees/`, `events/`): `dev-docs/WORKTREE_SESSION_PLACEMENT.md`.
- **OpenCode runtime, setup, upgrades and OpenCode settings**: `dev-docs/OPENCODE_RUNTIME_SETUP.md`; the minimum version, the files CodeNomad writes in OpenCode and runtime qualification: `dev-docs/OPENCODE_COMPATIBILITY.md`; the Design agent and skills: `dev-docs/PANEL_EXTENSIONS.md`; connection budget: `dev-docs/CACHE_REFRESH_CONVENTIONS.md`; session environment: `dev-docs/SESSION_ENVIRONMENT.md`; pruning: `dev-docs/SESSION_PRUNING_RPC.md`.
- **OpenCode integrations** (server `integrations/`): `dev-docs/OPENCODE_INTEGRATIONS.md`; native fixtures (`scripts/fixtures/fake-npm-registry.mjs`) `dev-docs/NATIVE_FIXTURES.md`.
- **Remote Control and Remote Access settings**: `dev-docs/REMOTE_CONTROL.md`; **SideCars**: `dev-docs/architecture.md`.
- **Browser previews and automation**: `dev-docs/BROWSER_AUTOMATION.md`, `dev-docs/BROWSER_DEVICE_EMULATION.md`.
- **Desktop hosts**: data profiles `dev-docs/DESKTOP_DATA_PROFILES.md`; updates and update feed `dev-docs/TAURI_UPDATER.md`; vendored crates `vendor/README.md`.
- **Public help** (`docs/help/`, help entry points): `dev-docs/USER_HELP.md`.
- **Rust server** (`packages/server-rs/`): `packages/server-rs/README.md`.

## Multi-Language Support (i18n)

Never hardcode user-visible strings.
- Rune reads its strings with `strings::t("flat.dot.key")` from the ten catalogues `crates/rune-theme-codenomad/assets/catalogues/<locale>.json`: flat JSON objects with sorted keys. Add a string to `en.json` and the same key to every other locale's file. `catalogue::message` tries the selected catalogue, the overlays and built-in translations, then the English catalogue. `strings::t` panics only when that full lookup fails. The overlays `assets/ssh-messages.json` and `assets/rune-panel-messages.json` hold keys per locale too: an SSH key lives only there (each locale needs it), and a panel key keeps the same text as the catalogues (a test compares them).
- `catalogue::format` supports simple `{name}` replacements (word characters only; never `{file-name}`); plurals use separate keys such as `something.one`/`something.other`, chosen in code.
- A new language needs its `<locale>.json` and an entry wherever an existing locale is listed or the ten locales are counted: `git grep -n 'zh-Hans' -- ':!docs'` finds the lists (catalogue index, `src/catalogue_locales.rs`, the overlays, per-locale formats and their tests, the server's Missions language allowlist); `src/catalogue.rs`, `src/shell.rs` and `scripts/rune/bundle-web.mjs` assert the count. Translate every key (a test rejects an English Alpha feed label).
- The selected locale is the `locale` app preference, persisted via the server config (default `~/.config/codenomad/config.yaml`; `config.json` is migration input only).

## File Length Guidelines (Highlight Only)

File size is a refactoring signal, never by itself a reason to refactor. When a change touches a source file over ~500 lines (target limit ~800) or a test file over ~1000, mention its path and approximate line count in your final response; keep new files under these thresholds unless there is a clear reason.

## Tooling Preferences
- Modify existing files with the `edit` tool; use `write` only to create new files.
- Check a change with the tools that do not compile (`dev-docs/QUALITY.md#check-a-change-without-compiling`). The person who merges judges whether a change could fail to compile. If so, group the ready pull requests and compile them once, on one machine, before merging. Subagents do not compile, and nobody runs the Rust tests locally to validate a pull request: CI does it on `dev`. Any other build needs a reason: reproduce a bug, measure a cost or try the application.

## Desktop Runtime Launch
- Native automation instrumentation starts automatically. Do not configure a fixed CDP port or a manual WebView2 profile.

## Pull Requests
- A PR that changes user-visible behavior (labels, controls, steps, defaults, limitations) updates the affected help pages in the same PR: English first, then the nine translations using each locale's UI labels (`dev-docs/USER_HELP.md`). Help publishes from `main`. Before merging, resolve any non-blocking comment from `.github/workflows/help-update-reminder.yml` by updating the affected pages or confirming that no documented behavior changed.
- After a PR from a disposable branch merges, remove its local worktree and branch; GitHub auto-deletes eligible remote heads. Keep long-lived branches such as `dev`, `main` and `legacy`. Delete a disposable remote branch you created only once its PR is merged or closed for good, and ask before deleting branches created by others or by automation.

## Commit Message Guidelines
- Commit messages: a concise conventional-style subject, then body paragraphs explaining why the change exists, the user-visible behavior change, the implementation approach, important edge cases or platform considerations, and the validation or tests that prevent regressions.
