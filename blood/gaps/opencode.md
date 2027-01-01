# Gaps: OpenCode connection and events

- Usage accounts, the tool link and browser control do not observe OpenCode's events yet: each takes a line in `heard` of `server/areas.blood`.
- The event stream is read uncompressed: OpenCode offers gzip, which costs both sides more than it saves on loopback.
- Starting OpenCode at login (`opencode/login_start*.rs`, `GET`/`POST /api/opencode/login-start`) is not ported, nor its refresh after an upgrade.
- The `opencode install|rollback|status` command and its rollback are not ported, nor the positional command of Rust's command line (`--opencode` replaces it).
- AVX2 is not detected: npm's platform packages are tried in the normal order and the one that runs is kept, so a processor without AVX2 downloads twice.
- A refused request carries this server's error body, not Fastify's `statusCode`/`code` shape, and a 415 does not drain the body first.
