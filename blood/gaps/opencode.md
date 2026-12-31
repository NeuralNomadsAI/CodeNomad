# Gaps: OpenCode connection and events

- An event reaches a workspace only for its own folder: linked worktrees need the ownership reads of `worktrees` (`own` in `server/events/feed.blood`). Permission receipts wait for the same.
- Deleted sessions are not reported to favourites and cleanup, nor `experimental.space` notices to `sessions/pruned`.
- Nothing else observes OpenCode's events yet (permissions, Forms, Web Push, voice, wake lock, usage accounts, tool link, session instructions, browser control): each belongs in `Feed.hear`.
- The event stream is read uncompressed: OpenCode offers gzip, which costs both sides more than it saves on loopback.
- `--opencode` and PATH choose the command; the managed npm installation beside an unusable command is not preferred yet (`install/plan.rs`).