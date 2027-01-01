# Gaps: OpenCode connection and events

- An event reaches a workspace only for its own folder: linked worktrees need the ownership reads of `worktrees` (`own` in `server/events/feed.blood`). Permission receipts wait for the same.
- Deleted sessions are not reported to favourites and cleanup, nor `experimental.space` notices to `sessions/pruned`.
- Nothing else observes OpenCode's events yet (permissions, Forms, Web Push, voice, wake lock, usage accounts, tool link, session instructions, browser control): each belongs in `Feed.hear`.
- The event stream is read uncompressed: OpenCode offers gzip, which costs both sides more than it saves on loopback.
- Starting OpenCode at login (`opencode/login_start*.rs`, `GET`/`POST /api/opencode/login-start`) is not ported, nor its refresh after an upgrade.
- The `opencode install|rollback|status` command and its rollback are not ported, nor the positional command of Rust's command line (`--opencode` replaces it).
- AVX2 is not detected: npm's platform packages are tried in the normal order and the one that runs is kept, so a processor without AVX2 downloads twice.
- A refused request carries this server's error body, not Fastify's `statusCode`/`code` shape, and a 415 does not drain the body first.
