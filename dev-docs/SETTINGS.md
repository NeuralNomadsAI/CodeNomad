# Settings and Preferences

`npm run test:native:opencode-settings -- <absolute-cli>` exercises Web search
and Images through the Rust routes and the native configuration watcher. Run
`npm run test:native:subagent-nesting -- <absolute-cli>` for depth and inheritance.
See [native fixture setup](NATIVE_FIXTURES.md#plugins-integrations-and-settings).

`npm run test:native:service-usage -- <isolated-cli>` checks service-wide totals with independent projects, a linked checkout and an independent clone. See the [Rust fixture setup](NATIVE_FIXTURES.md#rust-server-fixtures).

| Guide | Contents |
| --- | --- |
| [SETTINGS_STATE_AND_DRAFTS.md](SETTINGS_STATE_AND_DRAFTS.md) | Restoration drafts, cleared startup state file drafts, Remote Access saves, event stream setting diffs, language choice across reconnects, Config Files draft recovery, and SideCar deletion |
| [SETTINGS_STATS_NOTIFICATIONS_UPDATES.md](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md) | Stats period retention and project filtering, notification settings wait/dedup/`aria-live="off"`, app icon conversation badge counts, and Info update feeds |

## Agent conventions

The tab bar gear toggles Preferences. A second press requests the same guarded close as the keyboard shortcut.

Rune opens Preferences in a secondary native desktop window (`packages/rune-app/src/settings/window.rs`) and inline on web and mobile (`settings/web.rs`). `settings/responsive.rs` defines the section order. `settings/host_support.rs` and project-scoped sections use the attached backend's metadata ([route families](ARCHITECTURE_BOUNDARIES.md#server-metadata-contract)). Preferences falls back to General when the selected section becomes unavailable. Config Files stays selected while its draft is dirty.

Settings is about the server of the tab it was opened from (`settings/tab_server.rs`). Every page with a **Server** selector preselects it, and a choice made in a selector holds until Settings is opened from another project. A server that is deleted or no longer offered gives its pages back to this computer. A preference the server enforces must be read and written on that server: General (permissions of new conversations, keep computer awake, Memory), Advanced (`.gitignore`, environment variables), Voice, Providers → Voice and Missions share one selector for theirs, with separate `Preferences` per saved server so that a write in flight ends on its server. Until that server is admitted, they show its status instead of this computer's controls. What this device shows or plays stays in this computer's preferences.

`settings/preferences/` keeps Config, State and Server owner snapshots and their pending choices separate. A reattested matching server retains its queued choices; different or unverified authority clears the documents. [Retry](SETTINGS_STATE_AND_DRAFTS.md#which-language-choice-survives-a-reconnect) reads the owner before sending only unconfirmed choices. Failed custom palette writes require a new explicit gesture. Closing desktop Preferences reports unconfirmed writes; dirty palette, Config Files or Memory drafts retain discard confirmation. Native window close defers through Preferences while these guards apply (`settings/view/lifecycle.rs`). See [cache refresh rules](CACHE_REFRESH_CONVENTIONS.md#common-rules).

Inline Settings (`settings/web.rs`) blocks closing during Config Files, Memory and SideCar writes, defers it during a palette save, and asks before discarding dirty Config Files, palette or Memory drafts. Other shared preference writes can settle after the web view closes; native mobile waits for the bounded close drain.

`settings/preferences/document/` negotiates `settings-atomic-patches` from the attested server. Atomic writes carry minimal transcript, notification-cell and per-key mask changes. Legacy transcript and notification patches materialize defaults from a fresh read; masked environment writes wait for verified atomic support. After a transport drop, reconfirm capability and identity before admitting a dependent write.

| Section | Current behavior and source (under `packages/rune-app/src/settings/`) |
|---|---|
| General | `general.rs`, `fonts.rs`, `behavior.rs`, `data_profiles.rs`, `startup_state.rs`: locale, appearance, optional custom interface and monospace font stacks (`ui.settings.uiFontFamily`, `ui.settings.monoFontFamily`, applied live via `Tx::set_font_families`), defaults for new conversations, active-subsession auto-expansion, and startup restoration. **Autonomous permissions for new conversations** is checked by default (`ui.settings.newConversationPermissions`: `autonomous`); unchecking it selects `supervised`. **Status → Permissions** controls the mode of an existing conversation. Data profiles are folded inside Restore previous state. **Keep computer awake** (`platform/wake_lock.rs`) uses Rune's system-sleep lock (`rune::KeepAwakeGuard`, `KeepAwakeScope::System`) on desktop (Windows, macOS, and Linux D-Bus/portal) while enabled on a local window or when eligible conversations are working or a workspace background shell runs; the desktop server (`packages/server-rs/src/host/wake_lock.rs`) also holds a system-sleep lock while `ui.settings.keepComputerAwake` is enabled (including with all windows closed or after login start) or a session works. Both permit display sleep. |
| Memory in General | `memory.rs`, `memory/`: enable, global/project review, revision-checked edit and Forget, and one-shot Tidy up under the captured workspace and authorized directory. The card is the shown server's, with its project when the tab is on it; a saved server's appears once it answers `/api/memory/settings`, is read again on opening, window focus and after a write (no events), and an open draft stays with the server it was opened on. Tidy up runs over the tab's own connection. See [Agent memory in Preferences](AGENT_MEMORY_PREFERENCES.md). |
| Chat | `remote/telegram.rs`, `remote/discord.rs`, `remote/slack.rs`: the Telegram, Discord and Slack bridge cards of the selected server. Every connected client manages them. While the server is only being rechecked the cards stay, actions disabled; a failed read replaces them with the connection error. |
| Keyboard shortcuts | `shortcuts.rs`, `shortcuts/`: [keyboard shortcuts](HOTKEYS.md). |
| Notifications | `notification_routing.rs`, `notification_settings.rs`: ten categories with independent Screen, History and System choices. The first routing table uses `osNotificationsEnabled`, `notifyOnNeedsInput` and `notifyOnIdle` for System defaults. Enabling a System route requests OS/browser permission in that gesture only in the `Ask` state. |
| Voice | `speech/{view,device,conversation,shared,voice}.rs`: one card each for Dictation, Playback and Conversation, without headings: an `aligned_picker_row` choosing among what works (and the current choice) of the registered [voice providers](DESKTOP_SPEECH.md#voice-providers), with `+` to Providers → Voice and, for server dictation and playback, a test button, both before the list when wide so it lines up with the rows below. Below it come the card's own rows: the prompt voice input switch and the Hex download, the voice field, then the playback mode and output format (hidden while the device's voices read). A problem is written under its row and one retry row at the top covers an unreachable server. Lazy `/api/speech/capabilities`, Classic as the conversation default. Selectors save at once and each save is a patch that preserves sibling settings. `speech/device.rs` protects `device-speech/choice.json` with `choices.lock` (15-second stale threshold), shows remaining Hex bytes before activation and cancels owned preparation on departure. See [desktop speech](DESKTOP_SPEECH.md). |
| Remote Access | `remote.rs`, `remote/`: host tunnel lifecycle, web preview permission, paired devices, one-time pairing links and QR codes. Every card acts on the selected server; a saved one sends this window no events, so its pairing requests are read on a timer. Desktop and inline Settings (Web, Android, iOS) offer the same server selector here and on Chat, and nothing is asked of a saved server before it is admitted. `remote/direct.rs` manages saved listening mode, advertised addresses and password; it rechecks the auth state after password settlement. The server reads the saved mode at startup, only for a desktop launch with HTTPS, `--host-from-config` and no address override (`packages/server-rs/src/host/cli.rs`); **Restart server**, shown under a change that waits, applies it. Standalone deployments choose their listen address at launch with `--host` or `CLI_HOST`, subject to `CODENOMAD_LOCKED_HOST`. See [Remote Control](REMOTE_CONTROL.md). |
| Servers | `servers.rs`, `host_support.rs`: saved server profiles, offline SSH alias saves and TLS consent on certificate-trust failures. Rune echoes `X-CodeNomad-Server-Profiles-Revision` on saved-profile PATCHes only if the authoritative UI-state read supplied it. Under the write lock, the server returns 409 for a supplied revision that mismatches `ui.remoteServers`. The `saved-profile-open` flow hands the selected destination to the originating project window. See [saved-profile relay](REMOTE_RELAY.md#saved-profile-relay) and [opening ownership](PROJECTS.md#remote-opening-ownership). |
| OpenCode | `opencode.rs`, `opencode/`: its server selector is independent of the current project. Status, installation, service actions, Launch at startup, [executable selection](OPENCODE_SETUP_RECOVERY.md#selecting-and-removing-a-local-executable) and log level use the chosen local host or an admitted saved server, whose own preferences they read and write. Logs open for [the local target, a paired browser's own server and an admitted saved server](REMOTE_RELAY.md#opencode-log-access). `switch-to-info` opens this section. Launch at startup uses `GET`/`POST /api/opencode/login-start` in `packages/server-rs/src/opencode/login_start.rs`, with `login_start_windows.rs` for Windows tasks and `login_start_posix.rs` for macOS and Linux. From the desktop, the entry starts the CodeNomad server, which then starts OpenCode; a standalone server's entry starts OpenCode directly, including an already-configured WSL executable in its distribution. See [Start OpenCode at login](OPENCODE_RUNTIME_SETUP.md#start-opencode-at-login). |
| Providers | `providers.rs`, `providers/`: Models opens by default; Web search, Images and Voice load on demand. Voice (`speech/sound/`) edits the CodeNomad server's [voice providers](DESKTOP_SPEECH.md#voice-providers), their keys and models: it needs no project and never receives a key. It follows Models: a picker with **Connect** offers OpenAI and Gemini while they have no key, and a compatible service; each connected service is a card with what it does and, in its header, edit and remove. Connecting and editing use the shared dialog; the trash clears a saved key or removes a compatible service after confirmation, and an environment key shows a lock instead. Models handles saved accounts and model visibility. Follow [a favorite in the composer](#which-model-does-enter-select-after-a-star-click). Web search edits global/project defaults; Images edits `experimental.image_generate` and `experimental.media_blob`. Captured native location and stream health control writes and revalidation. See [Provider accounts](PROVIDER_ACCOUNTS.md). |
| Missions | `missions/`: [Global and playbook defaults](MISSIONS.md#which-profile-does-save-apply), deletion preference, saved configurations and subagent depth. Catalog and depth reads use the captured conversation Location when bound; conditional saves reread on conflict. |
| Stats | `stats.rs`, `stats/{controls,dates,state,view}.rs`: [period navigation](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#returning-to-the-same-stats-period) and [project and tool filters](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#reading-project-stats-without-changing-the-saved-period) use the captured project's backend. Reads cancel on attachment loss or a hidden web document and revalidate on return. Model and tool tables use 25-row pages with **First**, **Previous**, **Next** and **Last** controls and clamp the page when the list shrinks. |
| SideCars | `sidecars/target.rs` uses the OpenCode server picker and saved-profile admission. Each server owns its catalogue, edits and preview requests. [Unconfirmed writes](SETTINGS_STATE_AND_DRAFTS.md#when-a-sidecar-disappears-after-delete) block further edits on their server only; returning to that server reconciles them against a fresh list. Saved-server entries open in isolated preview tabs; external opening and the direct HTTPS switch belong to the host. See [SideCar boundary](architecture.md#agent-conventions). |
| Config Files | `config_files.rs`, `config_files/syntax.rs`: server catalogue IDs (`GET /api/config-files` includes `exists`), default selection following OpenCode global precedence (`opencode.jsonc` over `opencode.json`, falling back to index 0 when `exists` is omitted) with the last chosen home-server file stored in `state.yaml` (`lastConfigFileId`), a dirty-draft guard and JSON/JSONC diagnostics. Trace [the server's destination and version checks](ARCHITECTURE_BOUNDARIES.md#saving-an-opencode-configuration-file) and [draft recovery](SETTINGS_STATE_AND_DRAFTS.md#recovering-a-config-files-draft). |
| Advanced | `advanced.rs`, `advanced/`: blank-session cleanup, unseen subagent markers, Files whitespace, provider balance, follow behavior, system regional settings (`useSystemRegionalSettings`, keeping UI language separate from regional formats and system speech), desktop second-launch focus, and host execution environment. |
| Info | `info.rs`, `info/diagnostics.rs`, `info/server_admin.rs`: **Restart server** and **Stop server** folded under Troubleshooting, versions, support, update feed (`stable`, `preview`, `alpha`), and copy/save diagnostics. The bug report prefills CodeNomad and OpenCode versions, client OS, runtime/platform and window context, UI source, server OS and architecture, and browser information when available. It checks the published form and uses a Markdown fallback for a confirmed incompatible schema (`crates/codenomad-client/src/settings/info.rs`). |

Message detail presets, per-row visibility/expansion, and per-row timeline marker toggles (`timelineVisibility`) are in the conversation header's **Message content** menu (`settings/transcript_preset.rs`, `settings/transcript_filters/`). Named presets keep every timeline marker enabled (`true`); toggling a timeline marker switches to **Custom**, which snapshots and restores `timelineVisibility`. Pointer sweeps commit as a batch and restore the last visible expansion.

`settings/{appearance,contrast,web_contrast,palettes}.rs` separates contrast writes from palette edits and reconciles failed contrast writes authoritatively. Host `ui.settings.highContrast` defaults to `auto`, following the platform contrast preference, including `prefers-contrast: more` on Web. The 14-color workbench supports live drafts and built-in overrides and reset. The 50-preset limit applies to creation; valid saved presets beyond it remain readable. Preserve unrelated slots and merge only edited fields into a freshly read preset. See [contrast curve](PALETTE_SOURCES.md#contrast-curve).

Notifications reach `packages/rune-app/src/shell/notifications/`; only History-routed notices contribute to its unread count and `platform/notification_badge.rs` projection. The focused conversation's History notices are marked read when viewed and on delivery (`workspace::viewed_session`). System callbacks are one-shot, revoke on drop and revalidate the destination.

**App icon → Show conversation status** (`ui.settings.iconShowsSessionStatus`)
switches the icon from unread notices to [conversation counts](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#counting-conversations-on-the-app-icon).
Linux sums the per-window counts; mobile hides the option.

Background Shells and OpenCode logs share the viewport-clamped, non-modal draggable `crates/rune-theme-codenomad/src/output_window.rs`. OpenCode logs are bounded to 128 KiB, read on open or refresh, and cancelled on close or authority change (`settings/opencode/logs.rs`).

Keep funding URLs in `docs/help/funding.json`; Support CodeNomad opens the localized sponsor page. Keep listener addresses, paths, credentials and conversation data out of bug-report prefills.

Rust validation lives in `packages/rune-app/src/settings/preferences/tests/`, `settings/view/tests.rs`, and the owning section's co-located tests. Browser Preferences fixtures live in `packages/rune-app/fixtures/`.

The General checkbox **Open links outside CodeNomad by default** changes
[link gestures](FILES_PANEL_READER.md#where-a-link-opens) for web pages and files in installed
apps. The browser can edit the shared preference and keeps its own link behavior.

## Keeping keyboard focus when Memory appears

Preserve the identity of the containing card as well as the focused control.
In both [desktop](../packages/rune-app/src/settings/view/general.rs) and
[inline](../packages/rune-app/src/settings/web/sections.rs) General,
[Memory](AGENT_MEMORY_PREFERENCES.md#when-does-general-read-the-memory-setting) can
appear above the [startup card](../packages/rune-app/src/settings/startup_state.rs).
Its insertion changes the card's position while `general-startup-state`
and `startup-restore-switch` stay stable.

During a [cold Servers opening](COMMAND_PALETTE.md#why-did-preferences-open-on-general-instead-of-servers),
delay `GET /api/meta` and tab to **Restore previous state**. A supported
destination replaces General. If support is withdrawn on a verified local
host, General stays open and the switch should keep focus as Memory appears.
For a disabled switch, check [profile ownership](../packages/rune-app/src/workspace/state/persistence_state.rs),
pending startup commands and any profile change or reload in progress.

## Which model does Enter select after a star click?

In the [keyboard fixture](../packages/rune-app/src/composer/chrome_tests/model_picker_and_thinking.rs),
`claude-opus` is current. Press **Up** to highlight `claude-sonnet` under
**Recent**. Star `claude-opus`, return focus to the search field and press
**Enter**. The first row now belongs to **Favorites**. The request still
selects `claude-sonnet`, even though its position changed.

The composer and Mission model fields share one [picker](../packages/rune-app/src/model_picker/mod.rs).
Trace three decisions, with `choose_base` in the
[composer's adapter](../packages/rune-app/src/composer/model_picker.rs):

1. `overlay` reads favorites and hidden models from settings. With an empty
   search and the favorites filter inactive, `visible_groups` puts each
   eligible pair in its first matching group: **Favorites**, **Recent**
   (newest first), then its provider. In the grouping fixture, `gpt-5`
   occurs in both saved lists and appears once. Hidden and absent entries
   cannot populate a group. The unavailable current model `retired-1`
   keeps a disabled provider row.
2. Search and an active favorites filter use provider headings. The filter
   requires at least one visible, available favorite. It keeps the visible
   current model even when unstarred. The search still applies to that row.
3. `highlighted_model` finds the saved provider and model IDs in the new
   keyboard order. If the pair disappears, it clamps the saved index.
   `choose_base` checks availability, visibility and the selection lock
   before dispatch. Follow [selection confirmation](SESSION_RECOVERY.md#why-does-send-wait-after-a-model-selection)
   to see when the choice reaches **Recent**.

## Why is Subagent depth disabled in the global configuration directory?

In **Missions → Subagent depth**, a displayed limit can come from OpenCode
even when the project has no separate file to edit. Compare `effectiveDepth`
and `project` in the [response](../crates/codenomad-client/src/settings/missions/depth.rs)
to `GET /api/workspaces/{id}/subagent-depth`. The
[picker](../packages/rune-app/src/settings/missions/depth.rs) requires both
a native `capability` and a project target.

Follow `global_location_exposes_nested_opencode_when_present` in the
[server tests](../packages/server-rs/src/subagent_depth/tests.rs). The
project directory and OpenCode's global directory are the same:

1. With only `opencode.json` at the root, the file belongs to Global.
   [`resolve_targets`](../packages/server-rs/src/subagent_depth/mod.rs)
   returns one target and the depth read reports `project: null`.
2. With `.opencode/opencode.jsonc` also present, the nested file supplies
   the project target. Check `project.path` for that file and
   `project.expectation` for the revision used by the
   [conditional save](../packages/rune-app/src/settings/missions/depth/writes.rs).

For a `409`, check when it occurred. The depth route uses strict resolution
on reads and writes: `opencode.json` and `opencode.jsonc` side by side in
one layer cause a conflict. A write can also conflict if the project
document changed since the read. In that case `edit` rejects the stale
expectation before replacing the file.
