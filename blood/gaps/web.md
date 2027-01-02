# Gaps: the Web

A phone or a browser that opens the pairing link gets the Rust application (Rune compiled to wasm). What it takes for the Blood application to run there, on Blood 0.0.30.

## Verdict

Reachable with a Web host of our own in the fork (`ui.web`, branch `030/web-host`): the application's screens draw in the browser as in the Windows window. Touch, the multiline editor and a way to the server are missing. Do not promise the Web before they are proved on a real phone.

## What works

- `blood build <package> --cdylib --target wasm32-unknown-unknown`; `cn.app`'s `draw`, `update` and `arrange` build unchanged.
- Drawing (Canvas 2D tried, WebGPU not), text measured and wrapped by the browser, a conversation of 200 messages with code, buttons, single-line fields with native IME, mouse wheel, the Tab order.
- Ready in about 1 s from localhost.

## Does not compile

The whole application (`cn.app.main.open`) type-checks for wasm32 and fails at link, on two things:

- Blood: a function whose address is taken with `@c_symbol` is declared as data, and `wasm-ld` refuses the type mismatch (`ui`'s relayout callback, `cn.tls`'s pin check).
- 201 symbols nothing defines in a browser (counted over all linked objects, so some may be dead code):

| Symbols | What |
|---|---|
| 67 | AWS-LC (`cn.tls`) |
| 40 | `ui`'s native host |
| 32 | `cn.host`: window, second launch, notifications, sound, clipboard |
| 29 | C library: files, sockets, DNS |
| 26 | Web view |
| 7 | QuickJS bridge, clock, window handle |

## Missing in Blood's Web host (`pkg/ui/web`)

- No finger scrolling: a swipe scrolls the page. No long press, pinch, Ctrl shortcuts or arrows.
- A multiline editor (our composer) takes no text.
- No fetch, event stream, storage or clipboard command.
- No `ui.app.run`: no files, notifications.
- Images and icon meshes are not drawn. Static text cannot be selected. Only controls reach screen readers.
- No `visualViewport` or safe areas for the phone's keyboard. Older browsers without `roundRect` are likely to fail to draw.
- One fixed-size surface.

## Missing in our code

- The application's loop. Blood's wasm has one thread; `app/bus.blood` runs 8 workers and blocks on channels, and `cn.client` opens sockets. The Web needs its own bus and HTTP and event-stream adapter (fetch, `EventSource`, same origin, the device cookie).
- A Web entry beside `layer Desk`, serving the files.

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
| Blood, first screen only, `--dev` | 6.9 MB (25 MB raw) |
| Blood, a button, a field and a list, `--dev` | 0.71 MB (2.0 MB raw) |

The Blood figures are not a comparison yet: `--dev`, and no server work, transcript or settings in them.

## Order

2. Finger scrolling, long press and the multiline composer, on a real iPhone and Android phone.
3. The server: fetch and event stream behind `cn.client.Api`, a single-threaded bus, pairing.
4. The rest by use: clipboard, images, attachments, keyboard and safe areas, notifications, audio.
5. Accessibility and selection of the transcript.

## Reproduce

Scripts in `R:\cn-blood\web-proof`: `build-app.ps1` (the application, in a scratch copy of `blood/` without its native sources and archives), `talk-shot.mjs` (the 200-message conversation, desktop and phone sizes), `probe.mjs` (the wheel). The 201 symbols are in `ld\undefined.txt`.
