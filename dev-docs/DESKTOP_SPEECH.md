# Desktop dictation and voice

`packages/rune-app/src/platform/speech/` owns Rune's microphone capture, WAV encoding, TTS playback, live audio and local Hex subprocess integration. `packages/rune-app/src/settings/speech/` owns Settings → Voice and the Voice group of Settings → Providers. The target backend handles API transcription, synthesis and live provider sessions in `packages/server-rs/src/speech/`.

| Guide | Contents |
| --- | --- |
| [DESKTOP_SPEECH_DICTATION.md](DESKTOP_SPEECH_DICTATION.md) | Late dictation routing, tap/hold/send/cancel controls, system dictation, live dictation, and interim words heard while recording |
| [DESKTOP_SPEECH_LIVE_HEX.md](DESKTOP_SPEECH_LIVE_HEX.md) | Live voice conversation and local Hex speech service |

## Voice providers

Providers → **Voice** registers them and the Voice page chooses among them. They are the CodeNomad server's configuration, so the group needs no project and no OpenCode. `packages/server-rs/src/settings/sound_providers.rs` owns the registry.

- `server.soundProviders.<id>` holds `name`, `baseUrl`, `apiKey`, `sttModel`, `ttsModel`, `liveModel`, `ttsVoice` and `liveVoice`. `openai` and `gemini` are fixed services without a name or URL. Any other id is a service compatible with the OpenAI speech API and needs both. A blank OpenAI model means its default; for a compatible service it means the ability is absent. A blank voice means the service's default: capabilities report `ttsVoice` and `liveVoice` only when saved, and emptying the field saves `null`.
- `server.speech.sttProvider` and `ttsProvider` name the provider of each direction; Removing the chosen provider leaves `none`. An id without a provider is unconfigured, is left out of capabilities and gets no key.
- While `soundProviders` is absent, reads convert the `speech` and `voiceConversation` fields (`converted`): the same key and URL give one provider, and OpenAI's own base URL is `openai`. Until the first save of a provider or a selection, a patch of older fields is stored in that form (`speech_pairing`). That first save writes the converted document and deletes every older provider field in the same write. A patch with older provider fields is then refused as a whole, as is one mixing both forms.
- The group lists OpenAI and Gemini while they have a key, and every compatible service, each naming under its name what it has a model for; its picker offers the others, a compatible service last. Connecting OpenAI or Gemini asks for the key alone and saves it with the suggested conversation model when none is set (`SUGGESTED_OPENAI_LIVE_MODEL`, `SUGGESTED_GEMINI_LIVE_MODEL`); the pencil of a service without one offers it as an unsaved change, and the server assumes no conversation model.
- A key goes only to the base URL it was saved with: setting or changing the URL without the key drops it. `OPENAI_API_KEY` goes only to the host's `OPENAI_BASE_URL` (OpenAI's when unset).
- `apiKey` fields never leave the server: `sanitize_server` replaces each with `hasApiKey` in reads, patch replies and `storage.configChanged`, and capabilities list each provider with `key: saved|environment|missing`.
- A selector keeps showing a chosen provider that cannot serve, and nothing else is chosen for it.

## Authority and persistence

- `DictationRoute` (`packages/rune-app/src/platform/speech/mod.rs`) resolves dictation to `Unchosen`, `Api`, `System`, `HexReady`, `HexNotReady`, or `PreferenceUnavailable` from `device-speech/choice.json` in the CodeNomad application data base: the shared one on computers, the app's own on a phone (independent of profile, server config and window restoration).
- An absent `choice.json` is `Unchosen`: dictation uses the server's transcription service, and the [system's speech input](DESKTOP_SPEECH_DICTATION.md#system-dictation) when the server has none. An installed Hex with no choice reads as `Api`. `api`, `hex` and `system` are explicit choices, each used as chosen. `system` counts only with `"systemDictation": true`: an unmarked one, as the SAPI engine of the desktop apps sharing this file wrote, reads as an unknown engine and asks for a new choice. `packages/rune-app/src/platform/speech/hex/preference.rs` validates the version, engine and 36-character revision (lowercase hexadecimal characters and hyphens) in a non-symlink regular file of at most 256 bytes. A symlinked, corrupt or unreadable choice yields `PreferenceUnavailable`; an unready selected Hex engine yields `HexNotReady`. Both keep recorded audio off the API path.
- `packages/rune-app/src/settings/speech/device.rs` writes `device-speech/choice.json` atomically under `choices.lock` (15-second stale timeout) with optimistic revision checks. Selecting a verified Hex engine writes the choice without rerunning preparation. Choosing another server provider writes `api` once the server has saved it.
- When the cached route is at least three seconds old, the next read returns it and starts an off-thread probe if one is not already running. On a computer, a read before the first probe finishes yields `PreferenceUnavailable`; a phone reads its file on that first read. Active speech work uses `cancellable_or_shutdown` in `packages/rune-app/src/platform/speech/mod.rs`.
- Rune rereads the choice immediately before audio leaves, for the [live transcription](DESKTOP_SPEECH_DICTATION.md#live-dictation) and again for an upload, and sends dictation audio only if the fresh read is `api` or absent (`authorize_api_upload` in `packages/rune-app/src/platform/speech/mod.rs`).
- A browser keeps `api` or `system` in local storage (`codenomad.speech.dictationEngine`): `settings/speech/device.rs` writes it, `web_route` in `platform/speech/mod.rs` reads it. Without [speech recognition](DESKTOP_SPEECH_DICTATION.md#browser-recognition) the route is `Api` whatever is stored.

## Who listens and who reads aloud

[`platform/speech/choice.rs`](../packages/rune-app/src/platform/speech/choice.rs) holds one rule for each.

`listener` serves the composer and [Direct threads](DIRECT_CHANNEL_VOICE_UI.md#thread-voice):

| Route | Engine |
| --- | --- |
| `HexReady` | Hex |
| `Api` | the server's transcription, when it has one |
| `System` | the [system's speech input](DESKTOP_SPEECH_DICTATION.md#system-dictation), when the device offers one |
| `Unchosen` | the server's transcription, else the system's speech input; neither while the server's capabilities are loading or unreadable |
| `HexNotReady`, `PreferenceUnavailable` | none |

`voice` serves Direct threads, **Speak message** and Classic conversation: the server's voice when speech synthesis is configured there and supports the playback mode and output format, else the [device's](#system-voices). Choosing **System** under **Playback** makes this device use its own voices whatever the server offers: the choice is the marker file `device-speech/read-with-system`, and the server's `ttsProvider` stays as it is for other clients. While no provider can read aloud, Settings → Voice shows **System**. Once **System** is chosen, Speak message and Classic playback read without waiting for the capabilities; otherwise they wait while these are loading or unreadable. A thread starts reading once that read ends, and uses the device's voice when it failed.

A Direct thread asks for `live` synthesis: a `gpt-realtime-*` voice is then sent as raw PCM while OpenAI makes it, and heard after 400 ms of audio. Other providers, and servers that ignore the field, answer with a whole WAV.

## Native audio capture and limits

- `packages/rune-app/src/platform/speech/wav.rs` defines `MAX_RECORDING_SECONDS = 120` and `MAX_WAV_BYTES = 44 + PCM_RATE * 2 * MAX_RECORDING_SECONDS`.
- `packages/rune-app/src/platform/speech/capture.rs` defines:
  - Local Hex dictation: 16 kHz mono S16LE PCM (`HEX_PCM_RATE = 16_000`), bounded to `HEX_MAX_PCM_BYTES = 120 * 16_000 * 2` (120 seconds).
  - Native API dictation requests 8 kHz mono S16LE PCM (`API_PCM_RATE = 8_000`), bounded to `API_MAX_PCM_BYTES` so the encoded WAV fits inside `POST /api/speech/transcribe`'s 1 MiB JSON+base64 envelope (~49 seconds at 8 kHz).
- Platform capture backends:
  - **Windows**: `record_pcm16_mono` falls back to 16 kHz if opening the input at 8 kHz fails; the capture reports the actual sample rate when it starts and writes it into the WAV (`crates/codenomad-host-process/src/audio.rs`, `packages/rune-app/src/platform/speech/capture.rs`).
  - **macOS and iOS**: native capture in `capture/apple.rs` over the AudioToolbox queues of `core_audio.rs`, with permission checks in `core_audio/permission.rs`, bounded by `MAX_RECORDING_SECONDS` (120 seconds).
  - **Linux**: native capture in `capture/unix.rs` and `capture/unix/native.rs` (`--rune-microphone-worker` subprocess, falling back to `parec`, `pw-record`, or `arecord`), bounded by `MAX_RECORDING_SECONDS` (120 seconds).
  - **Web (WASM)**: browser `MediaRecorder` in a secure context (`WEB_AUDIO_BITS_PER_SECOND = 32_000`). It requests 250 ms chunks and stops at 480 chunks (nominally 120 seconds) or the capture byte budget. The first chunk can exceed that budget; the transcription client enforces the 1 MiB limit on the serialized request before upload (`crates/codenomad-client/src/speech.rs`).
  - **Android (`target_os = "android"`)**: native capture in `capture/android.rs`, and playback of WAV replies through `AudioTrack`.

## System voices

[`platform/speech/system_voice.rs`](../packages/rune-app/src/platform/speech/system_voice.rs) turns text into mono PCM with the device's own synthesis, without playing it. A browser reports it unavailable. Its PCM is wrapped as WAV and follows the server voice's playback path (`playback::synthesize_device`). The playback test of Settings → Voice reads with it when **System** is chosen. Settings → Voice keeps local device dictation and **System** playback controls visible and usable when the selected server is unavailable or fails to load capabilities. A dropped request cancels the synthesis.

| Platform | Engine |
| --- | --- |
| Windows | The installed voices. |
| Android | The text-to-speech engine, with a voice that needs no network when it has one ([`SystemVoice.kt`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/SystemVoice.kt); the manifest's `<queries>` entry for `TTS_SERVICE` makes engines visible). |
| macOS 10.15+, iOS | `AVSpeechSynthesizer` writing to buffers ([`SystemVoice.m`](../packages/rune-app/apple/SystemVoice.m), [`apple.rs`](../packages/rune-app/src/platform/speech/system_voice/apple.rs)). It runs on the main queue; the synthesis ends on an empty buffer, or shortly after the delegate reports the end, and is given up after 30 seconds of silence. |
| Linux | The installed `espeak-ng`, fed on standard input ([`espeak.rs`](../packages/rune-app/src/platform/speech/system_voice/espeak.rs)). Without it in `PATH`, unavailable. |

## Remote-server windows

- A desktop window connected to a remote server, and a phone, use their own `device-speech/choice.json`: the engine belongs to the device, never to the server. Selecting Hex keeps capture and inference on the desktop, with only the resulting text entering the composer draft. Rune reports failures through the local dictation route.
- Browser clients use the server's manual API dictation path or [their own recognition](DESKTOP_SPEECH_DICTATION.md#browser-recognition).

## Speak message works but Classic stays silent

Check the reply before tracing audio. [Speak message](../packages/rune-app/src/chat/message_actions/menu.rs)
passes the message text straight to synthesis. In the [manual playback test](../packages/rune-app/src/composer/p95_composer_tests/voice.rs),
`msg_a1` contains just `Read this answer aloud.` The first click makes one
streaming request and reaches `Playing`; the second returns to `Idle`.

Classic asks for a short `spoken` block at the start of the reply. The
[voice instruction](PROMPT_DELIVERY.md#client-session-instructions-before-dispatch)
can fail while the prompt still goes through. Follow the three messages in
the [Classic test](../packages/rune-app/src/composer/live_voice_tests/classic_and_mode_switches.rs):

| Completed assistant message | What happens |
| --- | --- |
| `old_1` is present when Classic starts. | The client marks it as seen. |
| `plain_1` arrives with ordinary prose. | The client marks it as seen and skips synthesis. |
| `new_1` arrives while paused. | Only `Ready for review.` enters the queue. `Full details.` stays in the transcript. |

In [chat playback](../packages/rune-app/src/chat/speech.rs),
`extract_conversation_spoken_text` accepts a leading fenced block after
whitespace. An empty block ends at its closing fence, even when detailed
prose and a code sample follow. Switching sessions clears the queue and
marks completed replies in the new session as seen. Paging, detached history
and child sessions also mark completed replies as seen.

The [Classic controls](../packages/rune-app/src/composer/live_voice/view.rs)
distinguish **Pause** from **Stop playback**. Pause cancels active synthesis
or playback and keeps waiting summaries queued. Resume takes the next one.
Stop playback also clears the queue and leaves Classic enabled.

### A long conversation repeats an old summary

Each poll scans all loaded messages. `observe_completed` marks completed
assistant replies as seen by ID, including silent replies. When `spoken_ids`
needs trimming, it keeps IDs still loaded or queued. Dropping the oldest ID
by age alone would make a loaded reply look new on the next poll.

Follow `classic_keeps_resident_history_silent_as_the_window_changes` in
[the playback tests](../packages/rune-app/src/chat/speech.rs). Pause dispatch,
start with 513 completed replies and page up to the
[history limit](../crates/codenomad-client/src/history.rs). The queue stays
empty. Replace the last reply while keeping the first loaded. Two polls
queue just the replacement. After **Stop playback**, the first poll drops
the displaced ID. The next poll still leaves the queue empty.

## A read-aloud request finishes without sound

Check the two receivers in [chat playback](../packages/rune-app/src/chat/speech.rs).
The first returns audio or a synthesis error. In the
[message action fixture](../packages/rune-app/src/chat/message_actions/tests/dialogs_and_speech.rs),
the speech endpoint returns 501 and the message action opens an error dialog.
If playback starts, [`PlaybackHandle::done`](../packages/rune-app/src/platform/speech/playback.rs)
reports `Finished` or `Failed`. A failure here also opens an error dialog.

Both stages [keep the receiver after an empty poll](PROMPT_DELIVERY.md#a-reply-arrives-between-polls).
Returning to the launcher or changing the input scope stops playback
before the client applies a late result.

## Qualification

System TTS and system dictation receive `speech_locale` (`packages/rune-app/src/settings/appearance.rs`), which passes the selected interface language unless **Settings → Advanced → Use system regional settings** (`useSystemRegionalSettings`) is enabled, in which case `None` lets the OS or browser pick its own default voice and language.

Record the OS release/distribution and architecture, engine, input language, and whether the check used simulated replies, a local audio clip or a live microphone. Run EN and FR separately. For a prepared local Hex engine, verify offline inference, cancellation and idle shutdown; for live voice, qualify with real provider keys and a physical microphone separately from simulated tests.

Unit test sources:
- `packages/rune-app/src/platform/speech/mod.rs`, `packages/rune-app/src/platform/speech/hex/mod.rs` and `packages/rune-app/src/settings/speech/device.rs` cover routing, artifact identity and preference writes.
- `packages/rune-app/src/platform/speech/capture/web_recognition.rs` covers the browser's word assembly, restarts and errors.
- `packages/server-rs/src/speech/tests.rs` and `packages/server-rs/src/speech/live_tests.rs` (STT/TTS routes and live voice gateway envelopes; live dictation in `live_tests/dictation.rs`).
- `packages/rune-app/src/composer/speech_tests/live.rs` covers the app's live transcription and its upload fallback against a socket server.
