# Desktop dictation and voice

`packages/rune-app/src/platform/speech/` owns Rune's microphone capture, WAV encoding, TTS playback, live audio and local Hex subprocess integration. `packages/rune-app/src/settings/speech/` owns Settings → Voice and the Voice group of Settings → Providers. The target backend handles API transcription, synthesis and live provider sessions in `packages/server-rs/src/speech/`.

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
- An absent `choice.json` is `Unchosen`: dictation uses the server's transcription service, and the [system's speech input](#system-dictation) when the server has none. An installed Hex with no choice reads as `Api`. `api`, `hex` and `system` are explicit choices, each used as chosen. `system` counts only with `"systemDictation": true`: an unmarked one, as the SAPI engine of the desktop apps sharing this file wrote, reads as an unknown engine and asks for a new choice. `packages/rune-app/src/platform/speech/hex/preference.rs` validates the version, engine and 36-character revision (lowercase hexadecimal characters and hyphens) in a non-symlink regular file of at most 256 bytes. A symlinked, corrupt or unreadable choice yields `PreferenceUnavailable`; an unready selected Hex engine yields `HexNotReady`. Both keep recorded audio off the API path.
- `packages/rune-app/src/settings/speech/device.rs` writes `device-speech/choice.json` atomically under `choices.lock` (15-second stale timeout) with optimistic revision checks. Selecting a verified Hex engine writes the choice without rerunning preparation. Choosing another server provider writes `api` once the server has saved it.
- When the cached route is at least three seconds old, the next read returns it and starts an off-thread probe if one is not already running. On a computer, a read before the first probe finishes yields `PreferenceUnavailable`; a phone reads its file on that first read. Active speech work uses `cancellable_or_shutdown` in `packages/rune-app/src/platform/speech/mod.rs`.
- Rune rereads the choice immediately before audio leaves, for the [live transcription](#live-dictation) and again for an upload, and sends dictation audio only if the fresh read is `api` or absent (`authorize_api_upload` in `packages/rune-app/src/platform/speech/mod.rs`).
- A browser keeps `api` or `system` in local storage (`codenomad.speech.dictationEngine`): `settings/speech/device.rs` writes it, `web_route` in `platform/speech/mod.rs` reads it. Without [speech recognition](#browser-recognition) the route is `Api` whatever is stored.

## Who listens and who reads aloud

[`platform/speech/choice.rs`](../packages/rune-app/src/platform/speech/choice.rs) holds one rule for each.

`listener` serves the composer and [Direct threads](DIRECT_CHANNEL.md#thread-voice):

| Route | Engine |
| --- | --- |
| `HexReady` | Hex |
| `Api` | the server's transcription, when it has one |
| `System` | the [system's speech input](#system-dictation), when the device offers one |
| `Unchosen` | the server's transcription, else the system's speech input; neither while the server's capabilities are loading or unreadable |
| `HexNotReady`, `PreferenceUnavailable` | none |

`voice` serves Direct threads, **Speak message** and Classic conversation: the server's voice when speech synthesis is configured there and supports the playback mode and output format, else the [device's](#system-voices). Choosing **System** under **Playback** makes this device use its own voices whatever the server offers: the choice is the marker file `device-speech/read-with-system`, and the server's `ttsProvider` stays as it is for other clients. While no provider can read aloud, Settings → Voice shows **System**. Once **System** is chosen, Speak message and Classic playback read without waiting for the capabilities; otherwise they wait while these are loading or unreadable. A thread starts reading once that read ends, and uses the device's voice when it failed.

A Direct thread asks for `live` synthesis: a `gpt-realtime-*` voice is then sent as raw PCM while OpenAI makes it, and heard after 400 ms of audio. Other providers, and servers that ignore the field, answer with a whole WAV.

## Where a late dictation result goes

Start dictation in conversation A. While transcription is pending, type a
character and remove it. Compare that with switching to B and back to A.
The composer can look identical in both cases. The first leaves the words
available for manual insertion; the second discards the old result.

At [recording start](../packages/rune-app/src/composer/speech/dictation.rs),
the composer captures two [snapshots](../packages/rune-app/src/composer/speech/guard.rs).
Follow them through [dictation polling](../packages/rune-app/src/composer/speech/poll.rs)
in this order for a successful, nonblank transcription:

1. **Who owns the recording?** `DictationScope` checks the input and picker
   binding identities and the optional workspace/session pair. Rebinding
   A → B → A changes the binding identity. A mismatched scope or leaving
   dictation mode cancels the pending transcription. A scope change also
   clears any recovered transcript from the old scope.
2. **Can the words go straight into the draft?** `DraftSnapshot` compares
   the draft epoch, text, selection, literal spans, attachments and missing
   attachment flag. A matching snapshot permits an insertion attempt.
   A changed draft or blocked insertion sends the words to recovery,
   preserving the user's edits.
3. **Where will a manual insertion land?** Each recovered transcript gets a
   fresh identity. The [banner](../packages/rune-app/src/composer/speech/view.rs)
   passes it to [the insertion handler](../packages/rune-app/src/composer/speech/recovery.rs),
   which checks that the same transcript and scope are still current before
   using the live selection. `try_insert_transcript` trims the words, adds spaces
   beside non-whitespace neighbours as needed and groups the edit for undo.

Use the [gesture fixtures](../packages/rune-app/src/composer/gesture_tests.rs)
to compare typing and deleting a character, moving the caret away and back, and recalling
an older prompt. All three can restore the original appearance while changing
the draft epoch. Conversely, dictating `same` into an untouched `same` at
the end produces `same same`. Repeated words alone are valid.

For an [attachment-only edit](../packages/rune-app/src/composer/speech_tests.rs),
adding `notes.txt` preserves the selection over `Keep me` and places `spoken`
in recovery. In the [cold switch fixture](../packages/rune-app/src/chat/cross_lot_f01_tests/composer_switch.rs),
`spec.txt` is already attached before transcription. After editing and
switching checkouts twice, A's [Send command](PROMPT_DELIVERY.md) carries
`draft A edited` and one file. The late result reaches neither draft.

### Releasing the microphone before the recording is ready

The [deferred capture fixture](../packages/rune-app/src/composer/speech_tests.rs)
releases the microphone and enters Shell mode while the recorder finishes.
The [capture loop](../packages/rune-app/src/composer/speech/dictation.rs)
keeps listening after `Empty`. The recorder queues `Finished` and exits.
The queued audio reaches transcription once, and `preserved during finalization`
appears in recovery. Cancelling before `Finished` leaves the transcription
endpoint untouched.

## Tap, hold, send and cancel

[`composer/speech/gesture.rs`](../packages/rune-app/src/composer/speech/gesture.rs) owns the gesture of the engines that record in the app (Hex, API, the Android and browser recognizers), for the microphone button (pointer, touch, Space and Enter) and the `prompt-dictate` shortcut:

- A press released under 300 ms leaves dictation running; a longer press stops it on release. The button's second press stops on release, the shortcut's on press.
- A release can be lost (a browser keeps it while Cmd is down): a held shortcut never blocks another press.
- A mouse or pen click that leaves dictation running focuses the composer, so Send and Escape reach it. A touch tap leaves focus alone (no on-screen keyboard), and a keyboard tap stays on the button, where Space or Enter stops.
- The shortcut's release reaches the router through `on_key_up` on the shell root ([`shell/render.rs`](../packages/rune-app/src/shell/render.rs)), mounted only while the shortcut is held: Rune's typing fast path is off while a key-up handler is mounted. The press turns **Dictation mode** on, opens Voice settings when setup is missing, and focuses the composer.
- Send while listening or transcribing records the request on the dictation. [`poll.rs`](../packages/rune-app/src/composer/speech/poll.rs) sends only after it has inserted the words; recovery, an error, an empty transcript or a cancelled dictation send nothing.
- Escape cancels before any other Escape action of the composer.
- A recording is cancelled when the window loses focus (which covers Android going to the background), the conversation changes, the composer is hidden, covered by in-window Settings, locked or in Shell mode, or a voice call or a [Direct thread's voice](DIRECT_CHANNEL.md#thread-voice) starts. Keyboard focus moving elsewhere keeps a dictation left running. The capture limit ends it with its words.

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

## System dictation

`system_dictation` in [`platform/speech/mod.rs`](../packages/rune-app/src/platform/speech/mod.rs) names the speech input the device itself offers: Windows voice typing on Windows computers, the on-device recognizer on an Android phone that has one, the browser's speech recognition where it has one, nothing elsewhere. Settings → Voice offers it only where it names one, as **Windows dictation** on Windows and **System** elsewhere.

### Windows voice typing

- [`composer/speech/voice_typing.rs`](../packages/rune-app/src/composer/speech/voice_typing.rs) acts on the release of a click, of Enter or Space, or of the dictation shortcut. It focuses the composer, then sends Win+H once, unless another engine was chosen meanwhile: at least 100 ms after the first try, when the field has the focus and no modifier is held. A [Direct thread's microphone](DIRECT_CHANNEL.md#thread-voice) follows the same rule (`try_shortcut`). From there Windows owns the dictation: it draws its own bar, records, types into the field and handles stop, language and consent.
- [`open_voice_typing`](../crates/codenomad-host-process/src/voice_typing.rs) sends the four key events in one `SendInput` call. While Shift, Ctrl, Alt or a Windows key is held, or another application is in front, it sends nothing; the request is dropped after two seconds.
- Voice typing is Microsoft's [online speech recognition](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f): the voice leaves the device.

### Android recognizer

- [`VoiceRecognizer.kt`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/VoiceRecognizer.kt) creates only `createOnDeviceSpeechRecognizer` (API 31+). Never add a fallback to `createSpeechRecognizer`: it may send audio to a third party. The manifest's `<queries>` entry for `android.speech.RecognitionService` makes the service visible.
- The recognizer owns the microphone. It ends at each pause, so it listens again until the recording is stopped, and stops after `MAX_RECORDING_SECONDS`.
- [`platform/speech/android/recognition.rs`](../packages/rune-app/src/platform/speech/android/recognition.rs) polls it through `VoiceAudio`, which delegates to `VoiceRecognizer`. The capture ends on `CaptureEvent::Heard`, and the words follow a transcription's path to the draft. Partial results feed the [preview](#words-heard-while-recording), joined to the segments already finished.
- The language is the app's selected locale, else the system's. A missing model triggers its download (API 33+) and reports the generic transcription error.
- [`platform/speech/recorded.rs`](../packages/rune-app/src/platform/speech/recorded.rs) transcribes audio the app recorded itself: [`RecordedRecognizer.kt`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/RecordedRecognizer.kt) pipes it to the same on-device recognizer (API 33+), so the app keeps the microphone. The words count only if the recognizer took the audio out of the pipe, bar its last second, which rejects an engine that ignores `EXTRA_AUDIO_SOURCE`.

### Browser recognition

- [`capture/web_recognition.rs`](../packages/rune-app/src/platform/speech/capture/web_recognition.rs) drives `SpeechRecognition` or `webkitSpeechRecognition` (Chrome, Edge, Safari; Firefox has neither) and needs a secure context. The browser owns the microphone and the voice goes to its speech service, or the system's.
- The browser ends a session after a silence or about a minute: the next one starts at once, keeping the words. Five sessions in a row that end within a second without a word end the dictation. It stops after `MAX_RECORDING_SECONDS`, and waits three seconds for the last words.
- `not-allowed`, `service-not-allowed`, `audio-capture`, `network` and other errors end the dictation with a message, the words already heard kept for insertion. No other engine takes over.
- Android's Chrome marks each longer guess of a phrase as final: only the longest one counts there.
- The language is the app's selected locale (`zh-Hans` as `zh-CN`), else the browser's default.
- Direct threads cannot use it: a browser with **System** chosen has no engine there.

## Live dictation

When the configured transcription model is `gpt-live-transcribe` (typed in Providers → Voice), capabilities report `supportsLiveStt` and the server can return the words while the user speaks. The provider side is one Realtime transcription session with a manual commit (`packages/server-rs/src/speech/live_transcription.rs`), at `<STT base URL>/realtime?intent=transcription` over `ws`/`wss`, with the STT key rules of the file route.

The client opens the [live voice upgrade](REMOTE_ACCESS_ADMISSION.md#live-voice-upgrades) with `engine=dictation` (`crates/codenomad-client/src/live_voice/dictation.rs`):

| Client sends | Server sends |
| --- | --- |
| `{"type":"start","sampleRate":8000\|16000\|24000,"language"?,"prompt"?}` | `{"type":"ready"}` once the provider session is configured |
| `{"type":"audio","pcm":"<base64 PCM16 mono>"}`, from the start on | `{"type":"partial","text":...}`: the whole text so far |
| `{"type":"audio-end"}` to finish | `{"type":"final","text":...}`, then close `stopped` |
| `{"type":"stop"}` or closing the socket, to cancel | close; nothing is committed |

A failure closes the socket with a live voice reason (`unconfigured`, `provider-error`, `limit`, ...).

The provider takes 24 kHz only, so the server resamples from the declared rate. It drops words fed faster than real time, so the server sends 100 ms chunks no faster than they were spoken: audio held while the provider connected delays the text by as much. A dictation takes the gateway's setup, inactivity and message limits and at most 120 seconds of audio. Dictations have their own four slots, one per user or device: a new one ends the previous dictation and leaves calls running.

With a live model, `POST /api/speech/transcribe` sends the recording to the file endpoint with `gpt-transcribe`.

### In the app

[`platform/speech/live_transcription.rs`](../packages/rune-app/src/platform/speech/live_transcription.rs) runs beside the recording of an API dictation when the loaded capabilities report `supportsLiveStt`. It rereads the device's engine choice before opening the socket and before each send, so a change of engine closes the socket and the recording follows the upload's rules. It opens at the capture's true rate (the finished recording's when the capture ends before any audio was read), streams what [`capture/tail.rs`](../packages/rune-app/src/platform/speech/capture/tail.rs) reads of the recording, then sends the rest of the finished recording, which holds what the capture drained last. `final` is the transcription and follows the usual path to the draft. Cancelling the dictation closes the socket.

The recording stays whole in memory. The app uploads it through `POST /api/speech/transcribe`, without an error of its own, when the live transcription:

- is refused, closes or fails before `final`;
- cannot take audio, or falls more than the tail's kept audio behind the capture;
- gives no `final` within 10 seconds of the end of the recording, whatever holds it up. The delay covers the server catching up on audio held while the provider connected.

The recording limit is the API one (`API_MAX_PCM_BYTES`), so that the upload can always hold the whole recording.

The browser records WebM with `MediaRecorder`, which this route does not take: it only uploads.

## Words heard while recording

[`composer/speech/partial.rs`](../packages/rune-app/src/composer/speech/partial.rs) keeps the latest `CaptureEvent::Partial` of the current dictation and shows it on one line above the editor, its start giving way to the latest words. It stays while the recording is transcribed and leaves with the dictation: completion, cancellation or a scope change. It never enters the draft or recovery, and it has no live region, so a screen reader does not talk into the microphone. API dictation without [live transcription](#live-dictation) has no preview: audio leaves the device only once the recording stops.

- **Android and browser recognizers**: their partial results, as above. A recognizer or capture that fails leaves these words in recovery.
- **Live transcription**: the server's partial text, until the recording stops.
- **Hex**: [`hex/preview.rs`](../packages/rune-app/src/platform/speech/hex/preview.rs) transcribes the last ten seconds of the recording ([`capture/tail.rs`](../packages/rune-app/src/platform/speech/capture/tail.rs)) through `POST /transcriptions`, one request at a time, each after at least one more second of audio. The fixed window bounds the cost of a long recording. A preview may start Hex, and its failure leaves the process running and ends the previews of that recording. The final transcription sends the whole recording.
- Hex 3.4.0 admits one recording at a time (`429 queue-full` otherwise) and finishes an inference whose caller hung up. `HexService::ask` therefore keeps each request's turn until Hex answers, even once its caller stops waiting. Never send a request to Hex outside it or abort one to make room: the next one is refused, which stops the process. A stop during a preview waits for that window's inference, so a preview answered in more than one second (startup aside) is the last of its recording: the line keeps its words.

## Remote-server windows

- A desktop window connected to a remote server, and a phone, use their own `device-speech/choice.json`: the engine belongs to the device, never to the server. Selecting Hex keeps capture and inference on the desktop, with only the resulting text entering the composer draft. Rune reports failures through the local dictation route.
- Browser clients use the server's manual API dictation path or [their own recognition](#browser-recognition).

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

## Live voice conversation

`packages/server-rs/src/speech/live/contract.rs` defines the wire contract. The user selects Classic (shown as **Dictation and playback**), Gemini Live or OpenAI Realtime. The two realtime engines use the dedicated [voice upgrade](REMOTE_ACCESS_ADMISSION.md#live-voice-upgrades); the target backend supplies their provider configuration, keys and tool declarations (`packages/server-rs/src/speech/config.rs`, `packages/server-rs/src/speech/live/`).

- The gateway fixes the upstream WebSocket destination per provider (`packages/server-rs/src/speech/live/protocol.rs`). It sends the Gemini key as `x-goog-api-key` to `generativelanguage.googleapis.com` and the OpenAI key as `Authorization: Bearer …` to `wss://api.openai.com/v1/realtime`.
- The gateway translates event envelopes while leaving PCM samples unchanged: [Gemini Live](https://ai.google.dev/api/live) (`BidiGenerateContent`) uses 16 kHz PCM input and 24 kHz PCM output; [OpenAI Realtime](https://developers.openai.com/api/docs/guides/realtime-conversations/) (`/v1/realtime`) uses 24 kHz in both directions.
- `packages/rune-app/src/platform/speech/live_audio.rs` handles desktop, Android and Web live audio capture/playback. Windows (`winmm`), macOS and iOS (AudioToolbox) and Android share the workers of `live_audio/native.rs`; Linux pipes the system's recorder and player. Muting ends the current Gemini input stream to flush buffered audio; unmuting resumes PCM frames. Interruption stops queued playback and reports played duration for OpenAI truncation.
- On computers, iOS, Android and Web, [`live_audio/echo.rs`](../packages/rune-app/src/platform/speech/live_audio/echo.rs) runs WebRTC's canceller (`sonora`) on every microphone chunk: the speaker side records what it hands to the device and when, and the microphone side replays it in step, searching up to nearly one second of echo delay. On Web, the canceller uses the `AudioContext` clock and resamples microphone input from the context rate to 16 kHz. On Android and headsets where no echo returns, HMM transparent mode leaves the user's voice untouched after a short initial period; it takes a few seconds of the assistant's voice to activate, until which a user speaking over the assistant is muffled. While muted, the microphone still tunes the canceller but only silence leaves the app.
- On iOS, `ios/VoiceSession.m` holds the app's audio session while a microphone or speaker is open; a phone call that takes it over ends the stream. The `audio` background mode of `scripts/rune/bundle-ios.sh` keeps the call going when the screen locks.
- While `State::on_voice_call` holds (a live conversation, a Direct call or talking in a Direct thread), the display stays on. Outside Android, [`platform/wake_lock.rs`](../packages/rune-app/src/platform/wake_lock.rs) sets the window's hold on each change (`Tx::set_keep_awake`): the idle timer on iOS, the Screen Wake Lock in a browser, which may refuse it, and the display inhibitor on computers, independent of the system-only lease that activity holds. On Android, `VoiceAudio` holds it.
- On Android, `platform/speech/android.rs` drives the Kotlin [`VoiceAudio`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/VoiceAudio.kt) through JNI for calls, dictation and spoken replies. A call uses communication mode with the phone's own echo canceller, headset or loudspeaker, and audio focus. A transient focus loss, or Android silencing the recorder (Android 10+), pauses a call's microphone and speaker until it is over; a permanent loss ends it, and the gateway's inactivity limit ends one that never resumes. Any focus loss ends dictation or a spoken reply. Rune stops `AppSpec::poll` when the activity pauses ([rune#11900](https://github.com/anomalyco/rune/issues/11900)), so the call keeps the screen on and freezes in the background.
- A call outlives its connections. When the network, the provider's time limit (Gemini's `goAway`, OpenAI's `session_expired`), a transient provider error or a silent cut ends one, [`live_voice/resume.rs`](../packages/rune-app/src/composer/live_voice/resume.rs) keeps the microphone open and connects again, sending `start` with a `history` of the transcript that the gateway adds to the instructions (capped at the 15-minute ceiling without human speech). The gateway pings every five seconds so native apps notice a dead link, and a user's or device's new call ends their previous one with `busy`, which never reconnects.
- Structured error handling ([`speech/live/errors.rs`](../packages/server-rs/src/speech/live/errors.rs)) classifies OpenAI errors and failed `response.done` `status_details.error` strictly by `code` and `type`: benign races (`response_cancel_not_active`, `conversation_already_has_active_response`, `input_audio_buffer_commit_empty`, `item_truncate_invalid_item_id`) stay connected up to 3 hits in 30 seconds, transient server errors reconnect (`provider-disconnected`), and fatal errors close with `provider-error`. Gemini Live maps JSON `UNAVAILABLE`, `INTERNAL`, `DEADLINE_EXCEEDED`, `ABORTED`, `RESOURCE_EXHAUSTED` (and HTTP 409/429/500/503/504) and WebSocket close codes other than `1007` to `provider-disconnected`; `1007` closes with `provider-error`.
- Both scopes share the spoken rules in `speech/live/protocol.rs` (no paths, URLs, IDs, hashes or code aloud, one question at a time, brief preamble only before slow tools, ignore ambient noise and ask to repeat when unclear, confirm sent messages only after tool success). OpenAI Realtime configures `prefix_padding_ms: 500` on `server_vad` without modifying `threshold`, `silence_duration_ms`, or enabling `noise_reduction` (pending listening comparison with `sonora` echo cancellation); Gemini Live keeps its default VAD because its `prefixPaddingMs` is a speech-confirmation delay that can clip short replies and barge-in.
- Servers advertising `liveVoiceUpdates` accept optional `context.sessionId` and `memory` (up to 4 KiB) on `start` and emit `{ "type": "waiting", "active": bool }`. [`live_voice/memory.rs`](../packages/rune-app/src/composer/live_voice/memory.rs) holds the last call summary strictly in RAM (4 KiB cap, 45-minute TTL, scoped by `(server, server_identity, workspace/session)` or Direct, cleared on context switch or app close) and sends it on callback via `recall()` without suppressing greetings or initial waiting Direct threads.
- Four tools form the full provider interface of a session call ([Direct calls](DIRECT_CHANNEL.md#voice-call) have their own, run by the server): `get_session_status`, `get_last_reply`, `get_recent_errors`, and `send_to_agent`. `get_last_reply` takes up to 2,000 characters from the newest completed assistant row in Rune's unfiltered message list. It joins nonblank text parts or falls back to the row body. This can return text hidden by transcript filters or an empty string for a tool-only row with an empty body (`packages/rune-app/src/composer/live_voice.rs`, `packages/rune-app/src/chat/transcript.rs`). `get_recent_errors` returns up to three recent errors of 500 characters each. `send_to_agent` submits a user message through the active session's normal delivery and permission rules without attachments.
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

## Qualification

Record the OS release/distribution and architecture, engine, input language, and whether the check used simulated replies, a local audio clip or a live microphone. Run EN and FR separately. For a prepared local Hex engine, verify offline inference, cancellation and idle shutdown; for live voice, qualify with real provider keys and a physical microphone separately from simulated tests.

Unit test sources:
- `packages/rune-app/src/platform/speech/mod.rs`, `packages/rune-app/src/platform/speech/hex/mod.rs` and `packages/rune-app/src/settings/speech/device.rs` cover routing, artifact identity and preference writes.
- `packages/rune-app/src/platform/speech/capture/web_recognition.rs` covers the browser's word assembly, restarts and errors.
- `packages/server-rs/src/speech/tests.rs` and `packages/server-rs/src/speech/live_tests.rs` (STT/TTS routes and live voice gateway envelopes; live dictation in `live_tests/dictation.rs`).
- `packages/rune-app/src/composer/speech_tests/live.rs` covers the app's live transcription and its upload fallback against a socket server.
