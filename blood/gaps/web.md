# Gaps: the Web

A phone or a browser that opens the pairing link gets the Rust application (Rune compiled to wasm). What it takes for the Blood application to run there, on Blood 0.0.30.

## Verdict

Reachable, not as Blood ships it. A page of ours and `cn.app`'s first screen run in headless Chromium from Blood's own Web host (`pkg/ui/web`), which is a preview host for a small view, not an application host. Most of what is missing is in that host, which we would own in the fork: text, touch, the multiline editor and a way to the server. Do not promise the Web before the first two steps below are proved on a real phone.

## What works

- `blood build <package> --cdylib --target wasm32-unknown-unknown`; `cn.app`'s `draw` and `update` build unchanged and import nothing.
- Drawing (WebGPU, else Canvas 2D; only Canvas 2D was tried), buttons, single-line fields with native IME, mouse wheel, a virtual list of 1,000 rows, the Tab order.
- The first screen: tabs, sidebar, header, right panels; ready in about 0.6 s from localhost.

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

- Text: layout counts 7 pt per character whatever the font, so titles are clipped and paragraphs do not wrap.
- No finger scrolling: a swipe scrolls the page. No long press, pinch, Ctrl shortcuts or arrows.
- A multiline editor (our composer) takes no text.
- The stock host refuses a module with imports: no fetch, event stream, storage or clipboard command, and no way to wake a frame when an answer arrives.
- No `ui.WindowHost`, no `ui.app.run`: no host text measurement, files, notifications.
- Images and triangle meshes are not drawn. Static text cannot be selected. Only controls reach screen readers.
- No `visualViewport` or safe areas for the phone's keyboard. Older browsers without `roundRect` are likely to fail to draw.
- One fixed-size surface; the app cannot give a virtual list its measured row heights.

## Missing in our code

- `cn.tls` declares AWS-LC archives, which refuses the whole wasm build: its native part has to be a package the Web build does not see.
- The application's loop. Blood's wasm has one thread; `app/bus.blood` runs 8 workers and blocks on channels, and `cn.client` opens sockets. The Web needs its own bus and HTTP and event-stream adapter (fetch, `EventSource`, same origin, the device cookie).
- `cn.richtext` measures through `ui.WindowHost` (field offsets and font metrics). It already draws without a window at half a size per character; the browser's `measureText` has to answer those two calls.
- A Web entry beside `layer Desk`, serving the files.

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

1. Web host of our own in the fork: imports, `measureText` for layout and `cn.richtext`, wrapping. Then the same screen with a sample conversation.
2. Finger scrolling and the multiline composer, on a real iPhone and Android phone.
3. The server: fetch and event stream behind `cn.client.Api`, a single-threaded bus, pairing.
4. The rest by use: clipboard, images, attachments, keyboard and safe areas, notifications, audio.
5. Accessibility and selection of the transcript.

## Reproduce

Scripts in `R:\cn-blood\web-proof`: `build.ps1` and `shot.mjs` (the page), `build-app.ps1` and `shot-app.mjs` (the application, in a scratch copy of `blood/` without its native sources and archives). The 201 symbols are in `ld\undefined.txt`.
