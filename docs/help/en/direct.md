# Direct

Direct is where agents write you short messages and questions, so you do not have to read whole conversations. Answer by typing or by voice, in CodeNomad or from Telegram, Discord or Slack.

## Read your threads {#threads}

Open **Direct** from the top bar, or from its menu on a narrow screen. On phones, Direct fills the screen so you can switch between threads without returning to the coding view. Each thread belongs to one conversation. Use the search field to filter by agent, title, project folder or latest message, and **Needs reply** shows how many threads wait for a question or a decision. Inside a thread, a badge beside **Back** counts unread messages in other threads, and the header button opens that thread's conversation.

## Start a thread {#start-thread}

Ask the agent in its conversation, for example: "Send me your results on Direct." The thread then appears in **Direct**. A question the agent asks you with a form also appears there.

## Reply {#reply}

Open the thread, write your answer and press Enter. It reaches the agent even while it is working: compatible running tools move to the background without being cancelled so the agent answers in Direct first before continuing. You can also choose one of the answers it offers, or fill in its question form.

To send images or files, paste them, drop them or use the paperclip: up to 10 files and 20 MiB in total.

Permissions are not approved from a thread: [approve them in the conversation](permissions.md#permission-decisions).

### Details and limits {#reply-details}

- If a message shows **Failed**, choose **Retry**. Without that button, attach the files again and send the message again.
- CodeNomad keeps up to 128 threads and 200 messages per thread. The oldest ones are removed.
- To be alerted on your phone, turn on **Direct messages** under [Push notifications](settings.md#notifications).

## Talk to an agent {#talk}

Open a thread, tap **Talk to the agent** and speak. After a short silence your words are sent as you said them. The agent's new messages are read aloud, and speaking pauses the reading. Tap again to stop. Leaving the thread also stops.

No voice assistant sits between you and the agent. This uses your [dictation engine](voice.md#desktop-dictation) and [playback voice](voice.md#playback).

### Details and limits {#talk-details}

- In a thread, **System** dictation needs Android 13 or later on a phone, and does not work in a browser.
- With **Windows dictation**, Windows types your words into the reply field: press Enter to send them. Use headphones, or your loudspeaker may be typed too. Nothing new is read while the field holds unsent text.
- **Esc** drops words not sent yet, then stops the reading.

## Call to go through your threads {#voice-call}

Choose **Start a voice call**. The voice assistant tells you what is waiting, announces new messages and sends your spoken answers. It can fill in a question form with you, and sends your choices once you confirm them.

The call also reaches your other conversations: ask for their status, last reply or recent errors, or give them a request. If you say "it", the assistant takes it to mean the conversation open on screen.

The assistant sends messages without asking you to confirm them. It cannot approve permissions.

The call needs **Gemini Live** or **OpenAI Realtime**, [set up in Voice](voice.md#conversation). It continues while you change tab or close **Direct**, until you choose **End the call**.

### Details and limits {#voice-call-details}

- The call announces new Direct messages as well as when a followed conversation finishes, fails, or waits for a permission. It ends after two minutes without speech, paused while a tracked agent works up to 15 minutes without speech. Starting another voice conversation ends it.
- The app keeps a short summary of the previous call in memory for up to 45 minutes on the same server (never saved to disk, cleared when you change server or close the app).
- While CodeNomad is on screen, a call keeps the screen on (a browser may refuse). In the iPhone and iPad app, the call goes on when the screen locks. In the Android app, locking the phone or switching apps pauses the call.
- Google or OpenAI receives your audio, your Direct threads and their messages, and your conversations' titles, folders, status, last replies and recent errors. The app asks you to agree first, and your account may be charged.

## Answer from Telegram, Discord or Slack {#chat-apps}

Link a thread to a chat app to get its messages there and answer from anywhere. Your computer must stay on with CodeNomad running; its window can be closed. No public address or open port is needed.

On that computer or a [paired device](remote-control.md#start-and-pair):

1. Open **Settings → Chat** and expand [Telegram](#telegram), [Discord](#discord) or [Slack](#slack).
2. Create the bot, paste its token and choose **Verify and save**.
3. Choose **Create pairing code** and send the code to the bot.
4. Under **Linked Direct threads**, pick a **Direct thread** and choose **Link thread**. **Send test** checks it.

To send new threads to your default chat or channel automatically, turn on **Auto-mirror new Direct threads** under **Advanced** and choose that chat there.

### Telegram {#telegram}

Choose **Open BotFather** and create a bot with `/newbot`. Use a bot for this CodeNomad only. To pair, scan the QR code, choose **Open in Telegram**, or send `/pair <CODE>` from your own account. **Create dedicated Telegram topic** gives each thread its own topic.

### Discord {#discord}

Choose **Open Discord Developer Portal** and create a bot. Send `!pair <CODE>` in a direct message or a private channel with it.

### Slack {#slack}

Choose **Open Slack Apps** and create an app with Socket Mode enabled. Paste both **Bot token (xoxb-)** and **App-level token (xapp-)**. Send `pair <CODE>` in a direct message with the app. **Create dedicated Slack thread** gives each CodeNomad thread its own Slack thread.

### Answering there {#chat-answers}

Reply to the agent's message or tap its buttons. If the bot cannot tell which thread you mean, reply to one of its messages (in Slack, inside the agent's thread). The bots take text only.

A question form is asked one question at a time. To type your own answer, reply to the question's message, or choose **Other answer…** and then send it. Some forms, such as those with conditional fields, must be answered in CodeNomad. Permissions and Missions decisions waiting for you are answered only in CodeNomad.

### Details and limits {#chat-limits}

- A pairing code works once, for ten minutes and ten attempts. Only the account that used it is accepted.
- Tokens are protected by Windows encryption or the macOS Keychain. On Linux, they are in a file only your user can read.
- To cut access at once, open **Advanced** and choose **Unpair**, **Remove bot** or, for Slack, **Remove app**.
