# Conversation

Compared with `docs/screenshots/newSession.png`.

- An empty conversation has no logo: `cn.theme` does not hold it.
- While an answer streams, its words appear by batches, about ten a second; the Rust application reveals them little by little in between (13 and 104 frames a second in `MEASURES.md`, for 2.5 and 98 % of a core).
- A notch of the wheel glides in the conversation only, not in the code of its cards nor in the Files and Git panels: each holds a `cn.richtext.Doc` of its own.
- Reading aloud is absent on macOS, where `cn.host.audio` plays nothing yet: see `host.md`.
- The conversation mode that reads each new answer by itself (`promptInput.conversationMode`) is missing.

## Differences for Pascal to judge

The Rust application shows nothing in the conversation in these two cases: it keeps the error for the voice assistant only.

- An answer the provider refused or that failed, even empty, ends with an "Error" line (`toolCall.status.error`) and the provider's message.
- An answer cut by Stop ends with "Interrupted" (`sessionList.status.interrupted`).
