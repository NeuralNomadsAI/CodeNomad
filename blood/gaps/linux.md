# Linux

Tried on Ubuntu 24.04, GNOME, x86-64, on Wayland (through XWayland) and Xorg: sign in, open a project, prompt, answer, tool approval, close, reopen.
The single program (`build-linux.sh`) in WSL, without a screen: the whole journey with a real OpenCode (`tools/linux-journey.mjs`) on X11, in a real GNOME 46 on Wayland (`--gnome`), from its AppImage and beside a real Rust server.

- Not tried: preview pages, the Direct window, pasting a picture, start at login from the AppImage (WSL has no login), speech, updates, KDE or wlroots, fractional scaling, ARM64.
- The AppImage (`tools/appimage.sh`) is not published. The dock shows a generic icon: `ui` can't set one (no `_NET_WM_ICON`; `WM_CLASS` is the executable's name), so it takes a desktop entry with a matching `StartupWMClass`, which an AppImage does not install.
- No screen reader: `ui` keeps AT-SPI off (`UI_LINUX_A11Y_ENABLED`).
- Once, for three minutes while the tests of `std` ran in the same distribution, each local server ended within seconds without a word or a crash report. Cause unknown, not seen again. Its error output goes nowhere (`spawn_detached`), so such an end leaves no trace.
- GNOME draws its light title bar over the dark application.
- OpenCode's service has one port for the whole computer: with a second account signed in, its OpenCode waits for the first one to end, and opening a folder fails after 20 seconds.
- Programs the application opens itself (links, files) don't get `WAYLAND_DISPLAY`; its server does.
- Other limits: `app-platform.md` (menus; iOS, Android and Web code), `app-composer.md` (file drop), `host.md` (microphone, file dialog), `settings.md` (system theme and language), `state.md` (window place), `webview.md`.
