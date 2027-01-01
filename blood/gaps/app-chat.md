# Conversation

Compared with `docs/screenshots/newSession.png`.

- An empty conversation has no logo: `cn.theme` does not hold it.
- Reading aloud is absent on macOS, where `cn.host.audio` plays nothing yet: see `host.md`.
- The conversation mode that reads each new answer by itself (`promptInput.conversationMode`) is missing.

## Differences for Pascal to judge

The Rust application shows nothing in the conversation in these two cases: it keeps the error for the voice assistant only.

- An answer the provider refused or that failed, even empty, ends with an "Error" line (`toolCall.status.error`) and the provider's message.
- An answer cut by Stop ends with "Interrupted" (`sessionList.status.interrupted`).
