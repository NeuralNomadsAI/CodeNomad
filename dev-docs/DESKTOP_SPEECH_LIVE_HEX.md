# Live voice conversation and Hex

Part of [DESKTOP_SPEECH.md](DESKTOP_SPEECH.md).

## Live voice conversation

`packages/server-rs/src/speech/live/contract.rs` defines the wire contract. The user selects Classic (shown as **Dictation and playback**), Gemini Live or OpenAI Realtime. The two realtime engines use the dedicated [voice upgrade](REMOTE_ACCESS_HTTPS_AND_LOCAL.md#live-voice-upgrades); the target backend supplies their provider configuration, keys and tool declarations (`packages/server-rs/src/speech/config.rs`, `packages/server-rs/src/speech/live/`).

- The gateway fixes the upstream WebSocket destination per provider (`packages/server-rs/src/speech/live/protocol.rs`). It sends the Gemini key as `x-goog-api-key` to `generativelanguage.googleapis.com` and the OpenAI key as `Authorization: Bearer …` to `wss://api.openai.com/v1/realtime`.
- The gateway translates event envelopes while leaving PCM samples unchanged: [Gemini Live](https://ai.google.dev/api/live) (`BidiGenerateContent`) uses 16 kHz PCM input and 24 kHz PCM output; [OpenAI Realtime](https://developers.openai.com/api/docs/guides/realtime-conversations/) (`/v1/realtime`) uses 24 kHz in both directions.
- `packages/rune-app/src/platform/speech/live_audio.rs` handles desktop, Android and Web live audio capture/playback. Windows (`winmm`), macOS and iOS (AudioToolbox) and Android share the workers of `live_audio/native.rs`; Linux pipes the system's recorder and player. Muting ends the current Gemini input stream to flush buffered audio; unmuting resumes PCM frames. Interruption stops queued playback and reports played duration for OpenAI truncation.
- On computers, iOS, Android and Web, [`live_audio/echo.rs`](../packages/rune-app/src/platform/speech/live_audio/echo.rs) runs WebRTC's canceller (`sonora`) on every microphone chunk: the speaker side records what it hands to the device and when, and the microphone side replays it in step, searching up to nearly one second of echo delay. On Web, the canceller uses the `AudioContext` clock and resamples microphone input from the context rate to 16 kHz. On Android and headsets where no echo returns, once the microphone stays silent for over a second after the assistant starts speaking, with at least 250 ms of speech (`NoEchoProbe`, past the 992 ms delay window), raw microphone capture passes through while `sonora` keeps running every frame so HMM transparent mode takes over smoothly and a mid-call loudspeaker switch converges via ERLE (> 3 dB). While muted, the microphone still tunes the canceller but only silence leaves the app.
- On iOS, `ios/VoiceSession.m` holds the app's audio session while a microphone or speaker is open; a phone call that takes it over ends the stream. The `audio` background mode of `scripts/rune/bundle-ios.sh` keeps the call going when the screen locks.
- While `State::on_voice_call` holds (a live conversation, a Direct call or talking in a Direct thread), the display stays on. Outside Android, [`platform/wake_lock.rs`](../packages/rune-app/src/platform/wake_lock.rs) sets the window's hold on each change (`Tx::set_keep_awake`): the idle timer on iOS, the Screen Wake Lock in a browser, which may refuse it, and the display inhibitor on computers, independent of the system-only lease that activity holds. On Android, `VoiceAudio` holds it.
- On Android, `platform/speech/android.rs` drives the Kotlin [`VoiceAudio`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/VoiceAudio.kt) through JNI for calls, dictation and spoken replies. A call uses communication mode with the phone's own echo canceller, headset or loudspeaker, and audio focus. A transient focus loss, or Android silencing the recorder (Android 10+), pauses a call's microphone and speaker until it is over; a permanent loss ends it, and the gateway's inactivity limit ends one that never resumes. Any focus loss ends dictation or a spoken reply. Rune stops `AppSpec::poll` when the activity pauses ([rune#11900](https://github.com/anomalyco/rune/issues/11900)), so the call keeps the screen on and freezes in the background.
- A call outlives its connections. When the network, the provider's time limit (Gemini's `goAway`, OpenAI's `session_expired`), a transient provider error or a silent cut ends one, [`live_voice/resume.rs`](../packages/rune-app/src/composer/live_voice/resume.rs) keeps the microphone open and connects again, sending `start` with a `history` of the transcript that the gateway adds to the instructions (capped at the 15-minute ceiling without human speech). The gateway pings every five seconds so native apps notice a dead link, and a user's or device's new call ends their previous one with `busy`, which never reconnects.
- Structured error handling ([`speech/live/errors.rs`](../packages/server-rs/src/speech/live/errors.rs)) classifies OpenAI errors and failed `response.done` `status_details.error` strictly by `code` and `type`: benign races (`response_cancel_not_active`, `conversation_already_has_active_response`, `input_audio_buffer_commit_empty`, `item_truncate_invalid_item_id`) stay connected until the third within 30 seconds, which closes with `provider-error` as does one sent as an `error` event before the session is ready, transient server errors reconnect (`provider-disconnected`), and fatal errors close with `provider-error`. Gemini Live maps JSON `UNAVAILABLE`, `INTERNAL`, `DEADLINE_EXCEEDED`, `ABORTED`, `RESOURCE_EXHAUSTED` (and HTTP 409/429/500/503/504) and WebSocket close codes other than `1007` to `provider-disconnected`; `1007` closes with `provider-error`.
- Both scopes share the spoken rules in `speech/live/protocol.rs` (no paths, URLs, IDs, hashes or code aloud, one question at a time, brief preamble only before slow tools, ignore ambient noise and ask to repeat when unclear, confirm sent messages only after tool success). OpenAI Realtime configures `prefix_padding_ms: 500` on `server_vad` without modifying `threshold`, `silence_duration_ms`, or enabling `noise_reduction` (pending listening comparison with `sonora` echo cancellation); Gemini Live keeps its default VAD because its `prefixPaddingMs` is a speech-confirmation delay that can clip short replies and barge-in.
- Servers advertising `liveVoiceUpdates` accept optional `context.sessionId` and `memory` (up to 4 KiB) on `start` and emit `{ "type": "waiting", "active": bool }`. [`live_voice/memory.rs`](../packages/rune-app/src/composer/live_voice/memory.rs) holds the last call summary strictly in RAM (4 KiB cap, 45-minute TTL, scoped by `(server, server_identity, workspace/session)` or Direct, cleared on context switch or app close) and sends it on callback via `recall()` without suppressing greetings or initial waiting Direct threads.
- Four tools form the full provider interface of a session call ([Direct calls](DIRECT_CHANNEL_VOICE_UI.md#voice-call) have their own, run by the server): `get_session_status`, `get_last_reply`, `get_recent_errors`, and `send_to_agent`. `get_last_reply` takes up to 2,000 characters from the newest completed assistant row in Rune's unfiltered message list. It joins nonblank text parts or falls back to the row body. This can return text hidden by transcript filters or an empty string for a tool-only row with an empty body (`packages/rune-app/src/composer/live_voice.rs`, `packages/rune-app/src/chat/transcript.rs`). `get_recent_errors` returns up to three recent errors of 500 characters each. `send_to_agent` submits a user message through the active session's normal delivery and permission rules without attachments.
- Each backend admits four live conversations in total, with one slot per local username (the default username when authentication is skipped) or remote paired device ID (`packages/server-rs/src/speech/live/mod.rs`). Limits are 10 seconds for setup, 2 minutes of inactivity (suspended while a tracked agent works, showing `Waiting for agent`), and 15 minutes without human speech while an agent works. Client messages are capped at 32 KiB and provider messages at 256 KiB; closing either side closes its peer.

### Why a failed command can be missing from recent errors

In the [live voice test](../packages/rune-app/src/composer/live_voice_tests/streaming_and_tools.rs),
the provider calls `get_recent_errors` and receives
`{"errors":["Upstream rate limit","Provider authentication failed"]}`.
The failed command belongs to a tool part. The
[voice handler](../packages/rune-app/src/composer/live_voice/poll.rs)
uses only the IDs of the newest 30 assistant, compaction or idle rows
to look up message errors.

Two errors can take priority over those rows. The
[client](../crates/codenomad-client/src/backend/errors.rs) checks the active
retry first, then a pending execution failure, then the supplied message
IDs in order. It keeps the first three distinct messages after trimming
and truncating each to 500 characters. The voice result contains strings.
The [client tests](../crates/codenomad-client/src/backend/session_error_tests.rs)
show how a structured error with an empty message contributes its type,
for example `empty-response`.

If a failure disappears after a history refresh, trace
[`session.execution.failed`](../crates/codenomad-client/src/recovery/transport/native_events.rs).
It clears the retry and records a parsed failure as pending, also indexing
it by message ID when available. [Publishing a window](../crates/codenomad-client/src/backend/fence.rs)
records its message errors and clears the pending failure only when `latest`
is true. After that, the failure can still appear through a matching row ID.

## Hex

- `packages/rune-app/src/platform/speech/hex/manifest.rs` pins [Hex 3.4.0](https://github.com/anomalyco/hex/releases/tag/v3.4.0), [Parakeet v3 Q8_0](https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf) and [Silero 6.2](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf) by byte length and SHA-256. Settings → Voice displays the preparation size.
- Discovery (`hex/manifest.rs`) reads the versioned CodeNomad cache, checks the artifact receipts and matches the `ready.json` plan to current file identities. Preparation (`hex/prepare.rs`) verifies complete files already in that cache or downloads into partial paths. Each download hop uses an allowed HTTPS host. A resume requests `Range: bytes=<offset>-`, requires HTTP 206 with the exact remaining `Content-Range` and checks the partial's length before appending. The stream is bounded to the remaining artifact size. Preparation checks full SHA-256 before publication, then writes artifact receipts and readiness. On macOS, the staged `Hex.app` must pass Developer ID signature (`anomaly.hex`, OU `5NZ4Q7NXJ4`) and version checks before it enters the cache.
- Runtime (`hex/service.rs`, `hex/http.rs`): before starting a new `service --embedded` child, Rune verifies the cached installation again. On macOS this rechecks the Developer ID signature and the pinned `Info.plist` version (`hex/manifest.rs`). Rune starts the child via `codenomad_host_process::OwnedProcess` with a file-stamp integrity snapshot (`file_stamp::check_plain_directory`), authenticated IPv4 loopback, private support directory, and a rejecting local proxy (`RejectProxy`). Timeouts are `STARTUP_TIMEOUT = 10 s`, `TRANSCRIBE_TIMEOUT = 120 s`, and `IDLE_TIMEOUT = 180 s` (3 minutes idle retirement, also stopped on engine deselection or app exit). A missing or tampered component fails closed without calling any model-installation endpoint.
- The Hex artifact matrix covers Windows x64/arm64, Apple Silicon on macOS 15+ (Darwin major >= 24), and Linux x64/arm64 with glibc 2.36+ (`ldd --version`) and the upstream executable's runtime libraries. This matrix is separate from [the published CodeNomad download targets](../docs/help/downloads.json). Intel macOS, older macOS, musl, older glibc and Android have no eligible Hex release.

### Preparing Hex again after cancellation

Why can **Resume Hex activation** show the full download size? The button
records an interrupted attempt. The byte count comes from a fresh inspection.

In the [Voice settings test](../packages/rune-app/src/settings/speech/device/tests.rs),
cancel at 512 of 4,096 bytes and leave Voice before `Cancelled` arrives.
[`close`](../packages/rune-app/src/settings/speech/device.rs) sets the
resume flag, drops the event receiver and clears `loaded`. On return, the
[settings poll](../packages/rune-app/src/settings/speech/device/runtime.rs)
loads a new plan. The fixture supplies 2,048 bytes remaining for the voice
activity detector. The [button](../packages/rune-app/src/settings/speech/view/dictation.rs)
starts preparation with that plan's ID when the user chooses Resume.

For a missing artifact, compare two `.part` files:

- The [partial download test](../packages/rune-app/src/platform/speech/hex/prepare/tests.rs)
  leaves 4,096 bytes on disk. The plan ID changes and the remaining total
  falls by 4,096 bytes.
- The Voice settings test creates a partial file exactly as large as the
  expected detector. [Inspection](../packages/rune-app/src/platform/speech/hex/prepare/inspect.rs)
  budgets the entire artifact because preparation discards a full-size
  partial. An exact-size file at the final path goes through verification.

### When the cache stays busy

The [preparation task](../packages/rune-app/src/platform/speech/hex/prepare/pipeline.rs)
holds a loopback listener while it checks and installs artifacts. The
[Rust lock](../packages/rune-app/src/platform/speech/hex/prepare/storage.rs)
and [Node lock](../packages/desktop-speech/hex-cache.mjs) derive the same port
from the cache path. A child process can briefly keep a copy of the listener
after the task releases its own handle.

On `AddrInUse`, Rust retries the same port ten times at 25 ms intervals.
Cancellation or speech shutdown interrupts the wait. Continued contention
returns `Busy`; other bind errors return `Failed`. After acquiring the lock,
the task checks the plan again before modifying artifacts.

Compare the [two tests](../packages/rune-app/src/platform/speech/hex/prepare/tests.rs):
one cancels during verification and replaces the file immediately. The other
holds a duplicate listener across the first attempt, releases it, then keeps
the new listener open to verify that a competing preparation stays excluded.
