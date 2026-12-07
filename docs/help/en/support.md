# Bug reports and source builds

Use the repository for bug reports, current releases and contributions. The [troubleshooting guide](troubleshooting.md) covers safe recovery before you report an issue.

## Report a bug {#report-a-bug}

1. Open **Settings → Info → Diagnostics**.
2. Select **Report a bug** to open the GitHub issue form.
3. Review the prefilled version/client information. Add a minimal reproduction, expected behavior and actual result, then submit through GitHub.

The action prefills the CodeNomad and OpenCode versions (including the running OpenCode service when it differs from the installed one), your operating system, the client type (with the browser's user agent in a web browser) and the server's operating system. It does not prefill listener addresses, workspace paths, credentials or conversation text. Opening the form is not submitting an issue.

If you need more diagnostics, **Copy to clipboard** or **Download .txt** produces a separate report. That fuller report can contain local paths and network addresses: review and redact it before attaching it. A screenshot or log excerpt can still contain secrets even when the automatic diagnostic report excludes authentication secrets.

## Community and releases {#community}

| Resource | Use |
| --- | --- |
| [CodeNomad repository](https://github.com/NeuralNomadsAI/CodeNomad) | Source, project activity and documentation. |
| [Issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Search existing reports before opening a reproducible bug or feature request. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Review proposed changes or coordinate a contribution. |
| [Download page](download.md) | The latest stable desktop builds for your platform. |
| [Latest release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Stable download artifacts. |
| [All releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Published previews and release notes. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Project organization. |
| [MIT license](../../../LICENSE) | License terms. |

For issues with native OpenCode configuration rather than CodeNomad controls, consult [OpenCode's documentation](https://opencode.ai/v2/docs/) and [upstream releases](https://github.com/anomalyco/opencode/releases).

## Build from source {#build-from-source}

Use Rust `1.99.1` (`rustup`), Git, a compatible OpenCode CLI and the Node.js version pinned in `.node-version` (for bundling and help scripts). On x86_64 desktop hosts and Linux, install `nasm` for AVIF assembly; Linux also requires Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 and `pkg-config` development headers. Run the commands from a development checkout:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
npm ci --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

For the browser WebAssembly bundle, add the `wasm32-unknown-unknown` target (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), install the `wasm-bindgen-cli` version pinned in `Cargo.lock`, build with `--profile wasm-dist`, and package it with `node scripts/rune/bundle-web.mjs`. For Android, add `aarch64-linux-android`, configure the Android SDK/NDK, build the `android` library example with `--features android`, and package the APK with `node scripts/rune/bundle-android.mjs`.

Native packaging needs the appropriate target tools; prefer builds on the target OS.

### Build and validate {#build-and-validate}

| Command, from the repository root | Purpose |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Build the desktop client (`codenomad-rune`). |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Build the standalone Rust server (`codenomad-rs`). |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | Build the WebAssembly client for browser and mobile access. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Build the Android arm64 library (packaged with `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | Run the Rust client and shared crate tests. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Run the Rust server tests. |
| `cargo fmt --all -- --check` | Check Rust workspace formatting (`--manifest-path packages/server-rs/Cargo.toml` for the server). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Run Clippy correctness and suspicious-code lints. |
| `cargo run --locked -p rune-style-policy` | Verify theme token and style-policy compliance. |
| `npm run test:help` | Validate all public-help locales and links. |
| `npm run build:help` | Build the standalone public help into `dist/help`. |

The help build does not need a running CodeNomad or OpenCode service. See [BUILD.md](../../../BUILD.md) for packaging details and [CONTRIBUTING.md](../../../CONTRIBUTING.md) for scoped validation and PR conventions.

## Package map and contribution {#contribute}

| Package / crate | Responsibility |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Desktop, WebAssembly, Android and iOS clients, controls and platform adapters. |
| `packages/server-rs` (`codenomad-rs`) | Rust server: workspace/API/Git controls, OpenCode connection, auth, Remote Control, events and speech. |
| `crates/rune-theme-codenomad` | Theme tokens, shared UI components, Markdown/math rendering and ten-locale catalogues. |
| `crates/codenomad-*` | Client protocol (`codenomad-client`), PsychoScript panel-script runtime (`codenomad-panel-script`), desktop webviews, host process, updater, installers and notifications. |
| `crates/rune-style-policy` | Build-time theme and style-policy checker. |

1. Discuss the scope in the relevant issue before implementing overlapping work.
2. Branch from `dev` and keep the change focused.
3. Run the checks for the affected area, update user help alongside behavior, and target your PR at `dev`.

Public help sources live in `docs/help/<locale>/`. Preserve each English heading's explicit ID, level and order across translations; translated headings must not break deep links. The [help maintenance contract](../../../dev-docs/USER_HELP.md) describes strict completeness checks and the static publishing pipeline.
