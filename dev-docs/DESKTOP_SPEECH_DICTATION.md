# Desktop dictation

Part of [DESKTOP_SPEECH.md](DESKTOP_SPEECH.md).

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
- A recording is cancelled when the window loses focus (which covers Android going to the background), the conversation changes, the composer is hidden, covered by in-window Settings, locked or in Shell mode, or a voice call or a [Direct thread's voice](DIRECT_CHANNEL_VOICE_UI.md#thread-voice) starts. Keyboard focus moving elsewhere keeps a dictation left running. The capture limit ends it with its words.
- The selected composer voice mode (**Dictation mode** or **Conversation mode**) is persisted under `composerVoiceMode` in `state.yaml` (`Owner::State`) and preserved across conversation switches, session close, tab switches, and restarts without auto-starting recording or a live call.

## System dictation

`system_dictation` in [`platform/speech/mod.rs`](../packages/rune-app/src/platform/speech/mod.rs) names the speech input the device itself offers: Windows voice typing on Windows computers, the on-device recognizer on an Android phone that has one, the browser's speech recognition where it has one, nothing elsewhere. Settings → Voice offers it only where it names one, as **Windows dictation** on Windows and **System** elsewhere.

### Windows voice typing

- [`composer/speech/voice_typing.rs`](../packages/rune-app/src/composer/speech/voice_typing.rs) acts on the release of a click, of Enter or Space, or of the dictation shortcut. It focuses the composer, then sends Win+H once, unless another engine was chosen meanwhile: at least 100 ms after the first try, when the field has the focus and no modifier is held. A [Direct thread's microphone](DIRECT_CHANNEL_VOICE_UI.md#thread-voice) follows the same rule (`try_shortcut`). From there Windows owns the dictation: it draws its own bar, records, types into the field and handles stop, language and consent.
- [`open_voice_typing`](../crates/codenomad-host-process/src/voice_typing.rs) sends the four key events in one `SendInput` call. While Shift, Ctrl, Alt or a Windows key is held, or another application is in front, it sends nothing; the request is dropped after two seconds.
- Voice typing is Microsoft's [online speech recognition](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f): the voice leaves the device.

### Android recognizer

- [`VoiceRecognizer.kt`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/VoiceRecognizer.kt) creates only `createOnDeviceSpeechRecognizer` (API 31+). Never add a fallback to `createSpeechRecognizer`: it may send audio to a third party. The manifest's `<queries>` entry for `android.speech.RecognitionService` makes the service visible.
- The recognizer owns the microphone. It ends at each pause, so it listens again until the recording is stopped, and stops after `MAX_RECORDING_SECONDS`.
- [`platform/speech/android/recognition.rs`](../packages/rune-app/src/platform/speech/android/recognition.rs) polls it through `VoiceAudio`, which delegates to `VoiceRecognizer`. The capture ends on `CaptureEvent::Heard`, and the words follow a transcription's path to the draft. Partial results feed the [preview](#words-heard-while-recording), joined to the segments already finished.
- The language is [`speech_locale`](DESKTOP_SPEECH.md), else the system's. A missing model triggers its download (API 33+) and reports the generic transcription error.
- [`platform/speech/recorded.rs`](../packages/rune-app/src/platform/speech/recorded.rs) transcribes audio the app recorded itself: [`RecordedRecognizer.kt`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/RecordedRecognizer.kt) pipes it to the same on-device recognizer (API 33+) at a capped 4x real-time pace, waits briefly for the pipe to drain and callbacks to settle before sending EOF, and promotes any unfinalized partial segment on clean session end, so the app keeps the microphone without overflowing the recognizer's queue or dropping trailing clauses. The words count only if the recognizer read from the pipe and left at most 1.5 s of closing quiet unread, which rejects an engine that ignores `EXTRA_AUDIO_SOURCE`.

### Browser recognition

- [`capture/web_recognition.rs`](../packages/rune-app/src/platform/speech/capture/web_recognition.rs) drives `SpeechRecognition` or `webkitSpeechRecognition` (Chrome, Edge, Safari; Firefox has neither) and needs a secure context. The browser owns the microphone and the voice goes to its speech service, or the system's.
- The browser ends a session after a silence or about a minute: the next one starts at once, keeping the words. Five sessions in a row that end within a second without a word end the dictation. It stops after `MAX_RECORDING_SECONDS`, and waits three seconds for the last words.
- `not-allowed`, `service-not-allowed`, `audio-capture`, `network` and other errors end the dictation with a message, the words already heard kept for insertion. No other engine takes over.
- Android's Chrome marks each longer guess of a phrase as final: only the longest one counts there.
- The language is [`speech_locale`](DESKTOP_SPEECH.md) (`zh-Hans` as `zh-CN`), else the browser's first preferred language.
- Direct threads cannot use it: a browser with **System** chosen has no engine there.

## Live dictation

When the configured transcription model is `gpt-live-transcribe` (typed in Providers → Voice), capabilities report `supportsLiveStt` and the server can return the words while the user speaks. The provider side is one Realtime transcription session with a manual commit (`packages/server-rs/src/speech/live_transcription.rs`), at `<STT base URL>/realtime?intent=transcription` over `ws`/`wss`, with the STT key rules of the file route.

The client opens the [live voice upgrade](REMOTE_ACCESS_HTTPS_AND_LOCAL.md#live-voice-upgrades) with `engine=dictation` (`crates/codenomad-client/src/live_voice/dictation.rs`):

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
