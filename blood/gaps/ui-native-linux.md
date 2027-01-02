# The C of `ui` on Linux, and how to replace it

`pkg/ui/linux` holds 13,400 lines of C, generated Wayland protocol code and C tests apart. No GTK: only the web view uses it. Nothing here needs a change of the compiler or of `std`.

| File | Lines | What it does | Libraries | Blood already has |
| --- | --- | --- | --- | --- |
| `shell_linux.c`, `.h` | 3,730 | The host both window systems share: events, poll, watched descriptors, timers, icons, headless | none | `window/core.blood` decodes its events |
| `x11_linux.c` | 2,290 | The application's window: keyboard 510 lines, window 410, clipboard 360, displays 230 | xcb, RandR, xkbcommon | Calls to xcb (`linux/drop.blood`) |
| `wayland_linux.c`, protocols | 2,220 | Same on Wayland, layer panels included: clipboard 710 lines | wayland-client, xkbcommon | Nothing |
| `wgpu_linux.c` | 2,970 | Renderer, glyph pages, headless pictures | wgpu-native (Vulkan) | The Windows renderer (`win/gpu.blood`, `render.blood`), the shared encoder (`gpu/`) |
| `text_linux.c`, `hb_linux.h`, `fc_linux.h` | 1,640 | Fonts, shaping, glyphs | HarfBuzz, FreeType, Fontconfig | `pkg/text/font` reads font files; no shaper |
| `a11y_linux.c` | 270 | AT-SPI, off by default (`UI_LINUX_A11Y_ENABLED = 0`) | D-Bus | Nothing |
| `ui_linux.h` | 290 | Declarations | | |

## Calling from Blood

Plain functions: `extern service`, added to `ui.WindowHost`. Callbacks (Wayland listeners, wgpu's adapter and device) are `@c_fn`, and each name must be in `allow_callbacks` of every program that uses `ui`. xcb needs none.

The C files share one struct (`LinuxShell`). A piece moves alone only if Blood can do it with what it holds: on X11, a connection of its own does; on Wayland, the clipboard and the drag need the host's seat and serial, so they go with the window.

## The order

| Step | C removed | Risk |
| --- | --- | --- |
| 1. X11 clipboard | 360 | Low: a connection of its own, no shared state, on the application's path. Proof: copy and paste with another program, large texts and pictures, time of a paste |
| 2. Renderer | 2,970 | Medium: long descriptors of wgpu; headless pictures compared to the level and frames timed show any error |
| 3. Text | 1,640 | Medium: same pictures required. After the renderer, which calls it, so that Blood calls C and not the reverse |
| 4. X11 window and shared host | 5,600 | High: one step, as on Windows |
| 5. Wayland | 2,220 | High, and the application does not use it |
| 6. AT-SPI | 270 | Written with the Linux screen reader (anomalyco/blood#173), not before |

Each step is a branch of the fork that keeps `ui`'s tests: the headless pictures, `linux_shell_tests.blood`, opening and frame times before and after.

## What could stop it

- `@c_fn` callbacks are lost by `blood test` when nothing else reaches them (anomalyco/blood#12100).
- A Blood program on Linux now links libxcb (`linux/drop.blood`), which the host's build already asks for.
