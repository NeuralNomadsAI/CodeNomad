# Android

**Not yet.** `cn.app` runs on Android (Blood 0.0.28, Android 15 emulator, arm64 translated on x86_64) with the system
keyboard, clipboard, Back, TalkBack, QR pairing and notifications, but no web views. No real phone was used.

The proof is `android/probe`, not a product and not a workspace member: `build.ps1`, then `apk.ps1` (`-Phone` for a
phone). It is built from the fork's `join` (`FORK.md`).

## What Blood gives, from its sources

- **APK**: `blood build <entry> --emit cdylib --target android-arm64` with an NDK (Windows, Linux or macOS host). Blood
  stops at the `.so`: Java, manifest, packing and signing are ours. The build from Ubuntu was not tried.
- **Minimum version**: Android 9 (API 28).
- **Processors**: `android-arm64` only.
- **Keyboard and accents**: `BloodView` opens the system keyboard over `ui.android.Editor` fields only; plain
  `NativeActivity` has none.
- **Touch scrolling**: the window routes touches; the conversation scrolled in the emulator.
- **Notifications**: none in `pkg/ui` Android.
- **Background**: no service.
- **Web views**: none.
- **TalkBack**: `BloodAccessibility.java` publishes the tree `Surface` projects.

## What the fork adds

- A thread wakes the view (`blood_ui_post_event`), so the application draws only on a change.
- Android's editor on any focused field, including the composer, which draws its own text: composing, accents,
  selection handles, copy, paste, password keyboard. The application keeps the only copy of the text.
- Clipboard, system alerts, Back, and the screen's insets with the keyboard open.
- TalkBack reads text a node only describes, such as a reply.
- Notifications, and a foreground service (`remoteMessaging`) that keeps the connection while the application is
  hidden. Java: `NotificationManager` and `Service` only.

## Measured

| | |
|---|---|
| APK (`cn.app`) | 10.6 MB, library 20 MB |
| APK (smallest window) | 0.6 MB |
| Start, cold, until the first screen | 1 s |
| Memory on the connection screen (PSS) | 105 MB |
| CPU on the connection screen, at rest | under 2 % of a core |

## What does not build unchanged

- `blood build` of `cn.app` fails at link (`cw_call`, `cw_engine`, `cw_listen`): Android links only each package's
  `ffi.common`.
- All the Blood code compiles for `android-arm64`. 80 native functions have nothing behind them: 49 `blood_ui_*` (the host
  has 11 of 60) and 31 `cw_*` (`cn.webview`).
- Nothing outside `android/probe` changed: Windows and Linux build as before.

## What the probe stands in for

- `native/missing.c`: the 78 functions answer 0.
- `host/process.blood`, `NoPrograms`: nothing is started. A forked child stayed blocked on a lock under translation, and
  Android has none of the desktop's programs.
- `native/translated.c`, emulator only: under translation Blood asks for the futex syscall of x86_64 and is killed
  (`SIGSYS`).
- One window, which Settings takes while open; nothing else opens a second one. The state folder is fixed. The pairing link is scanned at first launch or typed on the connection screen;
  a test can put it in `files/address`.

## Seen wrong

- A link does not open.
- The server lists the phone as "Linux": `std.os.target()` says so on Android.
- TalkBack announces a disabled button as a group: `theme` gives it no click handler, on every system.
- Emulator: 142 keys injected at once got "isn't responding"; typing redraws far slower than Android's Settings there.
  Not measured on a phone.

## The three biggest obstacles

1. **No web view**: every `cn.webview` surface is missing.
2. **Never run on a phone**: speed, and whether the system keeps the background service, are unknown.
3. **The probe is not a product**: 78 native functions answer 0.
