# Android

**Not yet.** `cn.app` runs on Android (Blood 0.0.28, Android 15 emulator, arm64 translated on x86_64): it paired with an
isolated server over HTTPS and reconnected from the stored pairing; over a password sign-in it opened a project, read a
conversation, typed `é`, sent and showed the reply. It cannot replace the Android application. No real phone was used.

The proof is `android/probe`, not a product and not a workspace member: `build.ps1`, then `apk.ps1`.

## What Blood gives, from its sources

- **APK**: `blood build <entry> --emit cdylib --target android-arm64` with an NDK (Windows, Linux or macOS host). Blood
  stops at the `.so`: Java, manifest, packing and signing are ours. The build from Ubuntu was not tried.
- **Minimum version**: Android 9 (API 28).
- **Processors**: `android-arm64` only.
- **Keyboard and accents**: `BloodView` opens the system keyboard over `ui.android.Editor` fields only; plain
  `NativeActivity` has none.
- **Touch scrolling**: the window routes touches; the conversation scrolled in the emulator.
- **Notifications**: none in `pkg/ui` Android.
- **Background**: no service; the application draws nothing and receives no wake-up from its threads.
- **Web views**: none.
- **TalkBack**: `BloodAccessibility.java` publishes the tree `Surface` projects. Not tried: the probe publishes none.

## Measured

| | |
|---|---|
| APK (`cn.app`) | 10.5 MB, library 20 MB |
| APK (smallest window) | 0.6 MB |
| Start, cold, until the application's screen | 1 to 2 s |
| Memory on the connection screen (PSS) | 108 MB |
| CPU on the connection screen | 11 % of a core; 0 % in the background |

## What does not build unchanged

- `blood build` of `cn.app` fails at link (`cw_call`, `cw_engine`, `cw_listen`): Android links only each package's
  `ffi.common`.
- All the Blood code compiles for `android-arm64`. 81 native functions have nothing behind them: 49 `blood_ui_*` (the host
  has 11 of 60), 31 `cw_*` (`cn.webview`) and `cnh_collate` (`ucol_*` needs API 33).
- Nothing outside `android/probe` changed: Windows and Linux build as before.

## What the probe stands in for

- `native/missing.c`: the 81 functions answer 0.
- Keyboard: `cn.app` draws its own fields, so the probe replays what the native editor holds as keys. No composing,
  selection or paste; text already in a field cannot be erased; the keyboard opens on any focused node.
- Workers cannot wake the view: it draws every frame.
- `native/translated.c`, emulator only: under translation Blood asks for the futex syscall of x86_64 and is killed
  (`SIGSYS`).
- One window; the state folder is fixed; the address or pairing link comes from `files/address`.

## Seen wrong

- Monospace words overlap and are cut (code blocks, inline code). Cause not established.
- After opening a project and after sending, a forked child stays waiting on a futex and never execs. Cause not
  established; `cn.host` starts desktop programs that Android does not have.

## The three biggest obstacles

1. **No notifications and nothing in the background.** Needs a service and notifications in Java, and
   `blood_ui_post_event` so that a worker can wake the view instead of drawing every frame.
2. **Most of the window host and the web view are missing**: among them the clipboard, alerts and every `cn.webview`
   surface.
3. **Text fields.** Either `cn.app`'s inputs use `ui.android.Editor`, or Blood attaches its editor to any node; without
   it there is no proper caret, selection, paste or TalkBack on them.
