# app/speech

- Hex and system dictation are not ported: the Voice page shows them unavailable. Windows voice typing (`cn.host.desktop`) waits for a microphone in the composer.
- A device voice being synthesized cannot be cancelled; its answer is dropped (30 s at most).
- `cn.host.audio` has no echo cancellation, so the microphone is deaf while the application plays: speech cannot interrupt a reading.
- MP3 plays on Windows only and Opus and AAC nowhere (Rust asks the server for WAV there).
- The composer has no microphone: `app/composer` is not ported.
- Blood: a layer with borrowed state type-checks, then every op that reads it is refused at lowering ("a value that is kept must be owned"): `pub layer S.L(x: view X): S { fn f() -> u64 { x.n.load(.Acquire) } }`. The layers hold a `std.sync.Shared` instead.
- The live voice call (Gemini Live, OpenAI Realtime, and Direct's call button) is not ported: `cn.client` has no live protocol, and a full-duplex call without echo cancellation would hear itself.
