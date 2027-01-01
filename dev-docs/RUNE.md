# Rune application

`packages/rune-app` builds `codenomad-rune` for Windows, macOS, Linux, WebAssembly and iOS, and an Android library for the APK. `crates/codenomad-client` owns the shared HTTP, SSE and WebSocket API client for `codenomad-rs`.

## Detailed guides

| Topic | Guide |
| --- | --- |
| UI rules, scrollbars, shared controls and deletion dialog layout | [RUNE_UI.md](RUNE_UI.md) |
| Feature modules, transcript/composer internals and qualification notes | [RUNE_MODULES.md](RUNE_MODULES.md) |

## Code style

- Organize Rust by domain, with state and actions separate from views. Keep test probes in test-only modules, fixtures or separate targets.
- Use plain functions and data. Reuse Rune Kit, Rune, the standard library and existing CodeNomad code before adding abstractions. Prefer short code and explain non-obvious decisions; require a concrete second caller before abstracting a local pattern.
- Network, disk and user inputs need bounded validation and an actionable error state. Never `unwrap` or `expect` them.
- Fix a shared bug at its owning boundary. Use the smallest change that preserves the complete behavior.

## Tests

- Use `#[test]` and the standard Rust harness through the same entry points as callers; reuse fixtures. For data loss, admission, parsing or transactional bugs, start with a test that fails without the fix. Assert behavior such as keyboard focus or error recovery rather than implementation shape; rework brittle tests around the behavior.
- Inspect real rendered captures with the same data at applicable desktop and phone widths. Use structure assertions for semantic behavior such as role or focus, and captures for appearance.
- `packages/rune-app/fixtures/` contains integration harnesses; [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md) lists commands. Use isolated `trial-*` profiles and owned processes without modifying installed profiles, user sessions or the shared OpenCode daemon. Gate synthetic scenes and probes compiled into Rune behind `test-support`. The connected browser launcher fixture requires the default product bundle (`testSupport: false`). Keep execution evidence with CI or ignored output.
- For offscreen file reader qualification, build `codenomad-rune` with `--features test-support` and run it with `--gallery-reader --tree <tree.json> --snap <image.png>`. Set `RUNE_READER_CASE` to `source` (default), `tree`, `error` or a filename from `packages/rune-app/tests/fixtures/reader-content.json`; `RUNE_READER_LOCALE` selects a supported locale (default `en`).

## Platform

Shared code uses asynchronous reads and sends; isolate blocking desktop work and capabilities in `packages/rune-app/src/platform/`. Android and iOS share the touch shell and connect to a remote server. Android uses `--example android --features android` with the Kotlin/Gradle host (`scripts/rune/bundle-android.mjs`); iOS uses the native executable (`scripts/rune/bundle-ios.sh`). See [platform packaging](../BUILD.md) and [browser/mobile qualification](RUNE_WEB.md).

Windows setup (`crates/codenomad-rune-setup`) unpacks the embedded installation per user. `crates/codenomad-windows-install` registers the Start menu and Apps & features entries and handles `--uninstall`; only the registered installation owns those entries. The updater (`crates/codenomad-desktop-updater`) verifies the detached `latest-rune.json` signature and requires an artifact SHA-256 for stable desktop releases and every Android update. Desktop prereleases skip detached manifest verification and can omit the hash. Every staged artifact is verified with minisign, and any listed SHA-256 is checked. Supported desktop installations and release-signed Android builds can stage in-place updates. See [desktop updates](TAURI_UPDATER.md#rune).

`preview/mod.rs` selects WebView2, WKWebView, WebKitGTK or Android WebView via `crates/codenomad-desktop-webview`, or the sandboxed iframe on Web. Desktop `preview/native_browser_bridge/` handles agent browser actions. Desktop and Web also have element comment inspection. `panel_scripts/` uses `crates/codenomad-panel-script` for permission-scoped JavaScript/TypeScript panels. See [browser automation](BROWSER_AUTOMATION.md) and [panel extensions](PANEL_EXTENSIONS.md).

## Workspace and qualification

The root `Cargo.toml` pins Rune and the platform patches; `Cargo.lock` records resolved dependencies. Packaging scripts resolve Rune assets from locked Cargo metadata. Use [the qualification commands](../scripts/rune/QUALIFICATION.md) for native builds and [the web harness](../scripts/rune/web-README.md) for browser and Android runs. Keep physical-device focus, IME, accessibility and performance observations distinct from automated scenes.
