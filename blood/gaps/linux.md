# Linux

Tried on Ubuntu 24.04, GNOME, x86-64, on Wayland (through XWayland) and Xorg: sign in, open a project, prompt, answer, tool approval, close, reopen.

- Not tried: preview pages, the Settings and Direct windows, pasting a picture, speech, updates, KDE or wlroots, fractional scaling, ARM64.
- No AppImage or package. The dock shows a generic icon: `ui` can't set one (no `_NET_WM_ICON`; `WM_CLASS` is the executable's name), so it takes a desktop entry with a matching `StartupWMClass`.
- No screen reader: `ui` keeps AT-SPI off (`UI_LINUX_A11Y_ENABLED`).
- A second launch ends without bringing the first window forward (`cnh_window_raise` is Windows only).
- Programs the application opens itself (links, files) don't get `WAYLAND_DISPLAY`; its server does.
- Other limits: `app-platform.md` (menus; iOS, Android and Web code), `app-composer.md` (file drop), `host.md` (notifications, microphone, file dialog), `settings.md` (system theme and language), `state.md` (window place), `webview.md`.
