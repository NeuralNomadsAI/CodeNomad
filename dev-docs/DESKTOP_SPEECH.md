# Desktop dictation and voice

`packages/rune-app/src/platform/speech/` owns Rune's speech boundary across desktop, Web and Android: microphone capture (`capture.rs`, `capture/macos.rs`, `capture/unix.rs`, `capture/pcm.rs`), WAV encoding (`wav.rs`), TTS playback (`playback.rs`), live voice audio (`live_audio.rs`), and the pure-Rust local Hex engine (`hex/`). `packages/rune-app/src/settings/speech/` owns the Preferences → Voice UI (`mod.rs`, `view.rs`, `device.rs`, `conversation.rs`, `shared.rs`). Server-side STT/TTS and the live voice gateway live in `packages/server-rs/src/speech/` (`mod.rs`, `config.rs`, `provider.rs`, `live/`).

## Authority and persistence

- `DictationRoute` (`packages/rune-app/src/platform/speech/mod.rs`) resolves dictation to `Api`, `HexReady`, `HexNotReady`, or `PreferenceUnavailable` from `device-speech/choice.json` in the shared CodeNomad application data base (independent of profile, server config and window restoration).
- API is the default only when `choice.json` is absent (`NotFound`). When Hex is selected, or when `choice.json` is a symlink, oversized (> 256 bytes), malformed, missing a valid 36-character UUID revision, or names an unknown engine, routing fails closed (`PreferenceUnavailable` / `HexNotReady`) and never falls back to uploading audio to a cloud speech API.
- `packages/rune-app/src/settings/speech/device.rs` writes `device-speech/choice.json` atomically under `choices.lock` (15-second stale timeout) with optimistic revision checks. Selecting a verified Hex engine writes the choice without rerunning preparation.
- Desktop route probes cache their result for 3 seconds on a background thread (`route_cache`) and cancel in-flight work cleanly on shutdown (`cancellable_or_shutdown`).

## Native audio capture and limits

- `packages/rune-app/src/platform/speech/wav.rs` defines `MAX_RECORDING_SECONDS = 120` and `MAX_WAV_BYTES = 44 + PCM_RATE * 2 * MAX_RECORDING_SECONDS`.
- `packages/rune-app/src/platform/speech/capture.rs` defines:
  - Local Hex dictation: 16 kHz mono S16LE PCM (`HEX_PCM_RATE = 16_000`), bounded to `HEX_MAX_PCM_BYTES = 120 * 16_000 * 2` (120 seconds).
  - API dictation: 8 kHz mono S16LE PCM (`API_PCM_RATE = 8_000`), bounded to `API_MAX_PCM_BYTES` so the encoded WAV fits inside `POST /api/speech/transcribe`'s 1 MiB JSON+base64 envelope (~49 seconds at 8 kHz).
- Platform capture backends:
  - **Windows**: native audio capture via `codenomad_host_process::audio` (`input_available`, `record_pcm16_mono`).
  - **macOS**: native CoreAudio `AudioQueue` capture in `capture/macos.rs` with permission checks in `capture/macos/permission.rs`, bounded by `MAX_RECORDING_SECONDS` (120 seconds).
  - **Linux**: native capture in `capture/unix.rs` and `capture/unix/native.rs` (`--rune-microphone-worker` subprocess, falling back to `parec`, `pw-record`, or `arecord`), bounded by `MAX_RECORDING_SECONDS` (120 seconds).
  - **Web (WASM)**: browser `MediaRecorder` in a secure context (`WEB_AUDIO_BITS_PER_SECOND = 32_000`, `WEB_MAX_CHUNKS_120S = 480`, 120-second ceiling), bounded to `API_MAX_PCM_BYTES`.
  - **Android (`target_os = "android"`)**: excluded from native microphone capture, playback and live audio (`platform_microphone_available()` returns `false`, `start_capture` returns `Err(CaptureError::Unavailable)`).

## Remote-server windows

- A desktop window connected to a remote server reads the local `device-speech/choice.json` directly: when Hex is selected, capture and inference stay strictly on the local device and only the resulting text enters the composer draft. A local Hex attempt never falls back to the remote server's speech API.
- Browser clients use the server's manual API dictation path.

## Live voice conversation

`packages/server-rs/src/speech/live/contract.rs` defines the shared wire contract. The user selects an engine (`Classic`, `Gemini Live`, or `OpenAI Realtime`); the server fixes the provider destination, model, voice and tool declarations. Local, tunneled and TLS-exception connections use the dedicated [voice upgrade](REMOTE_CONTROL.md#live-voice-upgrades). Provider keys stay on the target backend (`packages/server-rs/src/speech/config.rs`): Gemini uses `x-goog-api-key` (`live/gemini.rs`) and OpenAI uses the bearer `Authorization` header (`live/openai.rs`).

- The gateway translates event envelopes while leaving PCM samples unchanged: [Gemini Live](https://ai.google.dev/api/live) (`BidiGenerateContent`) uses 16 kHz PCM input and 24 kHz PCM output; [OpenAI Realtime](https://developers.openai.com/api/docs/guides/realtime-conversations/) (`/v1/realtime`) uses 24 kHz in both directions.
- `packages/rune-app/src/platform/speech/live_audio.rs` handles desktop and Web live audio capture/playback (excluded on Android). Muting ends the current Gemini input stream to flush buffered audio; unmuting resumes PCM frames. Interruption stops queued playback and reports played duration for OpenAI truncation.
- Four tools form the full provider interface: `get_session_status`, `get_last_reply`, `get_recent_errors`, and `send_to_agent`. Reads return bounded text (up to 2,000 characters of the latest visible reply and up to three recent errors of 500 characters each). `send_to_agent` submits a user message through the active session's normal delivery and permission rules without attachments.
- Each backend admits one live conversation per identity and four in total, with 10-second setup, 2-minute inactivity, and 8-minute total conversation limits. Client messages are capped at 32 KiB and provider messages at 256 KiB; closing either side closes its peer.

## Hex

- `packages/rune-app/src/platform/speech/hex/manifest.rs` pins [Hex 3.4.0](https://github.com/anomalyco/hex/releases/tag/v3.4.0) (MIT), [Parakeet v3 Q8_0](https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf) (`parakeet-tdt-0.6b-v3-Q8_0.gguf`, 739,508,576 bytes, CC BY 4.0), and [Silero 6.2](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf) (`silero-vad-v6.2-F32.gguf`, 1,241,056 bytes, MIT) with exact byte lengths and SHA-256 digests. Packages include only CodeNomad's integration code. Settings → Voice displays per-component remaining bytes and their total in decimal units rounded up.
- Discovery (`hex/manifest.rs`) checks the versioned cache, fixed Hex installation paths and pinned Hugging Face cache locations (on Linux `<data-home>/hex/versions/<pinned-version>/hex` via absolute `$XDG_DATA_HOME` or `~/.local/share`). Preparation (`hex/prepare.rs`) verifies SHA-256 before copying local candidates or resuming partial downloads with bounded Range requests, writes verification receipts pinning file identity and native readiness, and validates macOS Developer ID code signatures (`anomaly.hex`, OU `5NZ4Q7NXJ4`) on reused bundles.
- Runtime (`hex/service.rs`, `hex/http.rs`): at transcription time, Rune starts one verified `service --embedded` child via `codenomad_host_process::OwnedProcess` with a file-stamp integrity snapshot (`file_stamp::check_plain_directory`), authenticated IPv4 loopback, private support directory, and a rejecting local proxy (`RejectProxy`). Timeouts are `STARTUP_TIMEOUT = 10 s`, `TRANSCRIBE_TIMEOUT = 120 s`, and `IDLE_TIMEOUT = 180 s` (3 minutes idle retirement, also stopped on engine deselection or app exit). A missing or tampered component fails closed without calling any model-installation endpoint.
- The Hex artifact matrix covers Windows x64/arm64, Apple Silicon on macOS 15+ (Darwin major >= 24), and Linux x64/arm64 with glibc 2.36+ (`ldd --version`) and the upstream executable's runtime libraries. This matrix is separate from [the published CodeNomad download targets](../docs/help/downloads.json). Intel macOS, older macOS, musl, older glibc and Android have no eligible Hex release.

## Qualification

Record the OS release/distribution and architecture, engine, input language, and whether the check used simulated replies, a local audio clip or a live microphone. Run EN and FR separately. For a prepared local Hex engine, verify offline inference, cancellation and idle shutdown; for live voice, qualify with real provider keys and a physical microphone separately from simulated tests.

Unit tests cover the pure-Rust contracts:
- `packages/rune-app/src/platform/speech/hex/mod.rs` (preference fail-closed validation, artifact integrity verification) and `packages/rune-app/src/settings/preferences/tests/speech.rs`.
- `packages/server-rs/src/speech/tests.rs` and `packages/server-rs/src/speech/live_tests.rs` (STT/TTS routes and live voice gateway envelopes).
