# Rune in the Browser and on Mobile

## Shared contract

The client, state, and screens in `packages/rune-app` target desktop, `wasm32-unknown-unknown`, and Android (`aarch64-linux-android`). Requests and event streams are asynchronous (`crates/codenomad-client`). The browser client uses its origin and cookie store to reach the server; remote access preserves the CodeNomad HTTPS and pairing contracts.

`codenomad-rs serve --ui-dir <bundle>` (or `public/` beside the binary, `Contents/Resources/public` inside macOS `.app` bundles) serves the Rune WebAssembly bundle on its direct HTTPS listener and over the native OpenTunnel transport in `packages/server-rs/src/remote_control/` (`mod.rs`, `tunnel.rs`, `ingress.rs`, `lease.rs`). The OpenTunnel transport reuses the shared `default` profile (`$XDG_DATA_HOME/opentunnel` or `~/.local/share/opentunnel`) and forwards traffic to the local loopback HTTP ingress without the PROXY protocol. A paired device loads the HTML shell, WASM module, scripts, and fonts from the same origin as the API. The `/` entry guides devices without a session cookie through pairing. On the direct listener, the origin must be admissible and the certificate verified by the device.

Desktop capabilities stay isolated behind platform adapters (`packages/rune-app/src/platform/`). Selecting a server folder retains an explicit path on the web. Local process launch belongs to the desktop host. Multi-window, file, notification, and clipboard features report their available capabilities before presenting controls.

The pairing page embeds the generated theme and all ten message catalogues; the one-time pairing code is stripped from the URL fragment before the HTTPS exchange. When the event stream drops, the client probes authentication status. A `pairingRequired` response displays the pairing steps without discarding the open document or composer draft. Clicking verify or returning to the foreground rechecks status; HTTP confirmation reuses `retry_connection` to reload history for the same conversation.

The session list publishes the first page for the opened directory and continues loading through declared worktree cursors. Collection and results belong to the project tab; **Refresh** resumes an interrupted cursor without dropping acquired pages. Search queries the same folders independently of displayed pages; switching projects or changing the query cancels the active search.

After an SSE drop with unavailable history, the authenticated workspace inventory confirms whether the occurrence is absent. The browser revalidates server identity, opens the same folder in a new occurrence, and rebinds the exact native session while preserving the open document and composer draft and reloading history without replaying any action. The ordinary session catalogue reloads even while search remains open.

**Preferences → General** writes contrast to the connected server's preferences; **Auto** follows `prefers-contrast: more`. **Providers** reads the active project's catalogue even without an open conversation; stream loss clears data and cancels in-flight reads, and reconnection refreshes the same project. `packages/rune-app/fixtures/providers-web-fixture.mjs` exercises these flows in Chromium against a built WASM bundle.

**Stats** reads the OpenCode service cache and aggregate through the project's backend in the browser's time zone. Hiding the document cancels reads and pending requests; returning to the foreground revalidates. Activity counts stay readable in the accessibility mirror. `packages/rune-app/fixtures/providers-web-fixture.mjs <bundle> --stats` exercises Stats on a WASM bundle.

## Qualification risks

The pinned Rune revision is declared in the root [`Cargo.toml`](../Cargo.toml). The table below maps inspected Rune web mechanisms to the device/browser qualification required.

| Risk | Inspected Rune mechanism | Required qualification |
| --- | --- | --- |
| Mobile keyboard and IME | `crates/rune/src/platform/web/bridge.js` mounts a DOM `textarea` and listens to `input` and composition events | Android and iOS phones: focus, keyboard open/close, IME composition, autocorrect, dictation, draft and selection preservation |
| Accessibility | The same adapter constructs a DOM mirror with buttons and activation handlers in `syncA11y` | Screen-reader traversal, reading order, focus, roles, states, streaming announcements, and permission requests |
| Phone usable viewport | `platform/web/platform.js` observes `visualViewport` and safe areas; `platform/web.rs` exposes pointer traits | Portrait and landscape, open keyboard, browser bar, notch/cutout, zoom, and resize |
| Touch scrolling | Pointer adapters and DOM scroll containers | Reading during streaming, inertia, selection, jump-to-bottom, and anchor-preserving pagination on long histories |
| Load time and transfer size | WebAssembly target and asynchronous graphics initialization | Raw and compressed byte sizes per asset, throttled network, cold/warm start, first useful paint |
| Performance and power | Single-threaded web loop with demand-driven rendering | Physical phone: frame times, streaming responsiveness, memory, thermals, and battery drain over a representative session |
| Host capabilities | Rune web adapter and CodeNomad platform boundary | Capability flags, navigation, and actionable errors for unavailable desktop actions |

Each defect receives a minimal reproduction and attribution: CodeNomad fix when the contract belongs here, upstream Rune issue when reproducible in an isolated Rune scene. Emulated browser runs and physical-device measurements stay separate in qualification evidence.

CodeNomad project tabs assemble sibling select and close buttons whose roles and states appear in the web mirror. `tablist` grouping is tracked in [Rune issue 1344](https://github.com/anomalyco/rune/issues/1344) with a standalone reproduction. Full screen-reader traversal retains its own qualification.

In the web mirror, upstream Rune Kit `Menu` widgets omit the `menu` container, disabled entries, and disabled states on plain buttons; the native accessibility tree carries those roles and states, and CodeNomad's own shared action menus explicitly emit `role("menu")` (`crates/rune-theme-codenomad/src/action_menu.rs`). Upstream mirror parity is tracked in [Rune issue 118](https://github.com/anomalyco/rune/issues/118#issuecomment-7076114863). Keyboard interaction routes through the canvas and its active descendant while mirror buttons serve assistive activation.

## Reproducible verification

The packaged WebAssembly bundle is qualified against `codenomad-rs` and simulated OpenCode: cookie sign-in, two session pages, exact history, empty session and return, and `401` refusal without cookies. The bar reserves touch targets of at least `44 px` and scrolls only the tab strip horizontally. Mobile smoke verifies distinct hit rectangles at `320`, `390`, and `430 px`, center taps, IME input, resize, SSE-only messages, disconnect recovery, and draft preservation across revocation and re-pairing.

The `--web-keyboard-viewport` matrix exercises `320`, `360`, and `390` CSS px (short edge) in portrait and landscape touch-emulated contexts with active permission and question requests—verifying top-of-stack return, inner top-edge conversation anchoring (`<= 2 px`) across shrink/restore, continuous composer focus and draft retention, partial interruption inputs, unclipped canvas rendering of interruption and send buttons, and real pointer activation (model picker toggle, composer focus, permission deny `POST 200`, and question cancel `DELETE 200`). On the Android emulator, `interactive-widget=resizes-content` resizes the layout viewport when Gboard opens. Detailed harness commands and limits live in [`scripts/rune/web-README.md`](../scripts/rune/web-README.md).

Build and check for `wasm32-unknown-unknown` with an absolute `CARGO_TARGET_DIR`:

```powershell
rustup target add --toolchain 1.99.1 wasm32-unknown-unknown
cargo +1.99.1 build --locked --target wasm32-unknown-unknown -p codenomad-client -p rune-theme-codenomad
cargo +1.99.1 check --locked --target wasm32-unknown-unknown -p codenomad-rune-app
```

Production WebAssembly bundle (install locked Node.js dependencies first because `bundle-web.mjs` imports `sharp`; matches `.github/workflows/reusable-rune-release.yml`):

```powershell
npm ci --ignore-scripts --no-audit --no-fund
cargo +1.99.1 build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app
node scripts/rune/bundle-web.mjs --wasm "$env:CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm-dist/codenomad-rune.wasm" --brotli-only-wasm --out target/rune-web
```

`node scripts/rune/web-loopback-links.mjs <bundle>` verifies loopback conversation link behavior in mobile Chromium using the `transcript-loopback` scene from a bundle built and packaged with `test-support`.
