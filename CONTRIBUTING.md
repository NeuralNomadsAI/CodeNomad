# Contributing to CodeNomad

Thank you for your interest in contributing! This guide covers local setup, code layout, validation commands, and the pull request workflow.

Everyone taking part in the project follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in public issues.

## Prerequisites

- **Rust `1.99.1`** (`rustup`) with `rustfmt`, `clippy`, and the `wasm32-unknown-unknown` target (plus `aarch64-linux-android` for Android builds).
- **Platform build tools**: `nasm` on x86_64 desktop and Linux; Linux also needs Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1, and `pkg-config` development packages (see [BUILD.md](BUILD.md#platform-dependencies)).
- **Node.js** from [`.node-version`](.node-version) and npm for generator scripts, bundling, bundled OpenCode plugin builds, and public help checks.
- **Git** available in the backend's `PATH`.
- **OpenCode V2 CLI** (`opencode`) in your `PATH` or selected in CodeNomad settings; see [Requirements](README.md#requirements) for minimum (`2.4.2`) and recommended (`2.4.3`) versions. CodeNomad connects to one shared native V2 service for all workspace locations.

## Quick Start

```bash
git clone --branch rust https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

`codenomad-rune` and `codenomad-rs` build into separate target directories (`target/debug/` and `packages/server-rs/target/debug/`), and the desktop client auto-launches only a sibling `codenomad-rs` binary. Copy `codenomad-rs` beside `codenomad-rune` to launch locally, or start `CODENOMAD_SERVER_PASSWORD="dev-password" codenomad-rs serve --https=false --http=true` separately, launch `codenomad-rune` with `RUNE_BACKEND=http://127.0.0.1:<port>`, and sign in with that password.

## Finding Issues to Work On

Browse [open issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) and look for these labels:

| Label | Meaning |
|---|---|
| `ready-to-work` | Clear scope, ready for anyone to pick up |
| `good-first-issue` | Good for first-time contributors |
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

# Create a branch from upstream/rust for Rune/server-rs work (or upstream/dev for dev-branch changes)
git fetch upstream
git checkout -b fix/your-branch-name upstream/rust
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

Run the checks matching the area you touched (the full matrix runs in [`.github/workflows/rune-native.yml`](.github/workflows/rune-native.yml)):

```bash
# Formatting, lints, and style policy
cargo +1.99.1 fmt --all -- --check
cargo +1.99.1 fmt --manifest-path packages/server-rs/Cargo.toml -- --check
cargo +1.99.1 clippy --locked --workspace --all-targets --features codenomad-panel-script/preview -- -D clippy::correctness -D clippy::suspicious
cargo +1.99.1 clippy --locked --manifest-path packages/server-rs/Cargo.toml --bins -- -D clippy::correctness -D clippy::suspicious
cargo +1.99.1 run --locked -p rune-style-policy

# Rust workspace, WebAssembly target, and server tests
cargo +1.99.1 test --locked --workspace --no-fail-fast
cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 build --locked --target wasm32-unknown-unknown -p codenomad-rune-app --bin codenomad-rune

# Generated design/i18n/hotkey sources and public help (install locked Node modules first)
npm ci --ignore-scripts --no-audit --no-fund
node scripts/rune/generate-theme.mjs --check
node scripts/rune/generate-palettes.mjs --check
node scripts/rune/generate-catalogues.mjs --check
node scripts/rune/generate-hotkeys.mjs --check
node scripts/rune/component-inventory.mjs --check
npm run test:help
```

### 4. Commit

Write clear, conventional-style commit messages. Explain **what** changed, **why**, important edge cases, and the validation run.

```bash
git add .
git commit -m "fix(client): preserve question queue order when upserting duplicate requests

When a question arrives as a global entry and later resolves to a tool
part with a newer timestamp, the original enqueue time was lost, causing
the question to move behind newer entries and break interruption order."
```

### 5. Push and Create a PR

```bash
git push origin your-branch-name
```

Then open a pull request on GitHub targeting `rust` for Rune / `codenomad-rs` work (or `dev` for `dev`-branch changes).

**PR checklist:**
- [ ] Branch is based on latest `upstream/rust` (or `upstream/dev` for `dev`-branch changes)
- [ ] One issue per PR (avoid mixing unrelated changes)
- [ ] Formatting, Clippy, style policy, and relevant tests pass
- [ ] User-visible behavior changes update `docs/help/` across all ten locales (see [dev-docs/USER_HELP.md](dev-docs/USER_HELP.md))
- [ ] PR description explains what changed, why, how it was verified, and links related issues

## Project Structure

| Package / Crate | Description |
|---|---|
| `packages/rune-app` | Native desktop (`codenomad-rune`), WebAssembly browser, and Android application |
| `packages/server-rs` | Rust server (`codenomad-rs`) — workspaces, OpenCode proxy and installer, Git, Missions, auth, TLS, OpenTunnel Remote Control, speech |
| `crates/codenomad-client` | Shared asynchronous HTTP/SSE/WebSocket protocol client (native and `wasm32-unknown-unknown`) |
| `crates/rune-theme-codenomad` | Generated design tokens, palettes, shared UI controls, Markdown/code/diff renderers, and ten-locale catalogues |
| `crates/codenomad-desktop-webview` | Embedded native child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView) |
| `crates/codenomad-windows-webview` | Windows WebView2 integration crate |
| `crates/codenomad-panel-script` | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`) |
| `crates/codenomad-desktop-updater` | Signed desktop and Android updater (`latest-rune.json` + minisign Ed25519) |
| `crates/codenomad-host-process` | Confined child-process management, wake locks, second-launch coordination, and `codenomad-fixture-job` |
| `crates/codenomad-windows-notifications` | Profile-scoped Windows WinRT toast notifications |
| `crates/codenomad-windows-install` | Per-user Windows install registration, Start menu shortcut, and uninstall support |
| `crates/codenomad-rune-setup` | Windows per-user self-extracting installer (`codenomad-rune-setup.exe`) |
| `crates/rune-style-policy` | AST checker rejecting style literals outside `crates/rune-theme-codenomad` |
| `packages/ui` & `packages/server` | Source CSS design tokens, ten-locale translation catalogues, and bundled OpenCode plugin sources |
| `docs/help` | Multilingual static user help (ten locales) |

### OpenCode V2 Boundaries

- The runtime CLI minimum (`2.4.2`) and qualification recommendation (`2.4.3`) live in [`packages/server-rs/src/opencode/admission.rs`](packages/server-rs/src/opencode/admission.rs) and [`packages/server-rs/src/opencode/update.rs`](packages/server-rs/src/opencode/update.rs) (mirrored in `packages/server/src/opencode/runtime-support.ts`). Unfamiliar newer or custom labels undergo authenticated `/openapi.json` contract inspection.
- Upgrade references: [OpenCode V2 changelog](https://opencode.ai/changelog) and [OpenCode V2 documentation](https://opencode.ai/v2/docs/).
- `packages/server-rs/src/opencode/` uses the selected host or WSL CLI's official `service status`, `service start`, and `service get password` lifecycle to connect to one externally owned global daemon. CodeNomad owns no private daemon port, database, registration, or PID and leaves the daemon running on backend shutdown.
- WSL requires Windows localhost forwarding and runs the Linux CLI lifecycle inside the distribution; never inspect or signal Linux PIDs from Windows.
- OpenCode owns the global daemon's standard state and database. When CodeNomad starts a missing daemon, it merges allowed `server.environmentVariables` from `config.yaml` and preserves backend `NODE_EXTRA_CA_CERTS` (`opencode/launch.rs`); on conversation prompt/command/shell sends, it applies allowed variables from the YAML `server.environmentVariables` map (`opencode/session_environment.rs`). `OPENCODE_DB` and `XDG_STATE_HOME` never reach the daemon or session environments.
- Closing a project tab immediately detaches its UI and deletes that tab's logical backend workspace record (`DELETE /api/workspaces/:id`). Sessions continue running in OpenCode; CodeNomad never evicts native Locations. Whole-window close, quit, reload, and backend shutdown preserve restoration state.
- OpenCode session calls use `/workspaces/:id/instance/api/*`; CodeNomad control routes and multiplexed events use `/api/*` and `/api/events`.
- The proxy is method/path allowlisted (`packages/server-rs/src/opencode/allowlist.txt`), so new upstream endpoints require explicit allowlist review.
- Shell mode (`POST /api/session/:id/shell`) and prompt instructions remain separate from location-scoped background shells (`/api/shell*`) and interactive PTYs (`/api/pty*`).
- Native events are volatile. Reconnect handlers must refetch authoritative state instead of assuming missed events replay.
- Git mutations and ownership records for conversation permission modes are `codenomad-rs` responsibilities.
- Desktop profile identity resolves through `packages/rune-app/src/platform/data_profiles/selection.rs` (`choices.json`) and second-launch coordination through `platform/launch.rs` + `codenomad-host-process::LaunchCoordinator`. Profile-scoped `windows-v1.json` tracks window IDs, the active window ID, and restore metadata, while workspace snapshots and window frame/zoom are stored per window. OpenCode sessions and messages remain shared across profiles while tabs, drafts, and layout stay per window.
- Browser preview iframes are sandboxed without same-origin access. Native desktop previews use `crates/codenomad-desktop-webview`, and SideCars run as trusted local extensions (see [dev-docs/architecture.md](dev-docs/architecture.md)).

### Key Code Locations

| Path | Purpose |
|---|---|
| `packages/rune-app/src/chat/` | Transcript rendering, streaming deltas, attachments, session cache, authentication recovery |
| `packages/rune-app/src/composer/` | Prompt input, shell mode, attachments, recall, delivery, worktree/model/agent controls |
| `packages/rune-app/src/files/` & `git/` | Workspace file tree, source reader/editor, Git status/history/diffs |
| `packages/rune-app/src/missions/` | Missions directory, task map, activity, editors, and lifecycle controls |
| `packages/rune-app/src/preview/` | Session web previews, native desktop WebView bridge, and SideCar host |
| `packages/rune-app/src/panel_scripts/` | JavaScript/TypeScript right-panel extension host integration (native builds) |
| `packages/rune-app/src/settings/` | Preferences window (15 sections in full order: General, Chat, Keyboard shortcuts, Notifications, Voice, Remote Access, Servers, OpenCode, Providers, Missions, Stats, SideCars, Config Files, Advanced, Info; Servers, Stats, and Config Files are conditional on backend support) |
| `packages/rune-app/src/shell/` | Tabs, panels, command palette, notifications, Status panel, shortcuts, temporary workspaces |
| `packages/rune-app/src/timeline/` | Conversation timeline rail and full-history search |
| `packages/rune-app/src/platform/` | Native desktop, WebAssembly, and Android adapters (host launch, profiles, titlebar, wake lock, notifications, updater) |
| `packages/server-rs/src/` | Axum/Tokio backend modules (`opencode/`, `git/`, `files/`, `missions/`, `remote_control/`, `auth/`, `speech/`, `sidecars/`, `previews/`, `worktrees/`, `search/`, `settings/`) |
| `packages/ui/src/lib/i18n/messages/` | Ten-locale message catalogues (`en`, `de`, `es`, `fr`, `he`, `ja`, `ne`, `ru`, `tr`, `zh-Hans`) |

Read [AGENTS.md](AGENTS.md), [dev-docs/INDEX.md](dev-docs/INDEX.md), and [dev-docs/RUNE.md](dev-docs/RUNE.md) before changing code in a documented area.

### Styling and Theme Policy

- Source tokens live in `packages/ui/src/styles/tokens.css` and are generated into `crates/rune-theme-codenomad` via `node scripts/rune/generate-theme.mjs` and `generate-palettes.mjs`.
- Keep style literals out of application code in `packages/rune-app`; `cargo +1.99.1 run --locked -p rune-style-policy` enforces this in CI.
- Build screens from `rune-kit` and shared components in `crates/rune-theme-codenomad` / `packages/rune-app/src/components/`.

### Internationalization (i18n)

- Never hardcode user-visible strings in Rust.
- Add new keys to `packages/ui/src/lib/i18n/messages/en/<part>.ts` first, add the same key to all nine other locales, and regenerate the Rust catalogues with `node scripts/rune/generate-catalogues.mjs`.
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
