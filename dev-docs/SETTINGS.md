# Settings and Preferences

`npm run test:native:opencode-settings -- <absolute-cli>` exercises Web search
and Images through the Rust routes and the native configuration watcher. Run
`npm run test:native:subagent-nesting -- <absolute-cli>` for depth and inheritance.
See [native fixture setup](NATIVE_FIXTURES.md#plugins-integrations-and-settings).

`npm run test:native:service-usage -- <isolated-cli>` checks service-wide totals with independent projects, a linked checkout and an independent clone. See the [Rust fixture setup](NATIVE_FIXTURES.md#rust-server-fixtures).

## Agent conventions

The tab bar gear toggles Preferences. A second press requests the same guarded close as the keyboard shortcut.

Rune opens Preferences in a secondary native desktop window (`packages/rune-app/src/settings/window.rs`) and inline on web and mobile (`settings/web.rs`). `settings/responsive.rs` defines the section order. `settings/host_support.rs` and project-scoped sections use the attached backend's metadata ([route families](architecture.md#server-metadata-contract)). Preferences falls back to General when the selected section becomes unavailable. Config Files stays selected while its draft is dirty.

Settings is about the server of the tab it was opened from (`settings/tab_server.rs`). Every page with a **Server** selector preselects it, and a choice made in a selector holds until Settings is opened from another project. A server that is deleted or no longer offered gives its pages back to this computer. A preference the server enforces must be read and written on that server: General (permissions of new conversations, keep computer awake, Memory), Advanced (`.gitignore`, environment variables), Voice, Providers → Voice and Missions share one selector for theirs, with separate `Preferences` per saved server so that a write in flight ends on its server. Until that server is admitted, they show its status instead of this computer's controls. What this device shows or plays stays in this computer's preferences.

`settings/preferences/` keeps Config, State and Server owner snapshots and their pending choices separate. A reattested matching server retains its queued choices; different or unverified authority clears the documents. [Retry](#which-language-choice-survives-a-reconnect) reads the owner before sending only unconfirmed choices. Failed custom palette writes require a new explicit gesture. Closing desktop Preferences reports unconfirmed writes; dirty palette, Config Files or Memory drafts retain discard confirmation. Native window close defers through Preferences while these guards apply (`settings/view/lifecycle.rs`). See [cache refresh rules](CACHE_REFRESH_CONVENTIONS.md#common-rules).

Inline Settings (`settings/web.rs`) blocks closing during Config Files, Memory and SideCar writes, defers it during a palette save, and asks before discarding dirty Config Files, palette or Memory drafts. Other shared preference writes can settle after the web view closes; native mobile waits for the bounded close drain.

`settings/preferences/document/` negotiates `settings-atomic-patches` from the attested server. Atomic writes carry minimal transcript, notification-cell and per-key mask changes. Legacy transcript and notification patches materialize defaults from a fresh read; masked environment writes wait for verified atomic support. After a transport drop, reconfirm capability and identity before admitting a dependent write.

| Section | Current behavior and source (under `packages/rune-app/src/settings/`) |
|---|---|
| General | `general.rs`, `fonts.rs`, `behavior.rs`, `data_profiles.rs`, `startup_state.rs`: locale, appearance, optional custom interface and monospace font stacks (`ui.settings.uiFontFamily`, `ui.settings.monoFontFamily`, applied live via `Tx::set_font_families`), defaults for new conversations, active-subsession auto-expansion, and startup restoration. **Autonomous permissions for new conversations** is checked by default (`ui.settings.newConversationPermissions`: `autonomous`); unchecking it selects `supervised`. **Status → Permissions** controls the mode of an existing conversation. Data profiles are folded inside Restore previous state. **Keep computer awake** (`platform/wake_lock.rs`) uses Rune's system-sleep lock (`rune::KeepAwakeGuard`, `KeepAwakeScope::System`) on desktop (Windows, macOS, and Linux D-Bus/portal) while enabled on a local window or when eligible conversations are working or a workspace background shell runs; the desktop server (`packages/server-rs/src/host/wake_lock.rs`) also holds a system-sleep lock while `ui.settings.keepComputerAwake` is enabled (including with all windows closed or after login start) or a session works. Both permit display sleep. |
| Memory in General | `memory.rs`, `memory/`: enable, global/project review, revision-checked edit and Forget, and one-shot Tidy up under the captured workspace and authorized directory. The card is the shown server's, with its project when the tab is on it; a saved server's appears once it answers `/api/memory/settings`, is read again on opening, window focus and after a write (no events), and an open draft stays with the server it was opened on. Tidy up runs over the tab's own connection. See [Agent memory](AGENT_MEMORY.md). |
| Chat | `remote/telegram.rs`, `remote/discord.rs`, `remote/slack.rs`: the Telegram, Discord and Slack bridge cards of the selected server. Every connected client manages them. While the server is only being rechecked the cards stay, actions disabled; a failed read replaces them with the connection error. |
| Keyboard shortcuts | `shortcuts.rs`, `shortcuts/`: [keyboard shortcuts](HOTKEYS.md). |
| Notifications | `notification_routing.rs`, `notification_settings.rs`: nine categories with independent Screen, History and System choices. The first routing table uses `osNotificationsEnabled`, `notifyOnNeedsInput` and `notifyOnIdle` for System defaults. Enabling a System route requests OS/browser permission in that gesture only in the `Ask` state. |
| Voice | `speech/{view,device,conversation,shared,voice}.rs`: one card each for Dictation, Playback and Conversation, without headings: an `aligned_picker_row` choosing among what works (and the current choice) of the registered [voice providers](DESKTOP_SPEECH.md#voice-providers), with `+` to Providers → Voice and, for server dictation and playback, a test button, both before the list when wide so it lines up with the rows below. Below it come the card's own rows: the prompt voice input switch and the Hex download, the voice field, then the playback mode and output format (hidden while the device's voices read). A problem is written under its row and one retry row at the top covers an unreachable server. Lazy `/api/speech/capabilities`, Classic as the conversation default. Selectors save at once and each save is a patch that preserves sibling settings. `speech/device.rs` protects `device-speech/choice.json` with `choices.lock` (15-second stale threshold), shows remaining Hex bytes before activation and cancels owned preparation on departure. See [desktop speech](DESKTOP_SPEECH.md). |
| Remote Access | `remote.rs`, `remote/`: host tunnel lifecycle, web preview permission, paired devices, one-time pairing links and QR codes. Every card acts on the selected server; a saved one sends this window no events, so its pairing requests are read on a timer. Desktop and inline Settings (Web, Android, iOS) offer the same server selector here and on Chat, and nothing is asked of a saved server before it is admitted. `remote/direct.rs` manages saved listening mode, advertised addresses and password; it rechecks the auth state after password settlement. The server reads the saved mode at startup, only for a desktop launch with HTTPS, `--host-from-config` and no address override (`packages/server-rs/src/host/cli.rs`); on desktop, **File → Quit Completely** then reopening applies a change. Standalone deployments choose their listen address at launch with `--host` or `CLI_HOST`, subject to `CODENOMAD_LOCKED_HOST`. See [Remote Control](REMOTE_CONTROL.md). |
| Servers | `servers.rs`, `host_support.rs`: saved server profiles, offline SSH alias saves and TLS consent on certificate-trust failures. Rune echoes `X-CodeNomad-Server-Profiles-Revision` on saved-profile PATCHes only if the authoritative UI-state read supplied it. Under the write lock, the server returns 409 for a supplied revision that mismatches `ui.remoteServers`. The `saved-profile-open` flow hands the selected destination to the originating project window. See [saved-profile relay](REMOTE_CONTROL.md#saved-profile-relay) and [opening ownership](PROJECTS.md#remote-opening-ownership). |
| OpenCode | `opencode.rs`, `opencode/`: its server selector is independent of the current project. Status, installation, service actions, Launch at startup, [executable selection](OPENCODE_RUNTIME_SETUP.md#selecting-and-removing-a-local-executable) and log level use the chosen local host or an admitted saved server, whose own preferences they read and write. Logs open for [the local target, a paired browser's own server and an admitted saved server](REMOTE_CONTROL.md#opencode-log-access). `switch-to-info` opens this section. Launch at startup uses `GET`/`POST /api/opencode/login-start` in `packages/server-rs/src/opencode/login_start.rs`, with `login_start_windows.rs` for Windows tasks and `login_start_posix.rs` for macOS and Linux. From the desktop, the entry starts the CodeNomad server, which then starts OpenCode; a standalone server's entry starts OpenCode directly, including an already-configured WSL executable in its distribution. See [Start OpenCode at login](OPENCODE_RUNTIME_SETUP.md#start-opencode-at-login). |
| Providers | `providers.rs`, `providers/`: Models opens by default; Web search, Images and Voice load on demand. Voice (`speech/sound/`) edits the CodeNomad server's [voice providers](DESKTOP_SPEECH.md#voice-providers), their keys and models: it needs no project and never receives a key. It follows Models: a picker with **Connect** offers OpenAI and Gemini while they have no key, and a compatible service; each connected service is a card with what it does and, in its header, edit and remove. Connecting and editing use the shared dialog; the trash clears a saved key or removes a compatible service after confirmation, and an environment key shows a lock instead. Models handles saved accounts and model visibility. Follow [a favorite in the composer](#which-model-does-enter-select-after-a-star-click). Web search edits global/project defaults; Images edits `experimental.image_generate` and `experimental.media_blob`. Captured native location and stream health control writes and revalidation. See [Provider accounts](PROVIDER_ACCOUNTS.md). |
| Missions | `missions/`: [Global and playbook defaults](MISSIONS.md#which-profile-does-save-apply), deletion preference, saved configurations and subagent depth. Catalog and depth reads use the captured conversation Location when bound; conditional saves reread on conflict. |
| Stats | `stats.rs`, `stats/{controls,dates,state,view}.rs`: [period navigation](#returning-to-the-same-stats-period) and [project and tool filters](#reading-project-stats-without-changing-the-saved-period) use the captured project's backend. Reads cancel on attachment loss or a hidden web document and revalidate on return. Model and tool tables use 25-row pages with **First**, **Previous**, **Next** and **Last** controls and clamp the page when the list shrinks. |
| SideCars | `sidecars/target.rs` uses the OpenCode server picker and saved-profile admission. Each server owns its catalogue, edits and preview requests. [Unconfirmed writes](#when-a-sidecar-disappears-after-delete) block further edits on their server only; returning to that server reconciles them against a fresh list. Saved-server entries open in isolated preview tabs; external opening and the direct HTTPS switch belong to the host. See [SideCar boundary](architecture.md#agent-conventions). |
| Config Files | `config_files.rs`, `config_files/syntax.rs`: server catalogue IDs, a dirty-draft guard and JSON/JSONC diagnostics. Trace [the server's destination and version checks](architecture.md#saving-an-opencode-configuration-file) and [draft recovery](#recovering-a-config-files-draft). |
| Advanced | `advanced.rs`, `advanced/`: blank-session cleanup, unseen subagent markers, Files whitespace, provider balance, follow behavior, desktop second-launch focus, and host execution environment. |
| Info | `info.rs`, `info/diagnostics.rs`: versions, support, update feed (`stable`, `preview`, `alpha`), and copy/save diagnostics. The bug report prefills CodeNomad and OpenCode versions, client OS, runtime/platform and window context, UI source, server OS and architecture, and browser information when available. It checks the published form and uses a Markdown fallback for a confirmed incompatible schema (`crates/codenomad-client/src/settings/info.rs`). |

Message detail presets and per-row visibility/expansion are in the conversation header's **Message content** menu (`settings/transcript_preset.rs`, `settings/transcript_filters/`). Pointer sweeps commit as a batch and restore the last visible expansion.

`settings/{appearance,contrast,web_contrast,palettes}.rs` separates contrast writes from palette edits and reconciles failed contrast writes authoritatively. Host `ui.settings.highContrast` defaults to `auto`, following the platform contrast preference, including `prefers-contrast: more` on Web. The 14-color workbench supports live drafts and built-in overrides and reset. The 50-preset limit applies to creation; valid saved presets beyond it remain readable. Preserve unrelated slots and merge only edited fields into a freshly read preset. See [contrast curve](PALETTE_SOURCES.md#contrast-curve).

Notifications reach `packages/rune-app/src/shell/notifications/`; only History-routed notices contribute to its unread count and `platform/notification_badge.rs` projection. The focused conversation's History notices are marked read when viewed and on delivery (`workspace::viewed_session`). System callbacks are one-shot, revoke on drop and revalidate the destination.

**App icon → Show conversation status** (`ui.settings.iconShowsSessionStatus`)
switches the icon from unread notices to [conversation counts](#counting-conversations-on-the-app-icon).
Linux sums the per-window counts; mobile hides the option.

Background Shells and OpenCode logs share the viewport-clamped, non-modal draggable `crates/rune-theme-codenomad/src/output_window.rs`. OpenCode logs are bounded to 128 KiB, read on open or refresh, and cancelled on close or authority change (`settings/opencode/logs.rs`).

Keep funding URLs in `docs/help/funding.json`; Support CodeNomad opens the localized sponsor page. Keep listener addresses, paths, credentials and conversation data out of bug-report prefills.

Rust validation lives in `packages/rune-app/src/settings/preferences/tests/`, `settings/view/tests.rs`, and the owning section's co-located tests. Browser Preferences fixtures live in `packages/rune-app/fixtures/`.

The General checkbox **Open links outside CodeNomad by default** changes
[link gestures](FILES_PANEL.md#where-a-link-opens) for web pages and files in installed
apps. The browser can edit the shared preference and keeps its own link behavior.

## Keeping keyboard focus when Memory appears

Preserve the identity of the containing card as well as the focused control.
In both [desktop](../packages/rune-app/src/settings/view/general.rs) and
[inline](../packages/rune-app/src/settings/web/sections.rs) General,
[Memory](AGENT_MEMORY.md#when-does-general-read-the-memory-setting) can
appear above the [startup card](../packages/rune-app/src/settings/startup_state.rs).
Its insertion changes the card's position while `general-startup-state`
and `startup-restore-switch` stay stable.

During a [cold Servers opening](COMMAND_PALETTE.md#why-did-preferences-open-on-general-instead-of-servers),
delay `GET /api/meta` and tab to **Restore previous state**. A supported
destination replaces General. If support is withdrawn on a verified local
host, General stays open and the switch should keep focus as Memory appears.
For a disabled switch, check [profile ownership](../packages/rune-app/src/workspace/state/persistence_state.rs),
pending startup commands and any profile change or reload in progress.

## Which drafts return after turning restoration back on?

Use two desktop windows in one temporary profile. Turn **Restore previous
state** off in A, type a short unsent message in each window, then turn
restoration on in A. Let B finish applying the change and quit without
editing anything else. Both messages return:

- **A issued the command.** After a confirmed disable, the
  [store](../packages/rune-app/src/platform/storage/native/lifecycle.rs)
  removes old startup files before enabling restoration. The
  [workspace](../packages/rune-app/src/workspace/persistence/mutations.rs)
  then marks everything still open for saving.
- **B received a new generation.** An explicit clear also produces a new
  generation with restoration enabled. The
  [registry](../packages/rune-app/src/platform/storage/native/windows.rs)
  records whether the last clear ran while restoration was off. Only then
  does the policy report `reactivated`, and B marks its open content for
  saving once its old files are gone.

After an explicit clear with restoration on, B's unchanged revision
[suppresses the snapshot](../packages/rune-app/src/workspace/persistence/snapshot.rs)
even on exit. An edit made in B after it starts applying the clear lets it
[rejoin the restart list](SESSION_RECOVERY.md#another-window-starts-the-clear).

The [two-window test](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
also covers a window that misses the disabled step, and a clear that lands
before B reads the reactivation result. B finishes the first policy before
starting the next one, so the later clear wins.

Turning restoration off then on saves what is still open, including content
that survived an earlier clear on screen.

### A notification arrives during a local change

If A loses its draft, trace the [watcher](../packages/rune-app/src/platform/window_restore.rs).
It can read the new generation while `restore-enabled.json` still says
`false`. The [restart test](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
queues that observation, confirms the local command, then delivers the final
policy. Check the message after reopening A without another edit.

Before removing files, the [store](../packages/rune-app/src/platform/storage/native/profile_policy.rs)
rereads both values. A stale notification leaves the live draft eligible
for saving. If the read fails, [writes stay blocked](../packages/rune-app/src/platform/storage/native/windows/tests.rs).
**Retry** applies the same policy again, because the watcher reports each
change once. It keeps the revisions of the first attempt, so text typed since
the clear is saved. If the window had already accepted that generation while
restoration was off, its content is marked for saving once the preference is
read again, through **Retry**, a repeated notification or the Settings switch.

Repairing an unreadable preference within the same generation reloads the
existing files. The [repair test](../packages/rune-app/src/workspace/persistence/tests.rs)
blocks a blank revision 8 from overwriting revision 7 during that read.

## Why did a file draft return after clearing startup state?

Follow `startup_state_card_renders_and_controls_native_persistence` in
the [desktop fixture](../packages/rune-app/src/settings/view/tests/palettes_startup.rs).
With **Restore previous state** enabled, the fixture puts the text `draft`
in an open editor for `a.rs`, then chooses **Clear saved startup state**.
Check the profile twice, without editing anything else:

| When | `state.json` | `workspace-file-drafts.json` |
|---|---|---|
| Clear succeeds and the window stays idle | Absent | Absent |
| The window quits normally | Absent | Contains `a.rs` and `draft` |

The [startup command](../packages/rune-app/src/settings/startup_state.rs)
passes the result to the workspace. [`apply_cleared`](../packages/rune-app/src/workspace/persistence/mutations.rs)
discards unopened saved drafts and marks the open edits dirty. Compare
the two revision checks:

- [`cleared_revision`](../packages/rune-app/src/workspace/persistence/snapshot.rs)
  suppresses the unchanged workspace snapshot even on exit.
- [`cleared_file_drafts_revision`](../packages/rune-app/src/workspace/persistence/file_drafts.rs)
  keeps the idle writer quiet. On [exit](../packages/rune-app/src/workspace/persistence/exit.rs),
  `flush_file_drafts` compares the live draft revision with `saved_file_drafts`
  and saves the open edits.

If a file edit arrives **during** Clear, its revision exceeds `base_drafts`.
That branch schedules a fresh save while the window is still open.
For a message with an attachment, follow the
[composer draft through restart](SESSION_RECOVERY.md#trace-a-desktop-draft-through-restart).

### A closed web preview returns after clearing startup state

Check `preview_history_ok` in the [startup command](../packages/rune-app/src/settings/startup_state.rs),
then inspect the next `preview-history.json`. The [desktop fixture](../packages/rune-app/src/settings/view/tests/palettes_startup.rs)
starts with two histories. Clear removes the file. `ses_open` navigates
while Clear is running; after the window exits, the file contains only
that page's two addresses. [Persistence](../packages/rune-app/src/workspace/persistence/preview_history.rs)
compares the page's navigation with the revision recorded when Clear
started, so a visit made before the result arrives is still saved.
Closing the desktop window waits up to five seconds for that result before
[releasing the pages](../packages/rune-app/src/preview/session.rs).

The [preview host](../packages/rune-app/src/preview/history.rs) keeps the
history of each tab's page, including hidden and floating previews.
A successful clear, or disabling restoration with successful cleanup, also
drops the in-memory history of closed previews.
For another window, trace the [profile policy](../packages/rune-app/src/workspace/state/polling.rs)
through the [two-window fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs).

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

## Returning to the same Stats period

Open **Stats** with **Entire service**, **Tools → None** and a seven-day
period. Once the figures appear, choose **Previous period** and then
**Next period**. Even if a minute passes between clicks, the end time
matches the original snapshot. Choose **Latest** to bring it up to date.

1. **Previous period** captures the displayed snapshot's `range.to` as
   `window_anchor_to`. Without a snapshot or an existing anchor,
   [`effective_anchor`](../packages/rune-app/src/settings/stats/controls.rs)
   uses the current time. For an end time `T`, the
   [window calculation](../packages/rune-app/src/settings/stats/state.rs)
   moves from `[T − 7 days, T)` to `[T − 14 days, T − 7 days)`.
   The shared boundary belongs to the newer period. Each day spans
   86,400,000 milliseconds.
2. **Next period** returns `window_offset` to zero and keeps the anchor.
   The [dashboard](../packages/rune-app/src/settings/stats.rs) still calls
   `fresh_filtered`, so the saved service period stays untouched. In the
   [navigation fixture](../packages/rune-app/src/settings/stats/tests.rs),
   even a clock 500 seconds past `T` yields the original range. The same
   round trip covers 7, 30, 90 and 365 days.
3. **Latest** clears the anchor. With the original settings this restores
   the default `owner`/`cached`/`fresh` path. If **Current project** is
   selected or **Tools** is set to **Summary** or **Detail**, the next
   read uses a rolling range and keeps the filters. Choosing a period
   length also resets the anchor.

For keyboard navigation, follow the [focus handlers](../packages/rune-app/src/settings/stats/view.rs).
In the [keyboard fixture](../packages/rune-app/src/settings/stats/view_tests.rs),
pressing **Enter** on **Next period** at offset one disables that button
and moves focus to **Latest**. Pressing **Enter** again returns focus to
**Previous period**.

## Reading project Stats without changing the saved period

The [server fixture](../packages/server-rs/src/usage/tests.rs) requests
seven days of tool detail for a folder outside Git. It gets three calls:
two successful reads and one failed edit. The project's totals come back
with `projectId: "dir_non_vcs_hash_123"` and the fixture's `ui.serviceUsage`
stays empty.

1. **Choose the read.** For `GET /api/workspaces/{id}/service-usage`,
   [`fresh_filtered`](../crates/codenomad-client/src/settings/stats.rs)
   sends a half-open interval `[from, to)` in epoch milliseconds, a time
   zone, `scope` and `tools`. The [query parser](../packages/server-rs/src/usage/query.rs)
   treats either explicit filter as a filtered read, even `scope=service`
   or `tools=none`. Combining a filter with `restorePeriod=true` returns
   `400`. Compare the [Stats panel](../packages/rune-app/src/settings/stats.rs)
   calls to `cached` and `fresh` during [period restoration](CACHE_REFRESH_CONVENTIONS.md#stats-restoration-and-native-cost).
2. **Check the project.** With `scope=project&tools=detail`,
   [`resolve_root_project`](../packages/server-rs/src/usage/project.rs)
   verifies the workspace root and reads its OpenCode Location. The
   [handler](../packages/server-rs/src/usage/mod.rs) sends the resulting
   `project.id` as `project` to `/api/experimental/session/stats`.
   Count requests in the fixture: one Location lookup and one Stats read.
   A caller-supplied `projectID` fails before either call. A Location
   returning the literal ID `global` stops after the lookup with
   `403 global_scope_not_allowed`. Never substitute service totals.
3. **Interpret the result.** The [validator](../packages/server-rs/src/usage/validate.rs)
   checks the exact range and requested tool mode. The server rechecks
   workspace and directory ownership before publishing. `Tools::None`
   has no totals. In the [client fixture](../crates/codenomad-client/src/settings/stats_tests.rs),
   `Summary` reports zero calls. Only `Detail` supplies per-tool rows.
   The failed edit counts even though its median duration is absent.
   The server fixture returns `413 too_large` for 2,001 tool rows.

Check the request scope, tool mode, exact range and owner proof before
publishing a reply. In `filtered_replies_are_fenced_to_active_scope_tools_range_and_owner`,
a late owner response identifying `root-b` clears the figures already
accepted for `root-a`. Responses with `401`, `403` or `413` also clear the
display. The route sets `Cache-Control: no-store` and limits the interval
to 366 days and the native Stats response to 8 MiB, 2,000 models and
2,000 tool rows.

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

## Did Remote Access save the change?

In the [listening mode test](../packages/rune-app/src/settings/remote/tests/direct_access.rs),
the server listens locally. Save `all` and reopen Preferences while
the saved configuration read returns `503`. The restart notice still
reflects the confirmed change. Retry restores editing once the
configuration is readable again.

For a port or listening mode change, follow
[`set_direct_setting`](../crates/codenomad-client/src/settings/remote/direct_setting.rs).
If the PATCH loses its response or returns a server error, the client
reads `/api/storage/config/server?authoritative=1`. A matching value
confirms the save. An explicit server error message can remain as a warning.
The [running addresses](../packages/rune-app/src/settings/remote/direct.rs)
still come from the live server until restart.

If the server confirmed a change but the UI reports failure, check the
[direct access](../packages/rune-app/src/settings/remote/direct/sync.rs)
and [tunnel](../packages/rune-app/src/settings/remote/poll.rs) reply handlers.
An [empty poll](PROMPT_DELIVERY.md#a-reply-arrives-between-polls) leaves the
receiver in place. The worker can send its last reply and exit before the
next poll. Only a receive returning `Closed` indicates a drained channel.

## When a notification waits for settings

In the [delivery fixture](../packages/rune-app/src/shell/notifications/tests.rs),
the window is unfocused and `Config` is refreshing. The same `NeedsInput`
notice (`1:question`) arrives twice. [`system_notification`](../packages/rune-app/src/settings/delivery.rs)
returns `WaitingForSettings`. [`deliver`](../packages/rune-app/src/shell/notifications.rs)
keeps one entry in `deferred` per category, event ID and **full target**,
including the tab, workspace and occurrence. The fixture restores the
confirmed settings, retries that entry and records one System notification.

If the count stays at zero, check two things:

- **Is the question still open?** After [the initial check](architecture.md#checking-a-question-or-completion-before-notifying),
  [`collect`](../packages/rune-app/src/shell/notifications/attention.rs)
  removes deferred requests that disappear from the updated list.
  On retry, [`observes_notification`](../packages/rune-app/src/workspace/state/notification.rs)
  checks ownership and an online observer for the conversation. A
  completion also requires that work has stopped.
- **Which destinations are enabled?** Delivery uses the
  [confirmed configuration](../packages/rune-app/src/settings/preferences/document/mod.rs).
  [`claim_routes`](../packages/rune-app/src/shell/notifications/messages.rs)
  tracks Screen and History together, separately from System. On desktop,
  focus in the main window or Preferences suppresses System unless
  `osNotificationsAllowWhenVisible` is true. In the [focus test](../packages/rune-app/src/shell/notifications/in_app/tests.rs),
  the first copy claims History while the window has focus. After the
  window loses focus, a second copy claims only System.

For a missing or unexpected default, trace
[the first route change](CACHE_REFRESH_CONVENTIONS.md#saving-the-first-notification-route).

## Why do two tabs produce one System notification?

In the [two-window test](../packages/rune-app/src/shell/notifications/tests.rs),
deliver `NeedsInput` event `1:form-1` for `ses_root` in an unfocused window.
Close the first tab and deliver the same event from another workspace in
that window. The count stays at one. A second unfocused window records
its own copy.

- [Closing the tab](../packages/rune-app/src/workspace/state/tabs/close.rs)
  calls `forget_tab`. It drops that tab's deferred notices and click routes
  but keeps the window's recent delivery claims.
- For the same category and event ID, [`same_event_scope`](../packages/rune-app/src/settings/delivery.rs)
  compares session IDs and server IDs across tabs. If both server IDs are
  absent, it compares backend URLs. A target with a server ID matches only
  another target with that ID.
- [`deliver`](../packages/rune-app/src/shell/notifications.rs) stops at
  `already_delivered` while the System claim is retained. If the OS stays
  quiet, trace `Host::show_system`: `claim_routes` records the attempt
  before the call to the platform.

## Why does a Web notification have `aria-live="off"`?

Follow `checkNotifications` in the
[Chromium fixture](../packages/rune-app/fixtures/providers-web/checks-settings-sections.mjs).
The `tui.toast.show` event creates a **Fixture toast** card. Inspect two
nodes in the accessibility tree:

| Node | Informational message | Error |
|---|---|---|
| [Visible card](../crates/rune-theme-codenomad/src/shell/notices.rs) | `role="status"`, `aria-live="off"` | `role="alert"`, `aria-live="off"` |
| Announcement with `aria-atomic="true"` | `aria-live="polite"` | `aria-live="assertive"` |

The card exposes the title as its name and the message as its description.
On Web, [`Inbox::announce_pending`](../packages/rune-app/src/shell/notifications/in_app.rs)
sends the title and body through `Tx::announce` once per toast record.
A blank title yields just the body. The [urgency mapping](../crates/rune-theme-codenomad/src/shell/notices/history.rs)
also assigns `polite` to warnings and successes.

Compare the [inbox test](../packages/rune-app/src/shell/notifications/in_app/tests.rs)
with the Chromium fixture:

- With history open, `First` and `Second` wait. On resume both are
  announced once. The history-only entry brings the unread count to three.
- Two separate `Same error` records produce two assertive announcements.
  Checking the same records again produces zero.
- In the 390 px Chromium fixture, the two-second **Fixture toast** expires
  while **More actions** still reports `1 unread`. The next error brings
  the count to `2 unread`.

For a failed save, trace `settings.preferenceSaveFailed` from the
[settings poll](../packages/rune-app/src/settings/poll.rs) through
[`variant_for`](../packages/rune-app/src/shell/notifications/messages.rs).

## Counting conversations on the app icon

In the [workspace fixture](../packages/rune-app/src/shell/workspace_hooks.rs),
`ses-wait` needs permission and `ses-work` is working. With **Show conversation
status** enabled, the count is one. Windows shows Paused because waiting
takes priority over Busy. With just the working conversation, the count
is zero and the progress indicator can still show Busy.

After Settings polling, [`publish_icon_status`](../packages/rune-app/src/shell/notifications.rs)
uses the window's open tabs. [`icon_status_by_scope`](../packages/rune-app/src/workspace/state/idle_markers/hydration.rs)
groups observations by session ID and [attested server](../packages/rune-app/src/workspace/state/idle_markers/authority.rs).
Tabs without an attested server count separately.

- A pending permission or Form in any contributing tab counts the conversation
  once as waiting.
- A finished conversation counts only if every contributing tab reports it
  as an unseen top-level completion. A child can keep a
  [sidebar badge](UI_SHELL.md#marking-a-session-tree-as-read) without adding
  to this count.

In the [two-server fixture](../packages/rune-app/src/workspace/state/idle_markers/tests/owner_move_reconnect.rs),
viewing `ses_same` on `srv-a` leaves one unseen completion on `srv-b`.
Compare the [notification tests](../packages/rune-app/src/shell/notifications/tests.rs)
for the sum: two waiting and one finished produce a count of three.

## Which settings changed on the event stream?

At desktop startup, [the main window](../packages/rune-app/src/settings/appearance.rs)
waits for the initial appearance. If its own server is still starting or
has given its address but stopped answering, it draws after one second.
[Preferences](../packages/rune-app/src/settings/view/render.rs) shares that
decision. Check the [startup cases](../packages/rune-app/src/launcher/tests/selection_and_ui.rs)
with a slow server and an early failure. The timer follows the
[launcher](../packages/rune-app/src/launcher/mod.rs): when it is neither
booting nor holding a local host, a pending timer is cancelled. Selecting
a saved server can leave that host running. Once Config and State have
both arrived, later waits use the ordinary appearance path.

The [event fixture](../packages/rune-app/src/settings/preferences/tests/events.rs)
starts with English and system appearance. Opening the
[stream](../crates/codenomad-client/src/settings/watch.rs) marks both Config
and State for refresh. `take()` consumes those two flags. The fixture
drains the other opening notifications before attaching the main window
waker: a Telegram status refresh can also wake that window.

With Server settings inactive, follow the two subsequent events through
[`Preferences::poll`](../packages/rune-app/src/settings/preferences/sync.rs).
`storage.configChanged` triggers one authoritative read of `config/ui`
and the locale becomes `he`. `storage.stateChanged` reads `state/ui`
and the appearance becomes `dark`. Check the request path and the value
after each response.

## Which language choice survives a reconnect?

Select French, then German while the French save is in flight. In the
[reconnection fixture](../packages/rune-app/src/settings/preferences/tests/binding.rs),
the client reconnects to the same address and both connections identify
`fixture-profile`. The [language selector](../packages/rune-app/src/settings/general/view.rs)
still shows German.

1. [`bind`](../packages/rune-app/src/settings/preferences/mod.rs) checks the
   address, matching server identities and the new client's attestation.
   At the same address with `profile-b` in place of `profile-a`, the
   [document resets](../packages/rune-app/src/settings/preferences/document/mod.rs)
   and the unsent choice stays off the new server.
2. With the same verified server, the French write holds up
   [Config polling](../packages/rune-app/src/settings/preferences/document/runtime.rs).
   State can refresh independently. Once the write finishes, a fresh
   `GET /api/storage/config/ui` returns `fr`. The next patch sends `de`.

**If the save result is unknown**, compare
[`locale_display()` and `locale()`](../packages/rune-app/src/settings/preferences/appearance.rs).
In the [Retry fixture](../packages/rune-app/src/settings/preferences/tests/reconciliation.rs),
the patch for `he` and its confirmation read both return 503. A passive
refresh finds `en`. The selector keeps `he`, the saved value remains
`en` and the error stays visible. **Retry** reads again.
[`settle`](../packages/rune-app/src/settings/preferences/document/runtime/settle.rs)
clears the failed choice if it finds `he`, or queues another patch if it
finds `en`.

**On desktop close**, [`flush`](../packages/rune-app/src/settings/preferences/drain.rs)
shares the overall deadline and stall timeout across owners. In the
[close fixture](../packages/rune-app/src/settings/preferences/tests/flush.rs),
the language save and its confirmation read fail, yet State still saves
dark mode. Check each owner's snapshot: `flush()` returns `false` even
though the appearance change succeeded.

## Which update feed did Info actually check?

Start with the [server preference tests](../packages/rune-app/src/settings/preferences/tests/info.rs).
Two requests can fail with very different consequences:

- **Lost write response.** Choose Preview, then try Stable while Preview is
  pending. [Preferences](../packages/rune-app/src/settings/preferences/server.rs)
  accepts the first choice. The `PATCH /api/storage/config/server` response
  drops. A `GET` with `authoritative=1` returns `preview` and settles the write.
- **Failed read before writing.** Choose Preview during a server settings
  read that returns 503. The choice fails. Once it settles,
  [Info](../packages/rune-app/src/settings/info.rs) rereads `/api/meta` and
  finds `stable` with `serverVersion: "after-failure"`.

The [offer tests](../packages/rune-app/src/settings/info/update_tests.rs)
follow the next decision. After changing feeds, `feed_unconfirmed` hides
the previous Alpha offer until metadata names a recognized feed. Missing
metadata, `{}` and `nightly` all leave confirmation pending. Once Stable is
confirmed, a late Alpha check cannot supply the Stable result.

The [installer](../packages/rune-app/src/platform/updater/install.rs)
checks the feed again before downloading. If it reports `OfferChanged`
after an empty poll, [Info](../packages/rune-app/src/settings/info/updater.rs)
discards the offer and requests new metadata and a new check. See also
[the launcher's feed check](TAURI_UPDATER.md#the-feed-changes-before-a-download).

### Which computer does Info update?

The **Server** selector in Info follows the tab that opened Settings. The
[server controls](../packages/rune-app/src/settings/info/server_admin.rs)
show **Update CodeNomad** for a selected desktop advertising `desktop-update`,
including the host of a paired browser or phone. The computer's name and version
identify the destination. Its own native Updates card handles local installation.
An independent server advertises `serverSelfUpdate.supported` for **Update server**.

The [client](../crates/codenomad-client/src/settings/server_admin.rs) checks
`GET /api/desktop/update` and sends the displayed feed and version back to the
same connection. A changed offer starts another check. On restart, a missing
or partial receipt, or a relay timeout, Info reads the selected computer's
version without repeating the installation. `update_failed` from the target
reports the failure immediately.
See [desktop handoff](TAURI_UPDATER.md#updating-the-computer-selected-in-info).

### Did the server restart?

[Server controls](../packages/rune-app/src/settings/info/server_admin.rs)
use the selected server. Its [metadata](../packages/server-rs/src/meta.rs)
reports `serverSelfUpdate.supported` and `server-restart` separately.
`server-shutdown` announces `POST /api/host/shutdown` to every signed-in client;
Info shows **Stop server** only when the selected server reports it.
Any signed-in client (local caller, paired browser or paired server) can call
`POST /api/server/restart` and `GET`/`POST /api/server/update`
([path rules and their test](../packages/server-rs/src/auth_types/paths.rs)). When the
server cannot update itself (for example a desktop server, or an executable folder it cannot
write to), the `GET` answers `supported: false` with a `reason` and the `POST`
answers `409` with that reason as `code`.

Follow the [requests](../crates/codenomad-client/src/settings/server_admin.rs)
to the [server](../packages/server-rs/src/host/upgrade/api.rs):

1. `GET /api/server/update` checks availability. In the
   [loopback test](../packages/server-rs/src/host/upgrade/tests.rs),
   the check finds `1.3.0` and leaves the `1.2.1` installation intact.
2. `POST /api/server/update` runs the upgrade in a separate task that holds
   the update lock through a client disconnect. A successful upgrade replaces
   the binary and web files, then schedules a restart.
   `POST /api/server/restart` requests a restart on its own. Both return
   `409 update_in_progress` if the update lock is busy. A quick second restart
   request is harmless; a shutdown request (`POST /api/host/shutdown` or a
   termination signal) overrides a pending restart. The first signal finishes a
   clean stop; a second exits at once.
3. `restarting: true` acknowledges the request (if a shutdown won during
   `POST /api/server/update`, the response reports `restarting: false`).
   `POST /api/server/restart` answers `409 exe_unavailable` and keeps serving
   when the startup executable file is missing. Once accepted, the server
   schedules shutdown after 250 ms, drains listeners, and
   releases `runtime.json` and `server.lock` immediately before the replacement
   starts. Only a Windows desktop daemon under
   `server-login-launcher.exe --supervise` [exits with code 75](../packages/server-rs/src/main.rs):
   that launcher restarts it at once, outside its crash count, and a requested
   stop leaves it with code 0 even when a drain times out. Every other `serve`
   server [relaunches itself](../packages/server-rs/src/host/relaunch.rs):
   `exec` of the startup executable path on Unix, which keeps the PID for a
   shell, service manager or container, and a no-window spawn on Windows that
   waits for its predecessor. A self-update installs the new version at that
   same path. The exiting server writes its requested and bound ports to
   `restart-ports.json` in the data folder and deletes it if the relaunch fails.
   The next server reads and deletes that file at startup (a desktop daemon once
   it holds `server.lock`), ignores it after five minutes, and keeps a bound
   port when the requested one is unchanged.
   Servers with `CODENOMAD_NATIVE_PARENT=1` omit `server-restart`. Info waits
   three seconds after acknowledgement before requesting fresh metadata. The
   [read](../packages/rune-app/src/settings/info.rs) retries after 2, 4, 8 and then
   every 16 seconds while the computer is unavailable and Info stays open.
   After an installation the requested version ends the wait. While the host
   holds the update lock, `updateInProgress` in `/api/meta` resets the retry
   timer. If the idle host keeps answering with the old version for three
   minutes, Info offers a manual retry,
   since a window can cancel closing. Check
   the returned server version to confirm the upgrade, especially if the
   original response was lost.

### Which files survived a failed portable server update?

For `502 update_failed` from `POST /api/server/update`, check the server's
`upgrade` log for `Server update failed` and the paths following
`rollback incomplete`. The [handler](../packages/server-rs/src/host/upgrade/api.rs)
schedules a restart only on `Upgraded`. Inspect the executable and `public/`
separately before retrying.

The [portable installer](../packages/server-rs/src/host/upgrade/mod.rs)
records each successful rename and installs the executable last. Compare
three cases in the [rollback tests](../packages/server-rs/src/host/upgrade/tests.rs):

| Failure | Expected state |
|---|---|
| Incomplete archive | Validation precedes the swap. The current executable and any existing `.old` copy remain intact. |
| A broken `public/` link blocks installation of the new web files | Undo runs in reverse order. The original executable returns and the link stays. |
| A restore destination is occupied | The saved copy and the occupant both survive. Rollback still attempts the remaining paths and reports each failed move. Preserve those backups. |

For a [managed user service](../packages/server-rs/install/README.md#release-serial-and-key-rotation),
use its release rollback procedure. Never replace files in a managed release
directory in place.

## Recovering a Config Files draft

Why can a draft become dirty on reconnect when the text stays the same?
The [editor](../packages/rune-app/src/settings/config_files.rs) compares
the draft with `original`. It tracks unconfirmed saves separately by file ID.
Follow the `locale` values in the [editor fixture](../packages/rune-app/src/settings/config_files/tests.rs).
It uses a mock YAML file to exercise the editor.

| Step | `original` | Draft | Dirty | Save unconfirmed |
|---|---|---|---|---|
| Load the initial text | `after-drop` | `after-drop` | No | No |
| Both PUT and the follow-up GET return 500 | `after-drop` | `saved-before-reconnect` | Yes | Yes |
| Restore the earlier text in the editor | `after-drop` | `after-drop` | No | Yes |
| Reconnect and confirm the submitted bytes | `saved-before-reconnect` | `after-drop` | Yes | No |

[`save`](../packages/rune-app/src/settings/config_files/io.rs) keeps the
resolved path and the payload after restoring any CRLF line endings.
On the same verified server, [`Read::Verify`](../packages/rune-app/src/settings/config_files/poll.rs)
can advance `original` and the file version while preserving the current
draft. Confirmation requires the same path and an existing file whose
[`contentHash`](../crates/codenomad-client/src/settings/config_files.rs)
matches the submitted bytes. A readback missing the path or hash
leaves the save unconfirmed.

Before investigating a failed save, distinguish the HTTP response from the
worker's reply. Config Files and [Memory](AGENT_MEMORY.md#did-the-memory-change-survive-a-lost-reply)
keep the receiver [after an empty poll](PROMPT_DELIVERY.md#a-reply-arrives-between-polls).
Only `TryRecvError::Closed` means the worker ended with no result left.
A queued `Saved` result advances the baseline even when the editor is hidden.

Compare three failures in the same fixture:

- `dirty online`: a 409 leaves the external edit intact and blocks Save.
  Reloading a dirty draft requires confirmation.
- `elsewhere`: the readback has the right bytes at `/other/config.yaml`
  instead of `/tmp/config.yaml`. The editor flags a conflict and keeps the
  write unconfirmed until a later read matches both.
- `partial-failure`: the server reports `config_file_partial_write`.
  The editor keeps the full draft and warns about a possible partial write.
  The mock server retained only the `locale:` prefix and a space.

## When a SideCar disappears after Delete

The tool disappears from Settings, yet its tab stays open and further edits
are blocked. Start with the response to `DELETE /api/sidecars/{id}`. The
[REST client](../crates/codenomad-client/src/sidecars.rs) treats a `502` as
uncertain: the server may have applied the deletion. A definitive refusal,
such as a `403`, ends the attempt without a confirmation read.

### Follow the next three reads

In the [partial catalogue fixture](../packages/rune-app/src/settings/sidecars/tests/audit.rs),
`audit_prefs_sidecar_partial_read_cannot_confirm_delete_or_prune_tabs` deletes
`bad`, receives a `502`, then observes these responses on the same server:

| Response to `GET /api/sidecars` | What Settings can display | What the read settles |
|---|---|---|
| `docs` and `bad` with port `65536` | Only `docs`. `parse_sidecar` rejects the out-of-range port. | `catalog.complete` is false. The cache parks the read, `listed()` returns `None` and the deletion stays unconfirmed. |
| `docs` and `bad` with port `4000` | Both tools. | The complete list still contains `bad`. A delayed deletion could still commit, so `mutation_blocked()` stays true and the read emits no removal. |
| Only `docs`, with every row valid | Only `docs`, just as in the first read. | The complete list confirms absence. Settings releases the hold and queues `SidecarRemoved` for `bad` with the owning backend. |

Two checks explain why identical visible lists can yield different actions:

- **Completeness.** [`catalog`](../crates/codenomad-client/src/sidecars.rs)
  keeps valid rows from a mixed response. A nonempty array with every row
  invalid fails the read. An empty array is a complete inventory.
- **Ordering.** [`reconcile_uncertain`](../packages/rune-app/src/settings/sidecars/mutations.rs)
  waits for a fresh read on the matching server. It compares the successful
  load sequence with the requested sequence, then calls
  [`confirmed_event`](../packages/rune-app/src/settings/sidecars/mod.rs).
  After a failed read or a conflicting result, confirmation requires a later
  successful read. A connection or stream generation change restarts that check.

For the reverse race, follow `audit_prefs_sidecar_recreated_during_refresh_stays_listed`
in the same fixture. A removal and then an update arrive for `docs` during a
refresh. The [cache](../packages/rune-app/src/settings/sidecars/cache.rs) keeps
the last event per ID. When applying an update to the returned catalogue, it
keeps the listed row if its `updatedAt` is equal or newer. In this example
the recreated tool survives.

### Trace the preview and the tab separately

[Settings polling](../packages/rune-app/src/settings/poll.rs) hands confirmed
changes to the [shell](../packages/rune-app/src/shell/mod.rs). For the host,
[`on_sidecar_removed`](../packages/rune-app/src/preview/sidecar.rs) releases
the active preview only when both the client ID and SideCar ID match.

[`close_unlisted_sidecar_tabs`](../packages/rune-app/src/workspace/state/tabs/sidecar.rs)
waits until the window is free. For host tabs it uses
[`listed_sidecar_ids`](../packages/rune-app/src/settings/sidecar_host.rs),
which requires a successful current host list with no read pending. The
[restored-tab fixture](../packages/rune-app/src/workspace/state/tests/tabs/sidecar.rs)
keeps a tab before the first successful read and closes it after a complete
empty list. For saved-server tabs, `update_remote_sidecar` records removal
against the matching remote server and tool ID. A later matching update can
clear that flag before tab closure.
