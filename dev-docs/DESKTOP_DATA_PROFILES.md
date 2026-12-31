# Desktop versions, update feeds and data profiles

Three independent notions:

| Notion | What it is | Who chooses it | What it affects |
|---|---|---|---|
| Installed version | The running build | The installer | Build code and resources. |
| Update feed | `stable`, `preview`, or `alpha` | Settings → Info → Updates (`server.updateFeed`) | Update offers. |
| Data profile | The desktop scope | Settings → General → Restore previous state (**Data profile**), or `CODENOMAD_PROFILE` | Windows, tabs, drafts, WebView storage, and single-instance coordination. The desktop server belongs to the configuration directory, so profiles sharing it share the server. |

OpenCode sessions and messages live in the shared OpenCode daemon and are the same in every profile. Server configuration (`CLI_CONFIG`, default `~/.config/codenomad/config.yaml`) is also independent of the profile; a non-default config file gets its own scope.

**Launch at startup** has one OS entry per configuration folder, shared by the profiles that use it; deleting a profile removes an entry only when its configuration folder goes with it ([runtime setup](OPENCODE_RUNTIME_SETUP.md#start-opencode-at-login)).

## Selecting a profile

Precedence, frozen by `packages/rune-app/src/platform/data_profiles.rs` (`active()`) and `packages/rune-app/src/platform/data_profiles/selection.rs` using `crates/codenomad-desktop-webview/src/storage.rs` before any profile path, singleton, backend or WebView storage is opened:

1. Valid restart handoff: `RUNE_AUTOMATION_PROFILE` (when `platform::automation::has_valid_relaunch_handoff()` holds) or `RUNE_RESTORE_PROFILE` (for a restore launch via `platform::storage::native::windows::Start::Restore`).
2. `CODENOMAD_PROFILE=<name>` — explicit profile (pinned).
3. `CODENOMAD_UPDATE_CHANNEL=<value>` — fallback alias, only when `CODENOMAD_PROFILE` is unset or blank (pinned).
4. Debug builds (`cfg!(debug_assertions)`) — the `dev` profile (pinned).
5. Release builds — the remembered choice in `profile-selection/choices.json`, then automatic detection (`packages/rune-app/src/platform/data_profiles/transition.rs`), then the default profile (`stable`, displayed as `default`).

**Restart in <name>** (`data_profiles::relaunch` / `finish_relaunch`) validates that no updater install or automation relaunch is pending, that the profile is not pinned, and that the remembered choice still matches the requested profile name; it spawns the current executable after saving the window so the new process resolves the remembered choice normally.

An [automation restart](BROWSER_AUTOMATION.md#desktop-instrumentation) keeps the configuration source for that launch. It passes the exact storage key via `RUNE_AUTOMATION_PROFILE` for an unpinned profile, and clears the handoff variable for a pinned profile so ordinary profile selection applies. The profile manager's next choice stays unchanged.

### `CODENOMAD_PROFILE` grammar

An empty `CODENOMAD_PROFILE`, or one containing only spaces, tabs, carriage returns, line feeds or form feeds, is treated as unset. Otherwise `parse_profile_name` trims those characters and lowercases ASCII letters, then requires 1–64 characters from `a-z`, `0-9`, `.`, `_`, `-`, starting with a letter or digit (`crates/codenomad-desktop-webview/src/storage.rs`). `default` and `stable` both resolve to the default profile key `stable` (displayed as `default`). An invalid nonblank value stops startup.

### Storage and read-only snapshot import

Rune stores its own desktop window state, file drafts and draft blobs under `<localData>/CodeNomad/rune/<scope>`. The unscoped `<localData>/CodeNomad/rune/default` requires both the default profile and the default configuration. The default profile with a custom configuration uses `stable-<hash>`. For `<localData>`, Windows uses an absolute `%LOCALAPPDATA%` or falls back to `~/AppData/Local`; macOS uses `~/Library/Application Support`; Linux uses an absolute `$XDG_DATA_HOME` or falls back to `~/.local/share` (`packages/rune-app/src/platform/data_profiles.rs`).

- `packages/rune-app/src/platform/storage/native.rs` (`Files`, `Store`) serializes window state, file drafts (`native/file_drafts.rs`), draft blobs (`native/draft_blobs.rs`) and restore policy (`native/profile_policy.rs`, `native/windows.rs`) in non-symlink directories using `state.lock`. The profile lock sits beside the profile directory as `<localData>/CodeNomad/rune/<scope>.profile.lock`, with `default` as the leaf for the default scope (`packages/rune-app/src/platform/data_profiles/presence.rs`).
- `packages/rune-app/src/platform/data_profiles/presence.rs` publishes a cleanup witness (`participant.<pid>.rune-storage-<nonce>.json`) in `~/.codenomad/client-state/v2/election` for the unscoped default, or `<appData>/CodeNomad/scopes/<scope>/client-state/election` for a scoped profile. It holds `<scope>.profile.lock` for the lifetime of the open profile.
- `packages/rune-app/src/workspace/tauri_import.rs` performs a bounded, read-only import of existing desktop client-state snapshots (v1, v2, and v3 envelopes; 32 MiB root limit, 1 MiB partition limit, 256 MiB graph limit, 4096 keys) into Rune's own `CodeNomad/rune/` store without joining any shared publication or election protocol. A desktop launch can import when restoration is enabled and both Rune's own snapshot and `tauri-import-blocked` are absent (`packages/rune-app/src/workspace/persistence.rs`, `packages/rune-app/src/platform/storage/native.rs`). Import verifies plain non-symlink parent directories and checks root-file stability across reads. The first present shared snapshot is authoritative: `restoreEnabled: false` in a shared v1 or v2 snapshot stops import without falling back to another snapshot. In v3, the flag excludes its window record; the importer prefers the active window when valid and restore-enabled, then the newest valid restore-enabled window. With the shared snapshots absent, a recognized app-specific v1 snapshot with `restoreEnabled: false` blocks the entire app-specific fallback. Profiles prefixed with `trial-` or `compare-` skip import.

Desktop scope layout (including files read for snapshot import):

- The default profile with the default config uses unscoped locations (`~/.codenomad/client-state/v2`, `<appData>/CodeNomad`, `<localData>/ai.neuralnomads.codenomad.client-v2`, and `<localData>/CodeNomad/rune/default`).
- Every other profile/config pair uses `<scope> = <key>-sha256(key + "\0" + configIdentity)[0..16]`: `<appData>/CodeNomad/scopes/<scope>`, `<localData>/ai.neuralnomads.codenomad.client-v2/scopes/<scope>`, and `<localData>/CodeNomad/rune/<scope>`. The default profile's key is `stable`, so folders such as `dev-<hash>` and `dev-v2-<hash>` are reached with `CODENOMAD_PROFILE=dev` / `dev-v2`.
- Remote desktop connections keep separate stores by profile, normalized configuration identity, canonical backend URL and connection mode (`platform/host/config.rs`). `RUNE_BACKEND` uses `remote-direct-<hash>` with its own window registry. Editing the address keeps that registry and selects `remote-via-<hash>` keyed by both the launch and destination URLs.
- Manual connections use `remote-<hash>` and the desktop profile's registry. The configuration-specific store takes precedence for each window. The default configuration can create the profile-and-URL directory; an existing directory of that form is reused only when the target window's `window-policy.json` generation matches the desktop registry, independently of the restore preference. Secondary windows keep this marker under `window-<id>`. Unattributed directories remain on disk, including those with only a self-contained registry.
- On Windows and Linux, embedded WebView storage gives previews (`browser/shared-v1`) and SideCars (`sidecars/shared-v1`, or `sidecars/direct-v1` at their own address) separate directories scoped to each `(profile, configIdentity)` pair. When WebKit's identified-store API is available on macOS, each store uses a 16-byte identifier derived from SHA-256 over length-prefixed `[domain, profile, configIdentity]` (`crates/codenomad-desktop-webview/src/storage.rs`). Without that API, previews share WebKit's default persistent store across profiles and SideCars use a nonpersistent store (`crates/codenomad-desktop-webview/src/apple_impl/support.rs`).
- A desktop backend launch receives `CODENOMAD_UPDATE_CHANNEL=<profile key>`, `CODENOMAD_PROFILE_CONFIG_IDENTITY=<config identity>` and the selected `CLI_CONFIG` (`packages/rune-app/src/platform/host/config.rs`). The backend verifies that configuration identity when deriving the desktop voice profile scope (`packages/server-rs/src/settings/profile.rs`, `packages/server-rs/src/speech/config.rs`). The daemon launch environment filters the profile selectors (`packages/server-rs/src/opencode/launch.rs`).

## Automatic choice

On a release build without `CODENOMAD_PROFILE`/alias and without a usable remembered choice, `packages/rune-app/src/platform/data_profiles/selection.rs` and `transition.rs` decide read-only without prompting, including when the build is unpackaged:

1. Checks the default profile and the `dev` and `dev-v2` scopes for the same config identity (32 MiB per root and 1 MiB per snapshot). A restore-enabled inline snapshot needs a workspace tab; a restore-enabled partitioned snapshot needs a valid session partition reference and at least one other partition key. For the unscoped default, the first present shared file under `~/.codenomad/client-state/` (`v2/client-state.json`, then `client-state.json`) takes precedence, including when restoration is disabled. Only when both are absent does detection check the app-specific snapshots using the import rules above.
2. None → default profile (`stable`). One → that profile. Several → the most recently modified client-state write (ties go to `stable`, then `dev`, then `dev-v2`).
3. Remembers the result in `<appData>/CodeNomad/profile-selection/choices.json`: Windows uses `%APPDATA%` or `~/AppData/Roaming` if unset, macOS uses `~/Library/Application Support`, and Linux uses `$XDG_CONFIG_HOME` or `~/.config` if unset. The file stores `{ "version": 1, "choices": { "<sha256(choice identity)>": "<profile name>" } }`. Names only, never paths; atomic write; at most 64 KiB and 256 entries.

A corrupt file or entry, or a confirmed-missing named profile folder, triggers fresh detection. Automatic selection preserves usable and temporarily unavailable remembered choices. If a symlink or junction target is temporarily unavailable, detection applies only to that launch. Newer-version files and files that cannot be read within the 64 KiB limit are left untouched. On Windows the choice key folds the config identity with Unicode lowercase; other platforms keep case-sensitive identities.

Writes to `choices.json` take `profile-selection/choices.lock` (exclusive create, stale takeover after 15 seconds). Remembering is best effort: if the selection folder, lock or `choices.json` cannot be written, the launch still opens the detected profile. Never move, copy, merge, rename or delete profile data during automatic selection.

## Profile manager

The **Restore previous state** card in Settings → General (`packages/rune-app/src/settings/data_profiles.rs` over `packages/rune-app/src/platform/data_profiles.rs`) shows a folded line naming the open profile on local desktop. Unfolded, it lists the open profile first, then other discovered profiles sorted by last use, with size, creation date and last use:

- Discovery inspects up to `MAX_SCOPE_ENTRIES = 512` entries per scope container before filtering by directory type and scope name. Size walks are read-only and skip symlinks and junctions. Each walk has its own `MAX_SIZE_ENTRIES = 20_000` entry and `MAX_SIZE_DEPTH = 32` depth limits. A capped walk marks `size_complete = false`; the discovery cap can omit profiles but leaves that flag unchanged.
- A radio chooses the profile the next launch opens (`choose_next_launch`) among selectable profiles of the current configuration. **New profile** validates the `CODENOMAD_PROFILE` grammar and saves it to `choices.json` only after creating or verifying a plain `scopes/<scope>` directory under the selection lock.
- While the remembered next-launch profile differs from the open profile, **Restart in <name>** requests a relaunch (`relaunch` / `finish_relaunch`). When `CODENOMAD_PROFILE`, its alias or a debug build (`cfg!(debug_assertions)`) pins the launch, selection controls are disabled while deletion of idle other profiles remains available.

### Deleting a profile

Every other non-active named scope (`scope:<scope>`) offers deletion when its status is `Available` (disabled when `InUse` or `Unknown`):

- **In-use probing (`dir_in_use`, `rune_scope_status`)** fails closed on unreadable directories or symlinks/junctions and checks: Rune's `<scope>/windows-live.lock`, `<scope>.profile.lock` and `<scope>.host.lock`; cross-host `client-state/election/` and `election/` owner/participant files (excluding Rune's own `rune-storage-*` witnesses, which are covered by `rune_scope_status`); lockfiles (`client-state.primary.lock`, `client-state.registration.lock`, `lockfile`, `SingletonLock`); running markers (`.codenomad.running.*`, `client-state.running.*`); nested WebView2 `EBWebView/lockfile` files (`developer-mode/local`, `local`, `browser/shared-v1`, `sidecars/shared-v1`, `sidecars/direct-v1`); and per-scope `ai.neuralnomads.codenomad.client.scope.s<hash>` directories.
- **Deletion (`delete_profile` / `delete_in_roots`)** accepts only a `scope:<scope>` ID validated against `parse_scope_dir_name` and distinct from the open scope. It acquires the exclusive `<scope>.windows.lock` gate ([Deleting a profile while another launch opens it](#deleting-a-profile-while-another-launch-opens-it)) and, before removing each candidate, rechecks `Available` status and verifies that the configured base, scope container and candidate are plain directories without symlinks or junctions:
  - `<appData>/CodeNomad`, `<appData>/CodeNomad/scopes`, `<appData>/CodeNomad/scopes/<scope>`.
  - `<localData>/ai.neuralnomads.codenomad.client-v2`, `<localData>/ai.neuralnomads.codenomad.client-v2/scopes`, `<localData>/ai.neuralnomads.codenomad.client-v2/scopes/<scope>`.
  - `<localData>/CodeNomad`, `<localData>/CodeNomad/rune`, and the recorded `<localData>/CodeNomad/rune/<scope>` (when `<scope>.host.lock` or `<scope>.profile.lock` exists).
- **Remembered choice cleanup** is best-effort after successful deletion ([`selection.rs`](../packages/rune-app/src/platform/data_profiles/selection.rs), `forget_scope`). Under `choices.lock`, it attempts to remove only the current configuration's choice in `profile-selection/choices.json`, when that choice names the deleted profile and its folder is confirmed missing. A lock or write failure leaves the choice saved.
- **macOS WebKit containers** are managed by macOS outside profile folders and remain untouched by folder deletion.

## Deleting a profile while another launch opens it

If Settings reports a profile in use before a window appears, follow the
[launch sequence](../packages/rune-app/src/main.rs). Two similarly named locks
protect different operations:

1. [`data_profiles::active`](../packages/rune-app/src/platform/data_profiles.rs) freezes the scope via [`Selection::resolve`](../packages/rune-app/src/platform/data_profiles/selection.rs) without locking it.
2. [`Window::open`](../packages/rune-app/src/platform/storage/native/windows.rs)
   takes a shared lock beside the profile (`<scope>.windows.lock`) through
   [`opening_window`](../packages/rune-app/src/platform/data_profiles/presence.rs).
   Inside the profile, `transaction` takes `<scope>/windows.lock` exclusively
   for the window registry. A successful open holds `window-<id>.lock`
   exclusively and `windows-live.lock` in shared mode. The two registration
   locks are released when `Window::open` returns.
3. [`presence::start`](../packages/rune-app/src/platform/data_profiles/presence.rs) takes shared `<scope>.profile.lock` and writes `participant.<pid>.rune-storage-<nonce>.json`.
4. The desktop server takes exclusive [`<data>/server.lock`](../packages/server-rs/src/host/daemon.rs) in the configuration directory and keeps it after the windows close.

[`delete_in_roots`](../packages/rune-app/src/platform/data_profiles/manage.rs) takes exclusive non-blocking `<scope>.windows.lock` (`presence::idle_windows(..., true)`, failing closed as `InUse`), checks `windows-live.lock`, and rechecks [`rune_lock_status`](../packages/rune-app/src/platform/data_profiles/inspect.rs) and `dir_in_use` before each removal.

The [attachment guard](../packages/rune-app/src/platform/host/lease.rs)
explicitly unlocks the deletion gate and successful presence probes before
closing their descriptors. On Unix a child process can still hold a duplicate
between fork and exec. The first-window test keeps that duplicate open while
the next launch acquires the gate.

Compare the [selection tests](../packages/rune-app/src/platform/data_profiles/selection/tests.rs),
[presence test](../packages/rune-app/src/platform/data_profiles/presence.rs)
and [backend lease test](../packages/rune-app/src/platform/host/tests/desktop_launch.rs):

- `diagnosis_boot_profile_open_before_presence_blocks_delete`: holding `.profile.lock` alone, or `windows-live.lock` via `Window::open`, sets `rune_scope_status` to `InUse`, keeps `workspace-file-drafts.json` and `scopes/<scope>`, and allows `Deleted` once `Window` drops.
- `diagnosis_boot_resolve_delete_excludes_first_window_before_registry_creation`: holding `.windows.lock` before `<scope>` exists makes `Window::open` return `Ok(None)` without creating `<scope>`, blocks concurrent deletion as `InUse`, then after release lets `Window::open` block deletion until `Window` drops.
- `deleted_and_invalid_choices_fall_back_without_opening_a_named_scope`: once `scopes/<scope>` is missing, `Selection::resolve` falls back to `stable`.
- `cleanup_witness_is_live_only_while_this_rune_profile_is_open` and `desktop_profile_lease_enforces_exclusivity_releases_on_drop_and_isolates_profiles`: dropping `Presence` unlinks the witness and frees `.profile.lock`; dropping `DesktopLease` frees `.host.lock`.

Check the gap between `active()` and `Window::open` separately. Selection
can already hold the resolved name when deletion finishes. A launch using
that name can still create the window directory on entry to `Window::open`.

After the other process exits, refresh the list in
[Settings](../packages/rune-app/src/settings/data_profiles.rs). Check
`Available` again before deleting. The OS releases locks on process exit;
`dir_in_use` ignores leftover `rune-storage-*` witnesses.

## Validation

- Rust unit tests in [`selection/tests.rs`](../packages/rune-app/src/platform/data_profiles/selection/tests.rs), [`data_profiles/tests.rs`](../packages/rune-app/src/platform/data_profiles/tests.rs), [`presence.rs`](../packages/rune-app/src/platform/data_profiles/presence.rs), [`desktop_launch.rs`](../packages/rune-app/src/platform/host/tests/desktop_launch.rs), [`tauri_import/tests.rs`](../packages/rune-app/src/workspace/tauri_import/tests.rs), [`storage/tests.rs`](../packages/rune-app/src/platform/storage/tests.rs), [`windows/tests.rs`](../packages/rune-app/src/platform/storage/native/windows/tests.rs), and [`storage.rs`](../crates/codenomad-desktop-webview/src/storage.rs).
- **Restart in <name>** and concurrent two-host deletion locks require manual checks on desktop hosts.
