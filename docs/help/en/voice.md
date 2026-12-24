# Dictation, playback and voice conversation

Use voice features in a desktop client, a supported browser or the mobile apps.

## Set up Voice {#configure}

Register a voice provider in **Settings → Providers → Voice**, then choose it in **Settings → Voice**. On desktop this is the native Settings window, including for saved remote projects. In a browser, Settings is inside the main view, and microphone capture requires a secure context.

1. In **Providers**, expand **Voice**. In the list, choose **OpenAI** (transcribes, reads aloud, converses), **Gemini** (converses) or **Compatible service** (another service with an OpenAI-compatible speech API), then **Connect**. OpenAI and Gemini ask for the **API key**; a compatible service asks for its name, base URL, key and models. Select **Continue**. The group needs no open project.
2. In **Voice**, in the **Dictation** list, choose a provider that transcribes, or [Hex, Windows dictation or System](#desktop-dictation) where offered.
3. In the **Playback** list, choose a provider, or **System** for the device's own voices on Windows and Android, a choice kept on this device. Optionally type a **Default voice** (empty keeps the provider's own) and **Save**. **Playback mode** and **Output format** follow, except while **System** reads.

Selectors save as soon as you choose. Each list offers what works, plus the current choice. The **+** beside it (**Add a voice provider**) opens the group. A problem is written under its row.

Providers, keys and choices belong to the connected CodeNomad server configuration, not the selected project or OpenCode provider connection. Other clients sharing it use them. A connected service shows what it does (**Dictation · Playback · Conversation**), or **Model required**; the pencil changes its models and key. A key is never sent back: a blank key field keeps the saved value. A key is used only with the **Base URL** it was saved with, so changing the URL without entering the key again clears it. The trash (**Remove**) deletes a saved key or a compatible service; a key **Configured from environment variables** shows a lock instead.

The backend can also use `OPENAI_API_KEY`, only with `OPENAI_BASE_URL` (OpenAI's address when unset). Clearing a saved key does not remove that environment credential; change the environment at the backend and restart it to remove it. Keys and models saved by an earlier version appear there as providers. The first change saves them in this form, and an older CodeNomad using the same configuration no longer finds them.

| Setting | Meaning / default |
| --- | --- |
| Base URL | API root of a compatible service, such as `https://api.openai.com/v1`. Input uses `audio/transcriptions`; output uses `realtime` (WebSocket, WAV) for `gpt-realtime-*` models and `audio/speech` for other TTS models. |
| Transcription model | Default `gpt-transcribe` for OpenAI. Leave blank on a compatible service that does not transcribe. |
| Speech model | Default `gpt-realtime-2.1-mini` for OpenAI. Leave blank on a compatible service that does not read aloud. |
| Conversation model | Required for Gemini Live (**Gemini**) and OpenAI Realtime (**OpenAI**). Filled in while the provider has no saved key. |
| Default voice | Provider voice identifier; default `alloy`. Each provider keeps its own. |
| Streaming | Default. Begins playback as audio arrives, when provider and browser support the selected format. |
| Buffered | Waits for the complete audio response before playing. |
| Output format | `mp3`, `wav`, `opus` or `aac`; default `mp3`. Compatibility varies by browser/provider. |

These are requests to the configured service, not a guarantee that every compatible endpoint implements every model, voice or format.

## Test input and output {#test}

1. Choose **Test API input**, grant microphone permission, speak, then **Stop recording**. Check the returned transcription.
2. Choose **Test playback** to hear the sample; **Stop sample** ends it. Save a changed voice first.

**Test API input** shows while a voice provider takes your dictation, and sends it the audio. It does not send a conversation prompt. The provider may charge for these tests.

## Dictate a prompt {#dictate}

1. Keep **Prompt voice input** enabled in **Voice** (it is on by default).
2. In **More actions**, check **Dictation mode** (checking either voice mode switches directly to it and shows its button next to **More actions**).
3. Use the same composer microphone next to **More actions** for local and saved remote projects. Tap it to start hands-free dictation and tap it again to stop, or hold it, speak, then release; Space and Enter do the same while it has focus. `Mod+Shift+D` ([Dictate](shortcuts.md#renderer-defaults)) works the same way from anywhere in the conversation and turns **Dictation mode** on. Allow microphone access when prompted. `Escape` cancels; so does switching conversations, leaving the window or closing the composer. With **Windows dictation**, click the button or press the shortcut once instead of holding it. With **Hex (local)** or a phone's speech recognition, a line above the message box shows the latest words while you speak; the text enters the draft after you stop. A voice provider shows nothing before you stop. On a slow computer, the Hex line stops updating; the whole recording is still transcribed.
4. Review the text. It replaces the original selection only if the draft and selection are unchanged; otherwise choose **Insert transcript** in normal mode or **Discard transcript** before dictating again. To send at once, press your send key or select **Send** while CodeNomad is listening: the words join the draft and the message is sent. If they cannot be inserted, nothing is sent. Otherwise dictation never sends the prompt.

Local Hex recordings stop at 120 seconds. API recordings stop automatically at the request size limit (about 49 seconds for desktop WAV capture, or up to 120 seconds within the browser size budget) and transcribe automatically.

### Choose an engine on this device {#desktop-dictation}

In **Settings → Voice → Dictation** of the desktop app or the Android app, open the **Dictation** list. It offers the registered providers that transcribe, **Hex (local)** once activated, the device’s own dictation (**Windows dictation** on Windows, **System** on Android) and your current choice. These and **Hex (local)** apply across projects on this device; the chosen provider is also saved on the server, for its other clients. Until you choose, dictation uses the server's transcription service, or the device’s own dictation when there is none.

**Windows dictation**, on Windows, and **System**, on phones with Android 12 or newer and on-device speech recognition, are the device’s own speech input.

- **Windows:** click the composer microphone. CodeNomad puts the cursor in the composer and opens Windows voice typing (Windows + H), which shows its own bar, types the words there and handles stopping and language. It uses [online speech recognition](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f): your voice is sent to Microsoft.
- **Android:** tap the microphone to start and again to stop, or hold it and release, to get the text. No API key is needed and the audio stays on the phone. It listens in the app's language, or the system's. If the phone lacks that language, dictation fails and, on Android 13 or newer, asks the phone to download it; try again once installed.

- If your saved engine is unavailable, choose **Hex (local)** if offered, or a voice provider. On Intel Macs and Macs running versions before macOS 15, use a voice provider. A **System** choice saved by an earlier desktop app counts as unavailable.
- **Dictation** shows the remaining download size, per component and in total, before you choose **Activate Hex**. Activation verifies and reuses compatible files, downloads what is missing, and selects Hex when ready. Use **Cancel Hex activation** to stop or **Resume Hex activation** when offered. Failure or cancellation keeps your previous engine. Selecting ready **Hex (local)** starts no download.
- Hex is offered on eligible Windows x64/arm64, Apple silicon with macOS 15+, and Linux x64/arm64 with glibc 2.36+ and the libraries required by Hex. Intel Macs and Linux systems with older glibc or musl are ineligible. The engine and models are separate from the CodeNomad installer; no terminal or API key is needed.

Ubuntu 24.04 meets the glibc requirement; Ubuntu 22.04 does not. Hex detects the spoken language from [Parakeet’s supported languages](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), which include English and French. This list is independent of the app language.

Hex loads its model in the background when you start recording and keeps it ready for three minutes after the last dictation.

In a desktop project tab, use the composer's microphone for local or remote projects. **Hex (local)** transcribes offline on this device, including for a WSL project. A voice provider receives the recording through the selected project's backend. The transcript returns to the composer for review.

## Read messages aloud {#playback}

1. Use **Speak message** on a message, or the same action on a tool call, when TTS is available. Without speech synthesis on the server, Windows and Android read with the device's voice.
2. Use **Stop playback** on the same control to end it; starting another reading stops the current one.
3. Change the voice, mode or format in **Voice**, or the model in **Providers → Voice**, for subsequent requests.

Playback uses CodeNomad's text projection, not a narrated screenshot: binary/image bytes and permission receipts are not speech content. It does not run a prompt or change the selected OpenCode model.

## Voice conversation {#conversation}

In a saved server's session, Gemini Live and OpenAI Realtime run on that server with its provider settings and keys, using the engine selected on this device; each saved server asks for its own consent.

In the **Conversation** list, choose an engine. **Gemini Live** and **OpenAI Realtime** are listed once their provider has a key and a **Conversation model**:

- **Dictation and playback** needs only a voice: the server's [playback](#playback) in a supported format or, without it, the device's voice on Windows and Android. In **More actions**, check **Conversation mode**, then use the speaker button next to **More actions** to start or stop it. CodeNomad reads the completed `spoken` summary of each reply in the active main session. The mode applies to the project tab until you uncheck it or reload.
- **Gemini Live** uses the **Gemini** provider and **OpenAI Realtime** the **OpenAI** one, each with its key and **Conversation model**. Optionally set **Voice** and **Save**. Open the target session, check **Conversation mode** under **More actions**, activate the speaker button next to **More actions**, and choose **Agree and start** when the provider consent dialog appears. Allow microphone access.

If the provider becomes unavailable while the consent dialog is open, choose **Voice settings** to open the **Conversation** card.

The live voice model can read the fixed session's status, latest visible reply and recent errors. It has no file access. When you ask it to send a request to the agent, it sends it directly as a user message, without on-screen confirmation. The [conversation's permission mode](permissions.md#conversation-mode) and normal question handling still apply.

The server allows one live conversation at a time per signed-in user, or per paired device with Remote Control. Use **Stop** to end audio and keep the transcript open. CodeNomad keeps the live transcript in memory until its window closes; requests sent to the agent remain ordinary session messages. Starting another one ends the first. Live voice also ends after two minutes without speech, when the target changes or when you close the window. After a network cut, for instance from Wi-Fi to 4G, it reconnects by itself and continues. There is no provider fallback.

With OpenAI Realtime, **Interrupt reply** stops playback and requests cancellation of the current reply. With Gemini Live, **Stop playback** only silences the reply on this device; Gemini can continue generating it and send requests to the agent.

### Talk in a Direct thread {#direct-talk}

Open a thread in **Direct**, tap the microphone in the reply field and speak. After a short silence your words are sent to the agent exactly as you said them, and each new message of the thread is read aloud; speaking pauses the reading. After a mere noise it resumes; your words skip the rest of the message being read, and the following ones wait until yours are sent. Tap the microphone again to end. Leaving the thread or starting another voice feature, including a call, also ends it; words not yet sent stay in the thread’s reply field. `Escape` first drops words not yet sent, then stops the reading. With Windows voice typing, see below.

No conversation engine is involved. Your [dictation engine](#desktop-dictation) takes your words, as in the composer; with **System** dictation, a phone needs Android 13 or later. Messages are read with the server's [playback](#playback) voice, or with the device's voice on Windows and Android when the server has none. If nothing can take your words, the Voice settings open.

With **Windows dictation**, the microphone puts the cursor in the reply field and opens Windows voice typing, which types your words there: press Enter to send them, and close voice typing from its own bar. New messages are still read aloud. A loudspeaker may be typed into the field, so prefer headphones; nothing new is read while the field holds unsent text.

### Call from Direct {#direct-call}

In **Direct**, choose **Start a voice call** to go through your threads by voice: the assistant tells you what is waiting, announces new messages as they arrive without cutting you off, and sends the answers you dictate, without on-screen confirmation. The call uses the engine selected in **Conversation**, or the provider that has an API key when **Dictation and playback** is selected. It continues when you change tab or close **Direct**, until you choose **End the call** or a limit above is reached. It can also fill in an agent's question form: it asks the questions one by one, then sends your choices once you confirm them. In the Android app, the screen stays on during a call; locking the phone or switching to another app pauses it.

It also reaches your other conversations: ask for a status, the last reply or recent errors, or dictate a request, sent without on-screen confirmation. “It” means the conversation open on screen, and the call follows when you open another; with none open, name the conversation. Each conversation keeps its permission mode, and the call cannot approve permissions. Instead of the session details, Google or OpenAI receives the titles and messages of your Direct threads and the titles, folders, status, last replies and recent errors of your conversations; the app asks you to agree first. With a server that does not offer this, the call covers Direct threads only.

## Data flow and privacy {#privacy}

**Hex (local)** keeps audio on this device and never falls back to the API. With **Windows dictation**, Windows voice typing sends your voice to Microsoft's online service and CodeNomad records nothing; with **System** on Android, the audio stays on the phone. With a voice provider, microphone audio travels through the CodeNomad server to the configured transcription endpoint. Text selected for synthesis travels through that backend to the configured TTS endpoint; returned audio plays on the client. API keys stay server-side and are not returned as saved values to the settings form.

With **Gemini Live** or **OpenAI Realtime**, Google or OpenAI receives microphone audio and the project name, branch, worktree, session title and status. The provider can also receive the text of the latest visible agent reply and recent errors. The selected provider may bill your account for usage.

Use a provider you trust with what you dictate, read or share. OpenCode credentials do not authorize voice services automatically. See [Security](security.md) before exposing a server to other users.
