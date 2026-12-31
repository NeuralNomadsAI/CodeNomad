# `cn.webview`

- Android and iOS views are not ported: `ui` gives no parent view there. Needs a host per system beside `native/mac.m`.
- WebKit (macOS, Linux) has no evaluation of free scripts, keyboard, file input or diagnostics, as in the Rust crate: they answer `UnsupportedPlatform`.
- On Linux the `ui` window must be on X11. `ui` prefers Wayland when `WAYLAND_DISPLAY` is set, and `create` then answers `UnsupportedPlatform`: the application must unset it before its first window to get pages on a Wayland session. Needs a way to choose the backend in `ui`.
- On Linux `ui` does not export its X11 window: the host finds it by process number, then by a title set for a moment when there are several.
- On Linux the page is a real child window: a `ui` menu cannot draw over it, so the application hides the page, or places it elsewhere, under an open menu. Windows and macOS draw menus above it.
- On Linux the keyboard goes to the page while the pointer is over it, as in the Rust crate: `ui` would read a real focus change as the window losing it.
- On Linux an animated visible page wakes the `ui` loop at each frame, because GTK runs on the window's thread.
- `has_script_dialog` and `place_script_dialog` (Linux) are not ported: nothing outside the Rust crate's example uses them. `needs_background_pump` is unnecessary, the host wakes the window itself.
- Blood refuses `-I/usr/lib64/...`: on Fedora, GLib's `glibconfig.h` is not found. Needs `pkg-config` in `Link`, or that folder allowed.
- The macOS host has only run through `trial/mac.m`: Blood has no Intel Mac build, and there is no Apple Silicon machine here.
