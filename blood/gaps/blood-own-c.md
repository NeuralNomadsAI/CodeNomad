# Blood's own C in our application

Of Blood (compiler, `std`, packages), only `ui` puts C files in `cn.desktop.main`. The compiler and `std` have none, and the C of the terminal and the network (`pkg/pty/pty.c`, 1,007 lines; `pkg/quic/quic_shim.c`, 3,095; `pkg/ui/terminal/kitty_transfer.c`, 845) is not linked. Outside `ui`, there is nothing of Blood's to replace.

Checked with the linker map of a Windows `--dev` build (`_LINK_=/MAP:<file>`, as Blood refuses `/MAP` in `ld_flags`) and the symbol table of a Linux build, 2 January; the C lists of the packages are the same on Blood 0.0.28 and `join-0.0.30`, from which the lines are counted.

## Windows

| File in `pkg/ui` | Lines | What it does | In Blood today |
| --- | --- | --- | --- |
| `win/shell_win.c` | 6,199 | Window, messages, keyboard, IME | Yes, see `ui-native.md` |
| `win/d3d12_win.c` | 5,110 | Graphics | Yes, see `ui-native.md` |
| `win/text_win.c` | 2,783 | Text | Yes, see `ui-native.md` |
| `win/uia_win.c` | 1,801 | Accessibility | Yes, see `ui-native.md` |
| `linux/wayland_stubs.c` | 16 | Two empty Wayland functions, for builds without the real ones | Not tried: the definitions must be left out on Linux |

## Linux

| File in `pkg/ui/linux` | Lines | What it does | In Blood today |
| --- | --- | --- | --- |
| `shell_linux.c` | 3,326 | Window host, which includes the two below | Not tried |
| `x11_linux.c` | 2,284 | X11 | Not tried |
| `wayland_linux.c` | 2,216 | Wayland | Not tried |
| `wgpu_linux.c` | 2,971 | Graphics through wgpu | Not tried |
| `text_linux.c` | 1,268 | Text: HarfBuzz, FreeType, Fontconfig | Not tried |
| `a11y_linux.c` | 269 | Accessibility over D-Bus | Not tried |
| `protocols_linux.c` and 7 protocol files | 26 + generated | Wayland protocol tables, generated from their XML | Not tried |
| `wayland_stubs.c` | 16 | As on Windows; empty here once compiled | Not tried |

## Order by gain

1. `ui` on Windows, 15,900 lines: `ui-native.md` has the steps.
2. `ui` on Linux, about 12,300 hand-written lines: no plan yet.
3. `wayland_stubs.c`: nothing to gain alone; it goes with the window.

## Not listed

Replaced elsewhere: SQLite, QuickJS and its bridge (`panels/native.c`), AWS-LC (prebuilt libraries), `webview`, `host`, `server`. The application's only other C is `app/platform/desktop/hwnd_win.c` (4 lines) and `hwnd_posix.c` (3), which hand over `ui`'s window handle and go with its window. macOS was not looked at.
