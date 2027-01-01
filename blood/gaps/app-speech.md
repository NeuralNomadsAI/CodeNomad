# app/speech
- Hex and system dictation are not ported: the Voice page shows them unavailable. Windows voice typing (`cn.host.desktop`) waits for its place in the composer's microphone.
- A device voice being synthesized cannot be cancelled; its answer is dropped (30 s at most).
- `cn.host.audio` has no echo cancellation, so the microphone is deaf while the application plays: speech cannot interrupt a reading.
- MP3 plays on Windows only and Opus and AAC nowhere (Rust asks the server for WAV there).
- Blood: a layer with borrowed state type-checks, then every op that reads it is refused at lowering ("a value that is kept must be owned"): `pub layer S.L(x: view X): S { fn f() -> u64 { x.n.load(.Acquire) } }`. The layers hold a `std.sync.Shared` instead.
- Classic conversation mode needs the transcript to read aloud.
- Calls are tested against a fake provider on a local socket with a fake device, never against a real server or provider.
- The composer keeps its own transcript of a call (`composer/call.blood`); `Transcript` here, which Direct uses, could replace it.
