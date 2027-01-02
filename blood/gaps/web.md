# Gaps: the Web

A phone or a browser that opens the pairing link gets the Rust application (Rune compiled to wasm). What it takes for the Blood application to run there, on Blood 0.0.30.

## Verdict

Reachable with a Web host of our own in the fork (`ui.web`, branch `030/web-host`): the application's screens draw in the browser as in the Windows window, and on an emulated iPhone and Android phone they scroll and take typing. A first path to the server works on a desktop browser, through the Blood server's pairing link; most jobs are not run. Do not promise the Web before a real phone has tried it.

## What works

- `blood build <package> --cdylib --target wasm32-unknown-unknown`; `cn.app`'s `draw`, `update` and `arrange` build unchanged.
- Drawing (Canvas 2D tried, WebGPU not), text measured and wrapped by the browser, a conversation of 200 messages with code, buttons, single-line fields with native IME, mouse wheel, the Tab order.
- On an emulated iPhone (WebKit) and Android phone (Chromium): a finger scrolls with its glide, a hold is the right button, the composer takes the phone's keyboard with composition.
- Ready in about 1 s from localhost.

## Link

The application behind one export links for wasm32 with `--allow-undefined`, leaving 55 imports for the page to supply:

| Imports | What |
|---|---|
| 35 | C library: files, sockets, DNS, entropy |
| 13 | `ui`'s native host |
| 3 | QuickJS bridge |
| 3 | Collation |
| 1 | Clock |

Three things stand in the way:

- Blood (anomalyco/blood#3023): a function whose address is taken with `@c_symbol` is declared as data and `wasm-ld` refuses the mismatch: `cn_ws_resolve` (`ws/net.blood`) and `ui`'s relayout callback, reached by the desktop's window loop. A Web entry calls neither.
- A foreign function limited to `@target(os: "linux"/"macos")` and reachable from the entry is refused (`geteuid`, second launch). A Web entry does not reach the desktop's `open`.
- Only a program root provides layers: the wiring belongs in the exported function.

## The first path

A Web package (`cn.web`: the application, a loop on the browser's one thread, a `cn.client.Api` over synchronous requests, events from `EventSource`) runs the Blood application against the server that serves it: sessions listed, one opened, a message sent to the trial model, its answer streamed and stopped. Tried on the Rust server and on the Blood server through its pairing link, both with `--ui-dir`, on a desktop Chromium. The pairing page is the one of the built Rust interface (`remote-pair.html`).

- Blood cannot suspend on wasm32, so a request is synchronous and the screen waits for it. JSPI (Chrome 137, Firefox 153, Safari 27) would not.
- Only the jobs of that path run. A lasting job cannot: it would never give the thread back.
- `cn.app.speech.Calls.Host` in an exported function is refused (`worker_violation`, without naming the service): voice is a silent layer there. Probe such refusals with one export for each candidate in one build.
- `ui.web` drops a wake asked while it draws: the page defers it.

## Missing in Blood's Web host (`pkg/ui/web`)

- No pinch. A hardware keyboard's shortcuts are not checked.
- No fetch, event stream, storage or clipboard command: a page answers its own imports (`uiWebEnv`).
- No `ui.app.run`: no files, notifications.
- Images and icon meshes are not drawn. Static text cannot be selected. Only controls reach screen readers.
- The page, not `ui.web`, follows `visualViewport` and the safe areas around the phone's keyboard. Older browsers without `roundRect` are likely to fail to draw.
- One fixed-size surface.

## Missing in our code

- `cn.web` (`blood/web/`) is on branch `web-entry`, not in the workspace: its lock needs `ui.web`.
- The other areas' jobs, lasting jobs, storage, clipboard, files.
- A bundle of the build as the server takes one: pairing page, compressed files, manifest.

## Blood on wasm32

`std.perf.now_ns()` answers zero (the runtime stubs `clock_gettime`, and the name cannot be exported). The chat takes the frame's time there; panel scripts' timers do not yet.

What a browser lacks, by size (lines of the `cn.app` files that use it, out of 78,304; they overlap):

| What | Lines | The Rust application on the Web |
|---|---|---|
| Files | 17,203 | Server routes; browser storage for the app's state |
| Environment | 10,893 | Absent |
| Sockets, TLS | 7,335 | `fetch`, `EventSource` |
| Threads | 6,955 | One thread (`spawn_local`) |
| Clipboard | 6,389 | Clipboard API, paste events |
| Native web view | 5,604 | Sandboxed iframe |
| Processes | 4,987 | Absent: the server already runs |
| Sound, speech | 4,316 | Browser capture; server transcribes and speaks |
| Window, OS look, second launch | 3,019 | `Intl` for sorting; the rest not checked |
| Dialogs | 3,013 | Browser file picker; server lists folders |
| Updater | 2,409 | A release link |
| QuickJS panels | 2,321 | Rune's own script engine, inside the wasm |

## Size

| First load, Brotli | Bytes |
|---|---|
| Rust 2.2.0, whole application | 17.8 MB (wasm 17.2 MB) |
| Blood, `cn.web` on the application, `--release` | 4.5 MB (wasm 4.4 MB, 19.3 MB raw) |

Not a like-for-like comparison: the Blood build lacks images, fonts, diagrams, highlighting and most jobs.

## Order

2. Scrolling, long press and typing on a real iPhone and Android phone.
3. The rest by use: clipboard, images, attachments, keyboard and safe areas, notifications, audio.
4. Accessibility and selection of the transcript.

## Reproduce

Scripts in `R:\cn-blood\web-proof`: `build-app.ps1` (the application, in a scratch copy of `blood/` without its native sources and archives), `talk-shot.mjs` (the 200-message conversation, desktop and phone sizes), `probe.mjs` (the wheel), `phone\proof.mjs` and `phone\longpress.mjs` (fingers and typing, served by `phone\serve.mjs <host> <port>`). `build-web.ps1` and `web-try.ps1` (`cn.web` on a real server with the trial model). The imports are in `ld\imports.txt`.
