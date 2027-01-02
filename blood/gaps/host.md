# host

- Owned families: `std` keeps the Job Object handle private, so there is no "family is empty" query. `stop` ends members left once the leader exits instead of leaving them the rest of the grace. Unblocked by `std.sys.IoChild` exposing its group.
- Owned families on POSIX: a descendant that leaves the process group (`setsid`) is not followed, unlike the Rust `/proc` walk and macOS environment marker.
- Audio on macOS: no capture or playback (the Rust host uses CoreAudio through `cpal`). Unblocked by an AudioQueue side.
- Microphone on Linux: `parec`, `pw-record` or `arecord` only; the Rust host's native worker is not ported.
- Desktop notifications on Linux (D-Bus, with click actions) and macOS, and the Windows taskbar badge: not in `cn.host` and not covered by `ui.desktop`. Credentials and tray: the Rust app uses neither, so nothing to port.
- System voice on macOS (`AVSpeechSynthesizer`): not ported; Windows voices and `espeak-ng` are.
- File dialog on Linux and macOS: `files.choose_kind` answers nothing there.
- macOS: what `host` asks the system from Blood (locales, sockets, locks, memory) was written from its headers and has never run there.
