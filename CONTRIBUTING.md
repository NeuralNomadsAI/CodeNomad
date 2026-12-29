# Contributing to CodeNomad

Thank you for your interest in contributing! This guide covers local setup, code layout, validation commands, and the pull request workflow.

Everyone taking part in the project follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in public issues.

## Prerequisites

- **Rust `1.99.1`** (`rustup`) with `rustfmt` and `clippy`. Add the [target toolchains](BUILD.md#core-toolchain) for browser and mobile builds.
- **Platform build tools**: `nasm` on Windows (x64, for `codenomad-rs` / `aws-lc-sys`); Linux needs Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1, and `pkg-config` development packages (see [BUILD.md](BUILD.md#platform-dependencies)).
- **Pinned OpenCode Bun** from [`.opencode-bun`](.opencode-bun) (`scripts/setup-opencode-bun.sh` / `scripts/setup-opencode-bun.ps1`) for package installation (`bun.lock`), page automation scripts, helper scripts, and public help checks. No Node.js or npm installation is required.
- **Git** available in the backend's `PATH`.
- **OpenCode V2 CLI** (`opencode`) in your `PATH` or selected in CodeNomad settings; see [Requirements](README.md#requirements) for the minimum (`2.6.7`) and recommended (`2.7.0`) version. CodeNomad connects to one shared native V2 service for all workspace locations.

## Quick Start

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

Copy the built `codenomad-rs` from `packages/server-rs/target/debug/` into `target/debug/` beside `codenomad-rune`. Desktop autolaunch and the separate server command below use this same staged binary.

For desktop autolaunch, set `CLI_CONFIG` to the absolute path of `target/codenomad-dev-desktop` in this checkout before starting `target/debug/codenomad-rune` (`codenomad-rune.exe` on Windows). CodeNomad passes this config to its child server.

To run the server separately, set `CODENOMAD_SERVER_PASSWORD` to a development password and run `./target/debug/codenomad-rs serve --config ./target/codenomad-dev --https=false --http=true` from the repository root (use `codenomad-rs.exe` at that path on Windows). The separate config directory keeps the installed profile's Remote Control state out of the development server. Launch `target/debug/codenomad-rune` with `RUNE_BACKEND` set to the printed **Local Connection URL**, and sign in with that password.

## Finding Issues to Work On

Browse [open issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) and look for these labels:

| Label | Meaning |
|---|---|
| `ready-to-work` | Clear scope, ready for anyone to pick up |
| `good first issue` | Good for first-time contributors |
| `enhancement` | New feature requests |
| `bug` | Bug reports |

**Before starting:** comment on the issue so we can discuss approach and avoid duplicate work.

## Development Workflow

### 1. Fork and Branch

```bash
# Fork the repo on GitHub, then clone your fork
git clone https://github.com/YOUR_USERNAME/CodeNomad.git
cd CodeNomad

# Add the upstream remote
git remote add upstream https://github.com/NeuralNomadsAI/CodeNomad.git

# Create a branch from upstream/dev
git fetch upstream
git checkout -b fix/your-branch-name upstream/dev
```

### 2. Branch Naming

| Prefix | Use for |
|---|---|
| `fix/` | Bug fixes |
| `feat/` | New features |
| `docs/` | Documentation changes |
| `refactor/` | Code refactoring |
| `chore/` | Build, config, maintenance |

Examples: `fix/question-queue-ordering`, `feat/retry-tool-call`, `docs/contributing-guide`

### 3. Validate Your Changes

Run the checks that need no build and match the area you touched: see [Check a change without compiling](dev-docs/QUALITY.md#check-a-change-without-compiling). The person who merges decides whether to [compile the ready pull requests together once](dev-docs/QUALITY.md#compile-once-before-merging-when-it-is-worth-it). CI runs the tests. [Rune CI](.github/workflows/rune-native.yml) runs the matrix for outside-contributor PRs to `dev` or `main` that match its path filters, and on pushes to `dev`. Root documentation and `dev-docs/` changes alone fall outside those PR path filters.

For structural changes, run `bun run check:structure`. Add `--triangles` to list three-domain cycles in the app and server with one source file per dependency. The CI limit applies to reciprocal pairs; the three-domain report is informational. See [quality investigations](dev-docs/QUALITY.md) for scope and interpretation.

```bash
# Formatting
cargo +1.99.1 fmt --all -- --check
cargo +1.99.1 fmt --manifest-path packages/server-rs/Cargo.toml -- --check

# Public help (install locked packages with pinned OpenCode Bun first)
bun install --frozen-lockfile --ignore-scripts
bun run test:help

# Page automation scripts
bun run typecheck
```

These commands compile the project. CI runs them; use them locally to reproduce a failure.

```bash
# Lints and style policy
cargo +1.99.1 clippy --locked --workspace --all-targets --features codenomad-panel-script/preview -- -D clippy::correctness -D clippy::suspicious
cargo +1.99.1 clippy --locked --manifest-path packages/server-rs/Cargo.toml --bins -- -D clippy::correctness -D clippy::suspicious
cargo +1.99.1 run --locked -p rune-style-policy

# Rust workspace, WebAssembly target, and server tests
cargo +1.99.1 test --locked --workspace --no-fail-fast
cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 build --locked --target wasm32-unknown-unknown -p codenomad-rune-app --bin codenomad-rune
```

### 4. Commit

Write clear, conventional-style commit messages. Explain **why** the change exists, **what** users see, the approach, important edge cases, and the validation run.

```bash
git add .
git commit -m "fix(client): preserve question queue order when upserting duplicate requests

When a question arrives as a global entry and later resolves to a tool
part with a newer timestamp, the original enqueue time was lost, causing
the question to move behind newer entries and break interruption order."
```

### 5. Push and Create a PR

```bash
git push origin fix/your-branch-name
```

Then open a pull request on GitHub targeting `dev`.

**PR checklist:**
- [ ] Branch is based on latest `upstream/dev`
- [ ] One issue per PR (avoid mixing unrelated changes)
- [ ] Formatting and the other checks that need no build pass
- [ ] User-visible behavior changes update the help (see below)
- [ ] For a user or agent action, include a `Platforms:` line with [client coverage and any open gaps](dev-docs/QUALITY.md#platform-parity).
- [ ] PR description explains what changed, why, how it was verified, and links related issues

**User help and merged branches:**
- A PR that changes user-visible behavior (labels, controls, steps, defaults, limitations) updates the affected help pages in the same PR: English first, then the nine translations using each locale's UI labels ([dev-docs/USER_HELP.md](dev-docs/USER_HELP.md)). Help publishes from `main`. Before merging, resolve any non-blocking comment from `.github/workflows/help-update-reminder.yml` by updating the affected pages or confirming that no documented behavior changed.
- After a PR from a disposable branch merges, remove its local worktree and branch; GitHub auto-deletes eligible remote heads. Keep long-lived branches such as `dev`, `main` and `legacy`. Delete a disposable remote branch you created only once its PR is merged or closed for good, and ask before deleting branches created by others or by automation.

## Project Structure

| Package / Crate | Description |
|---|---|
| `packages/rune-app` | Rune client for desktop, WebAssembly browsers, Android and iOS |
| `packages/server-rs` | Rust server (`codenomad-rs`) — workspaces, OpenCode proxy and installer, Git, Missions, auth, TLS, OpenTunnel Remote Control, speech |
| `crates/codenomad-client` | Shared asynchronous HTTP/SSE/WebSocket protocol client (native and `wasm32-unknown-unknown`) |
| `crates/rune-theme-codenomad` | Design tokens, palettes, shared UI controls, Markdown/code/diff renderers, and message catalogues |
| `crates/codenomad-desktop-webview` | Embedded native child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView) |
| `crates/codenomad-windows-webview` | Windows WebView2 integration crate |
| `crates/codenomad-panel-script` | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`) |
| `crates/codenomad-desktop-updater` | Signed desktop and Android updater (`latest-rune.json` + minisign Ed25519) |
| `crates/codenomad-host-process` | Confined child-process management, second-launch coordination, and `codenomad-fixture-job` |
| `crates/codenomad-windows-notifications` | Profile-scoped Windows WinRT toast notifications |
| `crates/codenomad-windows-install` | Per-user Windows install registration, Start menu shortcut, and uninstall support |
| `crates/codenomad-rune-setup` | Windows per-user self-extracting installer (`codenomad-rune-setup.exe`) |
| `crates/rune-style-policy` | AST checker for style literals in `packages/rune-app/src/` |
| `crates/codenomad-missions` | Missions engine and playbooks |
| `docs/help` | Multilingual static user help (ten locales) |

### OpenCode V2 Boundaries

- The runtime CLI minimum (`2.6.7`) and qualification recommendation (`2.7.0`) live in [`packages/server-rs/src/opencode/admission.rs`](packages/server-rs/src/opencode/admission.rs) and [`packages/server-rs/src/opencode/update.rs`](packages/server-rs/src/opencode/update.rs). Unfamiliar newer or custom labels undergo authenticated `/openapi.json` contract inspection.
- Upgrade references: [OpenCode V2 changelog](https://opencode.ai/changelog) and [OpenCode V2 documentation](https://opencode.ai/v2/docs/).
- `packages/server-rs/src/opencode/` uses the host CLI's `service status`, `service start`, and `service get password` lifecycle to connect to one externally owned global daemon. Backend shutdown leaves the daemon running.
- On Windows, a WSL executable selection supports [Launch at startup](dev-docs/SETTINGS.md#agent-conventions) through a distro-specific `wsl.exe` command. Daemon acquisition and explicit service actions require a host executable.
- OpenCode owns the global daemon's standard state and database. When CodeNomad starts a missing daemon, it merges allowed `server.environmentVariables` from `config.yaml` and preserves backend `NODE_EXTRA_CA_CERTS` (`opencode/launch.rs`); on conversation prompt/command/shell sends, it applies allowed variables from the YAML `server.environmentVariables` map (`opencode/session_environment.rs`). `OPENCODE_DB` and `XDG_STATE_HOME` never reach the daemon or session environments.
- Closing a project tab detaches its UI immediately. The client requests deletion of the logical backend workspace record in the background on a best-effort basis (`DELETE /api/workspaces/:id`). Sessions continue running in OpenCode; CodeNomad never evicts native Locations. Whole-window close, quit, reload, and backend shutdown preserve restoration state.
- OpenCode session calls use `/workspaces/:id/instance/api/*`; CodeNomad control routes and multiplexed events use `/api/*` and `/api/events`.
- The proxy is method/path allowlisted (`packages/server-rs/src/opencode/allowlist.txt`), so new upstream endpoints require explicit allowlist review.
- Shell mode (`POST /api/session/:id/shell`) and prompt instructions remain separate from location-scoped background shells (`/api/shell*`) and interactive PTYs (`/api/pty*`).
- Native events are volatile. Reconnect handlers must refetch authoritative state instead of assuming missed events replay.
- Git mutations and ownership records for conversation permission modes are `codenomad-rs` responsibilities.
- Desktop profile identity resolves through `packages/rune-app/src/platform/data_profiles/selection.rs` (`choices.json`) and second-launch coordination through `platform/launch.rs` + `codenomad-host-process::LaunchCoordinator`. Profile-scoped `windows-v1.json` tracks window IDs, the active window ID, and restore metadata, while workspace snapshots and window frame/zoom are stored per window. OpenCode sessions and messages remain shared across profiles while tabs, drafts, and layout stay per window.
- Browser previews on the application-host path use an opaque sandbox. Saved-server SideCar previews on per-token `*.preview.localhost` hosts keep their isolated origins with `allow-same-origin`. Native desktop previews use `crates/codenomad-desktop-webview`; local SideCars are trusted tools (see [dev-docs/architecture.md](dev-docs/architecture.md)).

### Key Code Locations

| Path | Purpose |
|---|---|
| `packages/rune-app/src/chat/` | Transcript rendering, streaming deltas, attachments, session cache, authentication recovery |
| `packages/rune-app/src/composer/` | Prompt input, shell mode, attachments, recall, delivery, worktree/model/agent controls |
| `packages/rune-app/src/files/` & `git/` | Workspace file tree, source reader/editor, Git status/history/diffs |
| `packages/rune-app/src/missions/` | Missions directory, task map, activity, editors, and lifecycle controls |
| `packages/rune-app/src/preview/` | Session web previews, native desktop WebView bridge, and SideCar host |
| `packages/rune-app/src/panel_scripts/` | JavaScript/TypeScript right-panel extension host integration (native builds) |
| `packages/rune-app/src/settings/` | Preferences window (15 sections in full order: General, Chat, Keyboard shortcuts, Notifications, Voice, Remote Access, Servers, OpenCode, Providers, Missions, Stats, SideCars, Config Files, Advanced, Info). In inline Settings, Remote Access, Servers, OpenCode, Stats, and Config Files depend on backend readiness or capabilities. |
| `packages/rune-app/src/shell/` | Tabs, panels, command palette, notifications, Status panel, shortcuts, temporary workspaces |
| `packages/rune-app/src/timeline/` | Conversation timeline rail and full-history search |
| `packages/rune-app/src/platform/` | Desktop, WebAssembly and mobile adapters (host launch, profiles, titlebar, wake lock, notifications, updater) |
| `packages/server-rs/src/` | Axum/Tokio backend modules (`opencode/`, `git/`, `files/`, `missions/`, `remote_control/`, `auth/`, `speech/`, `sidecars/`, `previews/`, `worktrees/`, `search/`, `settings/`) |
| `crates/rune-theme-codenomad/assets/catalogues/` | UI messages (`en`, `de`, `es`, `fr`, `he`, `ja`, `ne`, `pt-BR`, `ru`, `tr`, `zh-Hans`) |

Read [AGENTS.md](AGENTS.md), [dev-docs/INDEX.md](dev-docs/INDEX.md), and [dev-docs/RUNE.md](dev-docs/RUNE.md) before changing code in a documented area.

### Styling and Theme Policy

- Design tokens, palettes and hotkeys live in `crates/rune-theme-codenomad/assets/` (`theme.json`, `palettes.json`, `hotkeys.json`) and are edited there.
- Keep style literals out of application code in `packages/rune-app`; `cargo +1.99.1 run --locked -p rune-style-policy` enforces this in CI.
- Build screens from `rune-kit` and shared components in `crates/rune-theme-codenomad` / `packages/rune-app/src/components/`.

### Internationalization (i18n)

- Never hardcode user-visible strings in Rust.
- Add new keys to `crates/rune-theme-codenomad/assets/catalogues/en.json` first, then the same key to every other locale file, keeping keys sorted. Keys also in `assets/rune-panel-messages.json` keep the same text there.
- Placeholders use `{name}` syntax (word characters only).

## Code Principles

- **KISS**: Keep modules narrowly scoped with plain functions and data.
- **DRY**: Reuse `rune-kit`, `rune-theme-codenomad`, and shared helpers before adding abstractions.
- **Single responsibility**: Organize `packages/rune-app/src/` and `packages/server-rs/src/` by domain.
- **Fail safely**: Avoid `unwrap`/`expect` on network, disk, or user input; surface actionable error states.

## Need Help?

- Check existing [issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) and [PRs](https://github.com/NeuralNomadsAI/CodeNomad/pulls)
- Ask in the issue you're working on
- Review [BUILD.md](BUILD.md), [dev-docs/RUNE.md](dev-docs/RUNE.md), and [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md)
