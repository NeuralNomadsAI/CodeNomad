# The C of `ui` on Windows, and how to replace it

Our application contains four C files of `pkg/ui/win`, 15,900 lines. Blood can do everything they do. Nothing here needs a change of the compiler or of `std`.

| File | Lines | What it does | Called by the system | COM |
| --- | --- | --- | --- | --- |
| `shell_win.c` | 6,158 | Windows, messages, keyboard, IME, title bar, displays, DirectComposition | The message procedure, the list of displays | 24 calls |
| `d3d12_win.c` | 5,110 | Graphics: device, pictures, images, glyph pages on the card, lost card, PNG | Its two threads | 128 calls |
| `text_win.c` | 2,769 | DirectWrite: fonts, shaping, glyph drawing, glyph pages in memory | 15 methods of two small objects | 93 calls |
| `uia_win.c` | 1,796 | The accessible tree read by Narrator and by our tests | 60 methods of 8 interfaces, on any thread | None |

`shaders.hlsl` stays: the card's language is not C. `desktop_win.c` (dialogs, files in the clipboard) is not in our application. The C tests (`smoke_*.c`, 6,900 lines) go with the file they test.

## Can Blood call the system directly?

- **Plain functions:** yes, with `extern service`. `ui.WindowHost` is one already and every program holds it, so Windows' functions are added to it and no program changes.
- **COM:** yes, in two ways, both tried here. The agents for WebView2 (`pkg/webview/com.blood`) and notifications (`host/win32.blood`) use the second in working features.

| A COM call | Cost | Condition |
| --- | --- | --- |
| C | 5.3 to 5.7 ns | |
| `@indirect`, on the address read in the object's table, as `pkg/jni` does | 5.3 to 5.9 ns | Every program must `provide` `std.Unsafe`, and a function called by the system can't use it |
| `DispCallFunc`, a function of Windows | 22 to 26 ns | None |

- **Callbacks, the message procedure included:** yes, `@c_fn`, and the system may use its own thread. Each name must be in `allow_callbacks` of every program that uses `ui`, so objects share their methods. `ui` already draws inside the message procedure from Blood (`blood_ui_live_relayout_cb`), when a window is resized.
- **Memory the card reads:** copied with `memcpy`, as C does.
- **State kept between two calls:** `std.hot`, behind a number.

## The risk in speed

- **Calls:** none. A thousand calls through `DispCallFunc` take 25 µs, out of the 16 ms of a picture. So `DispCallFunc` everywhere, and programs grant nothing.
- **Loops over what is drawn:** none for graphics. On 619 frames of a conversation of 2,000 messages, sorting and copying takes 19.1 µs a frame in Blood and 20.3 in C, with the same bytes sent to the card. `for x in xs` copies each item: `let x: view T = xs[i]` is what closes the gap. Text, which looks up every run in its cache, is still to measure.
- **Opening:** the first picture leaves 109 ms after the start. A `std.hot` table or a first arena made on the way would show there.

## The order

From the top down: the window calls graphics and accessibility, graphics calls text, and nothing calls back up. Blood then always calls the C that is left. The other order would need an exported function for each of the 59 calls between these files.

1. **Clipboard**: done, in `pkg/ui/win/clipboard.blood`. 57 lines of Blood for 115 of C, with opening and frames unchanged. Branches `ui-blood-clipboard` and, for 0.0.30, `030/clipboard-blood`.
2. **Window and messages** (the rest of `shell_win.c`): the largest, in one step: only 355 of its 6,158 lines do without the state of a window, and most of those are called by the rest.

4. **Text** (`text_win.c`).
5. **Accessibility** (`uia_win.c`): on no fast path, and on its own once the window is in Blood.

About one line of Blood replaces one of C: the notifications went from 360 lines, C and Blood together, to 254, and WebView2 from 764 of C to 910.

Each step is a branch of the fork, and keeps `ui`'s own tests: the 28 of `win_shell_tests.blood`, the pictures compared to the level, the opening (`tools/opening.ps1`) and the frames (`tools/heavy.ps1`). Tests that read the C source are written again in Blood, on a real window.

## What could stop it

- `@c_fn` callbacks are lost by `blood test` when nothing else reaches them (anomalyco/blood#12100).
- A new version of Blood can change these C files, and their changes are then carried over by hand. From 0.0.28 to 0.0.30: 19 lines of `shell_win.c`, none of the three others.
- macOS (`metal_mac.m`, `shell_mac.m`) and Linux keep their C. This page is for Windows.
