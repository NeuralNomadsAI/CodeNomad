# Rune application

`packages/rune-app` builds `codenomad-rune` for Windows, macOS, Linux, WebAssembly and iOS, and an Android library for the APK. `crates/codenomad-client` owns the shared HTTP, SSE and WebSocket API client for `codenomad-rs`.

## Code style

- Organize Rust by domain, with state and actions separate from views. Keep test probes in test-only modules, fixtures or separate targets.
- Use plain functions and data. Reuse Rune Kit, Rune, the standard library and existing CodeNomad code before adding abstractions.
- Network, disk and user inputs need bounded validation and an actionable error state. Never `unwrap` or `expect` them.
- Fix a shared bug at its owning boundary. Use the smallest change that preserves the complete behavior.

## UI rules

1. Style values live in `crates/rune-theme-codenomad` (`assets/theme.json`, `assets/palettes.json`, `src/shell.rs`). `crates/rune-style-policy` checks application code for style literals.
2. Assemble public Rune Kit components or shared CodeNomad controls. Use the theme's Kit variants and builder options before `build(kit)`. A genuine variation belongs in the shared component.
3. Use `field_kit` for general text inputs and `code_kit` in `crates/rune-theme-codenomad/src/document_reader/editor.rs` for editable source. The latter uses `source_font` and source padding to match the read-only reader. Reading surfaces use the canvas role.
4. Localize accessible names, labels and descriptions in the ten catalogues. Expose role and state on interactive elements, keep disabled menu entries reachable where they carry explanations, and give confirmation dialogs an explicit initial focus.
5. Build icon-only controls with `crates/rune-theme-codenomad/src/icon_button.rs`. `Action`, `Toggle(active)` and `Danger` own their rollover treatment; geometry, RTL mirroring and hover-group reveal are independent options. Info actions open a pinned tip or the relevant help section on activation.

Shared dialogs and comboboxes supply localized close/search labels. Standalone select pickers support stepping while closed. Shared `tabs/scroll.rs` provides horizontal wheel/overlay scrolling and pointer drag reorder for project and right-panel tabs; dragged tabs follow the pointer and siblings make room. Preserve the project tab's close slot while close is blocked. Status-section reorder previews the insertion point.

Shared menu and window primitives live under `crates/rune-theme-codenomad/src/` (`action_menu.rs`, `layout.rs`, `output_window.rs`). Menu state lives outside a virtual row. Pointer-opened menus focus the group and keyboard openings focus the first or last item according to direction; closing restores focus only if the closing menu still owns it. Rune's keyboard focus and the web accessibility mirror are distinct paths; qualify both.

## Tests

- Use the standard Rust harness through the same entry points as callers. Cover data loss, admission, parsing, transactional state, and behavior a capture cannot show, such as accessible names or keyboard focus.
- Inspect real rendered captures for a visual change at the applicable desktop and phone widths. Structure assertions alone are insufficient for visual behavior.
- `packages/rune-app/fixtures/` contains integration harnesses; [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md) lists commands. Use isolated `trial-*` profiles and owned processes. Gate synthetic fixtures and probes behind `test-support`; keep execution evidence with CI or ignored output.

## Platform

Shared code uses asynchronous reads and sends; isolate blocking desktop work and capabilities in `packages/rune-app/src/platform/`. Android and iOS share the touch shell and connect to a remote server. Android uses `--example android --features android` with the Kotlin/Gradle host (`scripts/rune/bundle-android.mjs`); iOS uses the native executable (`scripts/rune/bundle-ios.sh`). See [platform packaging](../BUILD.md) and [browser/mobile qualification](RUNE_WEB.md).

Windows setup (`crates/codenomad-rune-setup`) unpacks the embedded installation per user. `crates/codenomad-windows-install` registers the Start menu and Apps & features entries and handles `--uninstall`; only the registered installation owns those entries. Desktop and Android release updates verify `latest-rune.json`, its minisign Ed25519 signature and artifact SHA-256 (`crates/codenomad-desktop-updater`). Supported desktop installations and release-signed Android builds can stage in-place updates. See [desktop updates](TAURI_UPDATER.md#rune).

`preview/mod.rs` selects WebView2, WKWebView, WebKitGTK or Android WebView via `crates/codenomad-desktop-webview`, or the sandboxed iframe on Web. Desktop `preview/native_browser_bridge.rs` handles agent browser actions. Desktop and Web also have element comment inspection. `panel_scripts/` uses `crates/codenomad-panel-script` for permission-scoped JavaScript/TypeScript panels. See [browser automation](BROWSER_AUTOMATION.md) and [panel extensions](PANEL_EXTENSIONS.md).

## Modules and qualification

Client paths below are relative to `packages/rune-app/src/`.

| Domain | Source and contract |
|---|---|
| Workspace, launcher and shell | `workspace/`, `launcher/`, `shell/`: owned project occurrences, tabs, drawers, session navigation, command palette, temporary workspaces and Status. See [projects](PROJECTS.md) and [shell](UI_SHELL.md). |
| Preferences | `settings/`: scoped owners, native window or inline mobile/web Settings; [sections and save contracts](SETTINGS.md). |
| Conversation and composer | `chat/`, `agent/`, `composer/`, `interruption/`: transcript, native sends, pending requests and recovery. See [interruption UX](NATIVE_INTERRUPTION_UX.md), [session recovery](SESSION_RECOVERY.md) and [display bounds](TEXT_DISPLAY_BOUNDS.md). |
| Timeline and full-history search | `timeline/`, `chat/reading/`, `workspace/outlines.rs`; [navigation](SESSION_HISTORY_NAVIGATION.md) and [queries](SESSION_HISTORY_QUERIES.md). |
| Files, Git and document reader | `files/`, `git/`, with shared reading controls in `crates/rune-theme-codenomad/src/document_reader.rs`; [Files panel](FILES_PANEL.md) and [worktree placement](WORKTREE_SESSION_PLACEMENT.md). |
| Missions | `missions/`, `settings/missions/`; [Missions](MISSIONS.md) and [launch criteria](MISSIONS_RECURRING.md). |
| Platform launch and data | `platform/boot.rs`, `platform/host/`, `platform/launch.rs`, `platform/window_restore.rs`; [desktop profiles](DESKTOP_DATA_PROFILES.md). |

### Projects and restoration

- Each project tab owns a logical backend occurrence and per-session drafts and readers. Launch and restore reattest the server and validate native session placement. The window retains selected project/session, layout and drafts. Open conversations and pending or uncertain actions keep their originating authority across tab changes.
- Desktop `platform/storage/native/windows.rs` stores the profile's `windows-v1.json`. The saved primary window opens first, secondary windows open by ID, and the last focused window requests activation. Ordinary secondary close removes that window; profile quit retains the open set. On Wayland a second launch forwards the compositor activation token through the authenticated launch channel.
- `workspace/persistence.rs` can import a saved desktop snapshot for the same profile and config when no current state exists. Import verifies referenced partitions, carries tabs, panel widths and bounded drafts, and revalidates placement; saved remote targets retain their backend identity and require their own sign-in. Clearing startup state prevents reimport. On web, departure can checkpoint and release owned occurrences via the keepalive path; BFCache preserves its live document and occurrences.
- `workspace/memory_budget.rs` tracks active and inactive transcript, rendered content, Files/Git, Mission, window caches and protected drafts. Its global ceilings are 256 MiB native and 96 MiB WebAssembly, with inactive history targets of 64 MiB and 48 MiB respectively. Under pressure it evicts inactive caches in deterministic LRU order while retaining protected live tabs and unsaved drafts.
- Temporary workspaces retain their identity and hourglass in saved and live tabs (`workspace/state/temporary.rs`, `shell/temporary/`). Closing an untouched one attempts an empty-only discard; Keep/Discard/Cancel and refusal recovery recheck the owned occurrence. Close and cleanup retain active, draft and unconfirmed sessions.

### Preferences and Status

Preferences distinguishes the host config/state from the captured project backend. Providers and Stats can use the project with no active conversation; Stats uses the service-wide aggregate and invalidates on terminal events without loading transcripts. Confirmed transcript filters, notifications, palettes and shortcut bindings publish through their owner. Dirty drafts and unconfirmed writes retain their own close and revalidation rules. See [Settings](SETTINGS.md) and [Stats restoration](CACHE_REFRESH_CONVENTIONS.md#stats-restoration-and-native-cost).

`shell/notifications/` routes screen bubbles, the 50 newest history notices and system delivery independently. System notices qualify events for bound root conversations and pending requests, deduplicate per server/conversation/event, respect permission and focus, and revalidate the destination on activation. A notification click is consumed once. Windows taskbar, macOS Dock, Linux LauncherEntry and the browser favicon project unread history. See [Settings](SETTINGS.md).

Status modules under `shell/` scope Permissions, Usage, MCP, Plugins, Goals, Automations and Background Shells to the mounted conversation, backend and admitted capabilities. Permission writes pause prompt admission until the family mode has been read again. Usage revalidates on relevant provider/model events and preserves the last reading across visible-section changes. MCP and Plugins load when demanded; mutations revalidate Location after stream loss or moves. Plugin catalog, package check/update and activation are separate from integration actions. See [Provider accounts](PROVIDER_ACCOUNTS.md), [Plugin controls](PLUGIN_CONTROLS.md) and [Shell](UI_SHELL.md).

### Files and Git

- File trees keep eight departed directory snapshots. Reads belong to the folder and occurrence, cancel on suspension, and coalesce workspace observations. Native ICU and browser Intl sort before publication, retaining input order on ties. The tree and central reader have independent visibility and read admission.
- File previews, Git diffs and Mission readers share the central region. A Files mode switch preserves the open reader and tree position. Confirmed session moves or checkout removal close placement-owned previews. Relative path copy uses the displayed row; local shell/open/reveal actions revalidate the host checkout. File actions and keyboard row controls live in `files/view/`.
- `files/document/` classifies strict UTF-8/BOM text and falls back to binary. Source wrap is window-wide and Web shares it through localStorage. Source selection and scroll restore per checkout/path using line and UTF-16 column, clamped to valid UTF-8 boundaries. Markdown `<details>` uses a keyboard disclosure; source and rendered scroll positions are retained independently.
- `files/document/editor/save.rs` rereads the file before a versioned save; conflict and uncertain results preserve the scoped draft. Explicit overwrite keeps the just-checked version. `files/document/store.rs` permits up to 32 saved drafts within 256 KiB. `workspace/persistence.rs` checkpoints them asynchronously on native hosts and uses sessionStorage on Web. The editor restores BOM and line-ending convention on write.
- `git/` owns status, commit history and staged/unstaged changes. Status/history use the shared secondary read slots and diff uses the preview slot. Mutations use the captured checkout and selection, including both paths for renames. Refresh index authority before dependent writes; retain the open reader while file observations coalesce.

### Missions

- `missions/directory/` and `missions/detail/` keep last-good project and Mission rows, load only visible demand, and reconcile order changes at the first page. Detail header and task windows publish at a consistent revision; activity and attention use bounded, independently verified coverage. Virtual rows resolve dependencies outside the viewport. `missions/task_seen/` retains up to 680 task versions per Mission within a 2 MiB shared store.
- Creation captures the native Location and followed-conversation selection. One-time lifecycle and deletion retain request identity, selected revision, exact receipt and cleanup ownership. Programmed launch setup reads existing calendars before replaying an uncertain save; pause/resume sequence lifecycle and calendar controls. See [Missions](MISSIONS.md) and [launch criteria](MISSIONS_RECURRING.md).
- `missions/reader.rs` owns overview, task and playbook targets. Hidden right-panel views can retain the open reader; inactive tabs and sign-in cancel its reads. The reader pages bounded UTF-16 content, verifies body digests, keeps the selected disclosure context and uses a 4 MiB/128-entry body cache. Links to unmounted tasks resolve by bounded lookup. Closing returns focus to the opening control or panel toggle.
- `missions/briefing.rs` checks admission, then rechecks the view, target and connection before sending the fixed request. An uncertain reply is reconciled by exact request identity before offering a separately confirmed request. Navigation opens only verified owned coordinator or specialist sessions.

### Transcript, history and media

- `chat/reader/` admits bounded history, fences late completions and reconciles with the native stream. Cold prefetch requires an agreeing server, native session, project, directory and undo boundary. Recent settled rows can paint provisionally under an attested placement; history remains authoritative for prompt receipts and attachments. A parked tab retains its observer but releases reader state and resumes around the top reading anchor or tail.
- `chat/reading/` and `timeline/` own bookmarks, directed edge paging and jump cancellation. **Hold long assistant replies** detaches following when the start of the active reply would scroll out and allows a return to the tail while it streams (`chat/reading/long_reply.rs`). The rail follows the first mounted message crossing the reading line. Outlines restore as bounded checked structure with per-open-session invalidation, and revalidate by checkpoint. Hover/keyboard previews use resident text or cancellable `outlinePreview` batches. The non-modal search separates literal and ranked broker reads, checks current filtering and placement on a jump, and can open the matching tool/reasoning content without changing saved filters.
- `chat/transcript.rs` and `chat/tools/` display ordered native text, reasoning and tool snapshots. Live deltas retain native identity and phase; bounded authoritative history repairs missing transitions. Filters preserve the visible message-relative reading anchor and keep pending input tools reachable. Token lines group relevant assistant steps and format counts in the active locale. Tool source, ANSI output, JSON, diffs and Mermaid use bounded presentation and preserve copyable native content. Native inbox entries at the live tail reconcile independently of history and retain an edit/recovery slot when an in-flight cancellation meets a changed draft.
- `chat/media.rs` and `chat/attachments.rs` keep image sources, filenames and owned download authority separate. Transcript image paths use matching completed-tool images in the owning conversation; unmatched paths fall back to their labels. Public HTTP images load without credentials or a referrer, and Web requires CORS for bytes. Passive raster decoding enforces format, byte and dimension bounds. Owned images can use [deferred references](architecture.md#deferred-transcript-media). Attachment enlargement is keyboard-operable and restores focus on close.
- Permission receipts are demand-loaded read-only annotations. The dock pages large patches in bounded UTF-16 slices and requires the final page or a confirmed copy before approval. The Rust relay rechecks the exact pending request and reviewed patch fingerprint. Native question replies, tool output and pending forms keep separate ownership.

### Composer and delivery

- The composer adapts to viewport room, reserving accessible chrome and keeping a focused field or caret reachable. When the conversation runs, the alternate follow-up action inverts the confirmed delivery preference. More actions also owns file selection, recall, jump and undoable clear.
- `composer/clipboard.rs`, `draft.rs` and `draft_storage.rs` scope picked, pasted and dropped attachments to the current draft. Native history must confirm `userFiles: "reference-v1"` before device attachment admission; lost restored parts require **Keep text only**. Native snapshots can retain up to 64 MiB of digest-bound device blobs; browser reload restores device attachments as missing. Long pastes use placeholders expanded within the wire budget; literal fallback bypasses mention interpretation.
- `composer/recall/` keeps up to 100 resolved inputs in instance storage owned by the backend and exact directory, including linked checkouts. Reads start on focus after the visible transcript installs. Draft edits retain priority across refused or lost sends; cached command attempts cannot be replayed automatically.
- `!` at the start of an empty composer enters session Shell mode and changes the field and Send action. Empty Backspace or the configured exit shortcut returns to normal. Shell expands pasted text inside the 128 KiB bound and submits the native attempt ID. Prompt, command and Shell paths preserve uncertain delivery until exact native evidence or an authoritative route settles it. Local sends waiting for admission can be cancelled without discarding the draft.

## Workspace and qualification

The root `Cargo.toml` pins Rune and the platform patches; `Cargo.lock` records resolved dependencies. Packaging scripts resolve Rune assets from locked Cargo metadata. Use [the qualification commands](../scripts/rune/QUALIFICATION.md) for native builds and [the web harness](../scripts/rune/web-README.md) for browser and Android runs. Keep physical-device focus, IME, accessibility and performance observations distinct from automated scenes.
