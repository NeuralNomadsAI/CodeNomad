# Sessions (`server/sessions`)

## Waiting for the OpenCode client

`App` has no connection to OpenCode yet: no address and password, no HTTP client, no sign that it was replaced, no event stream. These parts are ported and tested without a route:

- `history/`: listing proofs, outline, previews, windows, literal and ranked search, image gallery, cleanup (preview, prune, batch, trim). Smallest interface: `Upstream` in `history/proof.blood` (`alive`, `write_space`) and the session record, which `request.blood` reads.
- `history/clean_request.blood` and `contracts/`: what the history and cleanup routes accept and reply. `history/pruned.blood`: the event of a cleanup, sent and heard.
- `search/`: the `session_search` tool, its text, and the cursors over several folders. The merge of ranked pages from several folders is not ported.
- `context_usage/`: the projection of OpenCode's answer.
- `favorites/`: listing and removing work. Adding one answers 503: its ancestors and its folder are read from OpenCode (`keep` stores them). `is_protected` and `deleted` have no caller. `?reconcile=1` lists without checking which favorites still exist.

Before wiring the history routes: one proof shared by the requests that wait for it (30 s), two reads at once (5 s wait), one lock over all cleanup writes, and the placement checks (`placement.rs`, `pruning.rs`), which also need the media and history proofs of `server/worktrees`.

## Not ported

Media and attachment routes (`media.rs`, `media_stream/`, `attachment.rs`), pending requests, permission receipts, saved permissions and permission mode, export and import, jobs, automations, goal, blank conversation cleanup (`cleanup.rs`), opening the Images conversation, quota recovery of a conversation.

## Differences

- Message IDs with equal ranks sort by `collate`, the ASCII rules of ICU's root collation. OpenCode's IDs are ASCII. Unblocked by a collation in Blood.
- The audited SQL of OpenCode's search index is copied from the Rust files: Blood embeds no file.