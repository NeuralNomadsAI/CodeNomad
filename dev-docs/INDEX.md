# Documentation Index

[README](../README.md): installation and usage.
[architecture](architecture.md): ownership and code locations.
[AGENTS.md](../AGENTS.md): global rules and binding area-document index.

## Where to start an investigation

- **A result arrived late or a retry looks unsafe:** [identify the decision and its owner](TRANSITIONS.md). Compare the failing order with its counterexample and follow the linked regression case.
- **A change crosses modules:** [trace the dependency and measure its cost](QUALITY.md). Keep [the decision that another maintainer would have to rediscover](QUALITY.md#what-belongs-in-a-guide).
- **A feature stops partway through:** start with the last observable result below, then follow the owning guide.

## From desktop launch to the first reply

Follow a local project with no conversation selected. If the flow stops,
start at the last result you can confirm.

| What you can see | What to trace next |
|---|---|
| A desktop window | [How the window reaches the CodeNomad backend](architecture.md#from-a-desktop-launch-to-a-connected-window) |
| A folder selected in the launcher | [How the directory becomes an open project](PROJECTS.md#opening-a-local-folder) |
| `POST /api/workspaces` reaches the backend | [How the backend acquires OpenCode after authorizing the folder](OPENCODE_RUNTIME_SETUP.md#opening-a-workspace) |
| A draft in the empty project | [How Send creates and binds a conversation](PROMPT_DELIVERY.md#first-send-in-a-project-without-a-selected-conversation) |
| A user message in the transcript | [How the client confirms delivery](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt) |
| An assistant reply in progress | [How live text joins saved history](STREAMING.md#follow-one-fragment) |

## Runtime and ownership

- [OpenCode compatibility](OPENCODE_COMPATIBILITY.md): qualification policy, consumed contracts and integration limits.
- [Runtime setup and recovery](OPENCODE_RUNTIME_SETUP.md): admission, installation, [an update that appears to have failed](OPENCODE_RUNTIME_SETUP.md#the-opencode-update-button-appeared-but-the-version-stayed-the-same) and [Reload OpenCode configuration missing over HTTPS](OPENCODE_RUNTIME_SETUP.md#reload-opencode-configuration-is-missing).
- [Worktree/session placement](WORKTREE_SESSION_PLACEMENT.md): follow the [composer selection](PROJECTS.md#moving-a-conversation-to-another-worktree), [family move and rollback](WORKTREE_SESSION_PLACEMENT.md#moving-a-split-family-across-worktrees) and [rebinding in another window](SESSION_RECOVERY.md#rebinding-after-a-worktree-move).
- What changes on the next send? Follow [client instructions](PROMPT_DELIVERY.md#client-session-instructions-before-dispatch), [an environment override in two sessions](SESSION_ENVIRONMENT.md#two-conversations-after-a-settings-change) and [a memory saved in another conversation](AGENT_MEMORY.md#two-conversations-after-a-save).
- [Session environment](SESSION_ENVIRONMENT.md): server-only execution-host snapshots, fresh profile reads at admission and fail-closed per-send synchronization.
- [Agent picker](RUNE.md#why-can-a-root-session-still-offer-explore): check why a root session offers Explore and which agent was saved if the model change failed.
- [Prompt delivery](PROMPT_DELIVERY.md): trace Send from the composer to OpenCode, distinguish local backpressure from the inbox and resolve conflicting delivery evidence.
- Prompt history: [recall a rejected prompt while keeping a new draft](PROMPT_DELIVERY.md#recalling-a-rejected-prompt) and [trace a delayed write to its project](SESSION_RECOVERY.md#which-project-receives-a-recalled-command).
- [Agent memory](AGENT_MEMORY.md): entry format, project identity, local Git transactions and recovery, authorized API/tool contracts, safe session instructions, Preferences review and cleanup sessions.
- [Direct channel](DIRECT_CHANNEL.md): canonical session-bound threads, idempotent round-trip delivery, typed client contract and `tools.codenomad.direct`.
- [Native Telegram bridge](TELEGRAM_BRIDGE.md): host-only Bot API adapter, one-time pairing codes, per-chat revocable principals and bidirectional Direct thread mirroring.
- [Native Discord bridge](DISCORD_BRIDGE.md): host-only Gateway/REST Bot adapter, one-time pairing codes, per-channel revocable principals and bidirectional Direct thread mirroring.
- [Native Slack bridge](SLACK_BRIDGE.md): host-only Socket Mode and Web API adapter, dual OS-protected credentials, one-time DM pairing, per-DM revocable principals and Slack-thread Direct mirroring.
- [Web Push](WEB_PUSH.md): principal-bound VAPID / `aes128gcm` push alerts, opaque route tokens, SSRF-hardened delivery and instant device revocation.
- [Session recovery](SESSION_RECOVERY.md): reconciling saved activity with native state and [restoring drafts and attachments across desktop windows](SESSION_RECOVERY.md#trace-a-desktop-draft-through-restart).
- [Cache refresh conventions](CACHE_REFRESH_CONVENTIONS.md): display snapshots, invalidation and authoritative mutation reads.

## History and pruning

- Switching conversations: trace [the sidebar click](UI_SHELL.md#selecting-a-session-from-the-sidebar), then compare [a cached return](CACHE_REFRESH_CONVENTIONS.md#returning-to-a-visited-conversation) with [a cold load](SESSION_HISTORY_NAVIGATION.md#cold-session-selection-and-fast-tail).
- After Send: [the conversation jumps back to an old message on reconnect](SESSION_HISTORY_NAVIGATION.md#where-does-the-reader-land-after-send).
- [Message actions](RUNE.md#choosing-a-message-action): follow a fork, undo, redo or removal of technical parts from a transcript row.
- Streaming text: [first words disappear or repeat](STREAMING.md#reconstruct-the-overlap), or [a long reply appears in bursts](STREAMING.md#a-long-reply-appears-in-bursts).
- Subagent results: trace [a live report into history](STREAMING.md#a-subagent-report-arrives-before-history) and [match it to a launch](RUNE.md#matching-a-report-to-a-subagent-launch) when the same child runs twice.
- [History queries](SESSION_HISTORY_QUERIES.md): bounded search, counts and cleanup queries.
- [History navigation](SESSION_HISTORY_NAVIGATION.md): anchor windows and [a restored timeline that scans every message again](SESSION_HISTORY_NAVIGATION.md#a-restored-timeline-scans-every-message-again).
- Scrolling: [earlier messages are missing at the top](SESSION_HISTORY_NAVIGATION.md#earlier-messages-are-missing-at-the-top) or [live text stalls after Latest](STREAMING.md#returning-to-latest-during-a-reply).
- [Text display bounds](TEXT_DISPLAY_BOUNDS.md): rendering windows for long text and tool output.
- Tool cards: [late card or command](STREAMING.md#the-tool-card-or-command-appears-late), [missing Shell output](TEXT_DISPLAY_BOUNDS.md#the-shell-card-shows-only-the-command) or [a timer that stops before the result arrives](STREAMING.md#the-tool-timer-stops-before-the-result-arrives). For a [command sent from the composer](PROMPT_DELIVERY.md#did-the-shell-command-run), trace the attempt ID.
- [Pruning RPC](SESSION_PRUNING_RPC.md): narrow native integration and packaging.
- [Pruning safety](SESSION_PRUNING_SAFETY.md): transactional authorization, identity and replay contracts.

## UI and extensions

- [Rune application](RUNE.md): code style, UI rules, crate ownership and module contracts for `codenomad-rune`.
- [Rune web and mobile](RUNE_WEB.md): shared-platform contract, WebAssembly browser bundle, browser capabilities and mobile qualification requirements.
- [Rune release workflow](RUNE_SWITCHOVER.md): development, preview and stable release branches and verification.
- [Application shell](UI_SHELL.md): panel toggles, drawers, tabs, session sidebar and native menus.
- [Command Palette](COMMAND_PALETTE.md): Settings navigation targets, bounded ranked search, effective shortcuts and explicit activation.
- Session sidebar: [why an archived parent stays visible](UI_SHELL.md#why-an-archived-parent-stays-visible) and [how older sessions load](CACHE_REFRESH_CONVENTIONS.md#loading-older-sidebar-sessions).
- Activity badges: [mark a session tree as read](UI_SHELL.md#marking-a-session-tree-as-read) and [check why a badge returned](SESSION_RECOVERY.md#display-acknowledgement).
- Hidden tabs: [a tab on another server stays busy or misses a completion alert](SESSION_RECOVERY.md#which-server-can-update-a-hidden-tab).
- Notifications: [verify a question or completion](architecture.md#checking-a-question-or-completion-before-notifying), [check delivery settings](SETTINGS.md#when-a-notification-waits-for-settings), [trace one alert across tabs and windows](SETTINGS.md#why-do-two-tabs-produce-one-system-notification) and [follow a click back to the conversation](architecture.md#following-a-notification-back-to-its-conversation).
- Background Shells: [which processes belong to the workspace](OPENCODE_COMPATIBILITY.md#background-shell-inventory) and [how to follow output and stop a process](UI_SHELL.md#following-a-background-shell).
- [Settings and Preferences](SETTINGS.md): settings rows, the Preferences window, Providers/Web search, Stats and notifications.
- Config Files: [locate the daemon's directory](OPENCODE_RUNTIME_SETUP.md#finding-the-config-files-directory), [check which file Save targets](architecture.md#saving-an-opencode-configuration-file) and [trace a draft that becomes dirty on reconnect](SETTINGS.md#recovering-a-config-files-draft).
- [Projects and tabs](PROJECTS.md): closing tabs, temporary workspaces, the new-instance launcher and Git-unavailable mode.
- A saved server restarted: [Retry fails but reopening the folder works](PROJECTS.md#retry-fails-but-reopening-the-folder-works).
- Closing a temporary project: follow [Keep or Discard](PROJECTS.md#temporary-projects), [which deletions succeeded](architecture.md#discarding-a-temporary-project) and [what happens to the draft](SESSION_RECOVERY.md#when-a-temporary-project-closes).
- [Public user help](USER_HELP.md): multilingual static site, stable anchors, local search, app entry points and Pages validation.
- [Files panel](FILES_PANEL.md): workspace editing, Git changes/history and preview lifecycle. Follow a save through the [editor check](FILES_PANEL.md#saving-a-source-file), [server write](architecture.md#conditional-file-write-path) and [draft recovery](RUNE.md#settling-a-file-save-after-put).
- Git commits: follow [bulk staging](CACHE_REFRESH_CONVENTIONS.md#a-bulk-git-action-spans-several-requests), [the commit controls](RUNE.md#staging-and-replacing-a-commit-in-changes), [subfolder checks](FILES_PANEL.md#committing-from-a-root-or-subfolder) and [branch replacement](architecture.md#git-commit-replacement-path).
- [Questions and permissions](NATIVE_INTERRUPTION_UX.md): [reply to a Form](NATIVE_INTERRUPTION_UX.md#replying-to-a-native-form), [review a patch](RUNE.md#reviewing-a-permission-patch) and [recover pending requests](SESSION_RECOVERY.md#pending-request-recovery-after-reconnect).
- [An empty request dock still blocks tab closure](NATIVE_INTERRUPTION_UX.md#the-dock-is-empty-but-the-active-tab-still-cannot-close): trace an unfinished answer or denial reason after signing in again.
- [Keyboard shortcuts](HOTKEYS.md): the shortcut catalog, recording and dispatch.
- [Provider accounts](PROVIDER_ACCOUNTS.md): native account selection, usage credentials and bounded quota/rotation policy.
- [Plugin controls](PLUGIN_CONTROLS.md): adding and removing plugin sources, explicit Global/Project activation, versions and native package check/update.
- [OpenCode integrations](OPENCODE_INTEGRATIONS.md): package recognition, catalog and RPC validation, installation, native host attachment, and [Rust HTTP tests with a mock daemon](../packages/server-rs/src/integrations/tests/mod.rs).
- [Panel extensions](PANEL_EXTENSIONS.md): distribution, trust, consent and sandbox/API boundaries.
- [Palette sources](PALETTE_SOURCES.md): color provenance and validation.

## Missions

- [Missions](MISSIONS.md): one-time Mission maps, native admission, Wayfinder/Debugging/Product delivery playbooks and validation.
- [Missions engine](MISSIONS_ENGINE.md): the Rust record of plans, passes and attempts, and how a stopped coordinator continues.
- [Mission launch criteria and documents](MISSIONS_RECURRING.md): launch criteria, the unified document foundation and the Wayfinder human decision mark.
- [Missions native contracts](MISSIONS_NATIVE_CONTRACTS.md): per-invocation graphs, private service shapes and event source readers.
- [Missions autonomy](MISSIONS_AUTONOMY.md): how the plugin runs Missions in the OpenCode service with the CodeNomad UI and backend closed.

## Desktop automation and validation

- [Desktop instrumentation and browser automation](BROWSER_AUTOMATION.md): trace [a live form across windows](BROWSER_AUTOMATION.md#preserving-a-live-form-across-windows), [a missing floating preview after restart](BROWSER_AUTOMATION.md#a-floating-preview-is-missing-after-restart), [an unexpected address on reopen](BROWSER_AUTOMATION.md#a-closed-preview-reopens-at-an-unexpected-address), [Web preview navigation after Back](RUNE_WEB.md#web-preview-iframe-navigation-after-back) and [Chromium fixture failures](TEST_CONVENTIONS.md#diagnosing-a-chromium-preview-failure).
- [Native fixtures](NATIVE_FIXTURES.md): isolated OpenCode daemons, the fake npm registry and the fake integration for `scripts/test-*-native.mjs`.
- [Device emulation](BROWSER_DEVICE_EMULATION.md): touch profiles and sizing contracts.
- [Desktop data profiles](DESKTOP_DATA_PROFILES.md): profile resolution, isolation and cleanup.
- [Desktop dictation](DESKTOP_SPEECH.md): device preference, native authority and driver contract.
- [Desktop updates](TAURI_UPDATER.md#rune): signed updates (`latest-rune.json` / minisign Ed25519), the update feed and Linux AppImage distribution.
- [Remote Control](REMOTE_CONTROL.md): OpenTunnel transport, pairing and device admission.
- [Rust backend user-service installation](../packages/server-rs/install/README.md): signed `codenomad-rs` releases, key rotation and unattended Linux/Windows services.
- [Test conventions](TEST_CONVENTIONS.md): reuse recorded methods and document new probes. Diagnose [an iOS run ending before simulator tests](TEST_CONVENTIONS.md#an-ios-run-ends-before-the-simulator-tests) or [a native job stopping during restoration](TEST_CONVENTIONS.md#a-native-job-stops-during-restoration).
- [Rune qualification commands](../scripts/rune/QUALIFICATION.md): headless native checks and latency benchmarks.
- [Rune web shell packaging](../scripts/rune/web-README.md): WebAssembly bundling, Brotli serving and browser/Android test harnesses.
- [Vendored crates](../vendor/README.md): vendored crate provenance, local patches, re-qualification, validation commands and override removal criteria.
- [Build guide](../BUILD.md): Rust, WebAssembly and Android packaging and platform build commands.
- [Code signing policy](../CODE_SIGNING.md): Windows SignPath signing in the release workflows, its configuration and approvals.
- [Contributing](../CONTRIBUTING.md): development and test workflows.
