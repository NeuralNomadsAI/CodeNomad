# Sessions (`server/sessions`)

## Waiting for another area

These functions are ready and tested here, without the caller they need:

- OpenCode proxy: `Fence.enter_write`/`leave_write` around each write to a conversation, `Forks.begin`/`end` and `is_long_write` around a copy or a removal, `media.defer_list` on a list of messages when `media.wants_deferred`, `Receipts.prepare`/`confirm` around an answer given here, `permissions.refresh` before a send, `observe_copy` on the answer to a fork.
- Extensions: `images`, `images_conversation` and `panel_directory` for panel scripts.
- Agent tools: `search.call` answers `session_search`; `search.DEFINITION` declares it.
- Tool link: a window read with the placement header does not tell it which folder is on screen (`tool_link::shown`).

## Differences

- A list of messages is rewritten once whole, in memory, where the Rust server rewrites it as it arrives (`media_stream/`).
- Reading a goal or an image does not stop when the client leaves, only at its deadline.
- Permission receipts take one lock for all conversations, and each event is handled in turn.
- Message IDs with equal ranks sort by `collate`, the ASCII rules of ICU's root collation. OpenCode's IDs are ASCII. Unblocked by a collation in Blood.
- The audited SQL of OpenCode's search index, its test fixture and the pinned JSON contracts are copied as constants: Blood embeds no file.
