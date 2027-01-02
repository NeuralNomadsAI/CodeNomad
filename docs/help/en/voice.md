# Dictation, playback and voice conversation

Speak instead of typing, have replies read aloud, or talk with a voice assistant. On desktop and mobile, the device can read replies aloud without an API key. Windows, Android and some browsers also offer system dictation. To talk with an agent in a thread or by phone-style call, see [Direct](direct.md#talk).

## Set up Voice {#configure}

A voice provider is a service that writes down your words, reads text aloud or converses.

1. Open **Settings → Providers**, expand **Voice**, choose **OpenAI**, **Gemini** or **Compatible service**, then **Connect**.
2. Enter the **API key**. A compatible service also asks for a name, base URL and models. Choose **Continue**.
3. In **Settings → Voice**, choose what to use under **Dictation**, **Playback** and **Conversation**.

**OpenAI** can do all three. **Gemini** converses only. A compatible service is any other service with an OpenAI-compatible speech API.

### Details and limits {#provider-details}

- Providers and keys are saved on the CodeNomad server, so every app connected to it shares them. No project needs to be open.
- A saved key is never shown again; leave the field blank to keep it. A key only works with the **Base URL** it was saved with: if you change the URL, enter the key again.
- The server can also use the `OPENAI_API_KEY` variable. It sends that key only to the address in `OPENAI_BASE_URL`, or to OpenAI when that variable is not set.
- OpenAI defaults: `gpt-transcribe` to transcribe, `gpt-realtime-2.1-mini` to read aloud, voice `alloy`. **Conversation** needs a **Conversation model**; one is suggested when you connect.
- For a compatible service, leave a model blank if it cannot do that job. `gpt-realtime-*` speech models use `realtime`; other speech models use `audio/speech`.
- A compatible service does not necessarily support every model, voice or format.

## Test input and output {#test}

- **Test API input**: speak, then **Stop recording**, and check the text. Nothing is sent to an agent.
- **Test playback**: hear a sample. Save a changed voice first.

The provider may charge for these tests.

## Dictate a prompt {#dictate}

1. In a conversation, open **More actions** and check **Dictation mode**. A microphone appears next to it.
2. Tap it to start and tap again to stop, or hold it while you speak. `Ctrl+Shift+D` (`Cmd+Shift+D` on macOS) does the same.
3. Check the text, then send it. Dictation does not send it for you, unless you press your send key while it is still listening.

Press **Esc** to cancel. Changing conversation or leaving the window also cancels the recording, while **Dictation mode** stays selected across conversations, tabs and restarts until you turn it off. In a browser, the microphone needs [HTTPS](mobile.md#secure-context).

### Details and limits {#dictate-details}

- **Prompt voice input** in **Settings → Voice** (on by default) controls whether dictation is offered.
- If you edit the draft while the words are being written down, choose **Insert transcript** or **Discard transcript**.
- With Hex, or a phone's or browser's speech recognition, the latest words appear above the message field while you speak.
- A recording stops after 120 seconds, or about 49 seconds when a voice provider is used in the desktop or mobile apps.

### Choose an engine on this device {#desktop-dictation}

In **Settings → Voice → Dictation** of the desktop or Android app, or in a browser with speech recognition, pick who writes your words. Until you choose, the server's provider is used, or the device's or browser's own dictation if there is none.

| Engine | Where your voice goes |
| --- | --- |
| A voice provider | Through the CodeNomad server to that service. |
| **Hex (local)**, on computers | Stays on this computer. |
| **Windows dictation** | To [Microsoft's online speech recognition](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f). |
| **System**, on Android 12 or later with on-device recognition | Stays on the phone. |
| **System**, in a browser with speech recognition | To the browser's or system's speech service. |

In the desktop and mobile apps, OpenAI can show your words while you speak: in **Settings → Providers**, enter `gpt-live-transcribe` as its **Transcription model**. It costs more per minute than `gpt-transcribe`, and your voice is sent as you speak, even if you then cancel.

**System** needs a browser with speech recognition (`SpeechRecognition`), such as Chrome, Edge or Safari. Firefox has none: it uses the server's provider.

Hex works offline. Choose **Activate Hex** after checking the download size shown. You can cancel and resume the activation.

#### Details and limits {#engine-details}

- Hex needs Windows (x64 or arm64), macOS 15 or later on Apple silicon, or Linux (x64 or arm64) with glibc 2.36 or later, such as Ubuntu 24.04. It detects [the language you speak](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), whatever the app's language, and stays loaded for three minutes.
- **Windows dictation**: click the microphone once. Windows shows its own bar and handles stop and language.
- **System** listens in the app's language, or the phone's or browser's. If a phone lacks the language, Android 13 or later is asked to download it; try again once installed.
- If your saved engine is unavailable, choose another one.

## Read messages aloud {#playback}

Choose **Speak message** on an agent's reply, and **Stop playback** to end it.

The server's provider reads, when it can. Otherwise the desktop and mobile apps use the device's voice. To always use the device's voice, choose **System** under **Settings → Voice → Playback**. On Linux, that voice is [espeak-ng](https://github.com/espeak-ng/espeak-ng): install it first, for example with `sudo apt install espeak-ng`. To let system voice and system dictation follow your system or browser instead of the interface language, turn on **Settings → Advanced → Use system regional settings**.

For a provider you can also set the **Voice**, **Playback mode** (**Streaming**, the default, starts as audio arrives; **Buffered** waits for all of it) and **Output format** (MP3, the default, WAV, Opus or AAC).

## Voice conversation {#conversation}

Talk about the conversation you are in. Choose one in **Settings → Voice → Conversation**:

- **Dictation and playback**: you dictate, and a short spoken summary of each reply is read to you. It needs only a playback voice.
- **Gemini Live** or **OpenAI Realtime**: a live assistant listens and answers. It needs that provider's key and a **Conversation model**.

Then, in the conversation:

1. Open **More actions** and check **Conversation mode**. It stays selected across conversations, tabs and restarts until you turn it off.
2. Use the button that appears next to **More actions** to start.
3. For a live assistant, choose **Agree and start** and allow the microphone.

The live assistant knows the conversation's status, last reply and recent errors, but cannot read your files. It sends your requests to the agent without asking you to confirm them. The [permission mode](permissions.md#conversation-mode) still applies.

### Details and limits {#conversation-details}

- A live conversation announces when the agent finishes, fails, or needs a permission or question answered. It ends after two minutes without speech, paused while the agent works up to 15 minutes without speech, when you change conversation or tab, or when you close the window. After a network cut or transient provider error it reconnects by itself.
- The app keeps a short summary of the previous call in memory for up to 45 minutes within the same conversation (never saved to disk, cleared when you switch conversation or close the app).
- One live conversation at a time per user or paired device. Starting one ends the other.
- **Interrupt reply** (OpenAI) cancels the answer. **Stop playback** (Gemini) only silences it here: Gemini may continue and still send requests.
- On a saved remote server, the server's providers are used, and each server asks for your agreement.

### Talk in a Direct thread {#direct-talk}

See [Talk to an agent](direct.md#talk).

### Call from Direct {#direct-call}

See [Call to go through your threads](direct.md#voice-call).

## Data flow and privacy {#privacy}

- Dictation: see [where your voice goes](#desktop-dictation) for each engine.
- Playback: the text goes through the CodeNomad server to the provider, unless the device reads it.
- Live conversation: Google or OpenAI receives your audio, the project name, branch, worktree, conversation title and status, and possibly the last reply and recent errors. For calls, see [Direct](direct.md#voice-call-details).

API keys stay on the server. Providers may charge your account. See [Security](security.md) before giving others access to your server.
