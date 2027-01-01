# Previews: what is missing

- HTTPS sites answer 502: the relay speaks cleartext only. Needs a streaming TLS client with upgrade.
- WebSocket upgrades (dev server reload) answer 502: `server.Ex` hands an area no raw socket. Needs an `Ex` takeover from the HTTP core.
- Remote devices cannot create previews, and revocation, the remote switch, stream cut-off on delete and the `Referer` fallback (`referred`) are not wired: needs the auth gate and the devices area. The gate must admit `admit_local` `Host`/`Path` content without a password.
- Remote backend sources (`backend.rs`, `remote.rs`, `ssh.rs`) are not ported.
- `openPage` is ignored: needs `native_browser`.
- `Content-Encoding: br` documents are refused: Blood has no Brotli decoder.
- An upstream body cut mid-way ends like a complete one: `Ex` cannot abort an answer.
- A relayed answer of known length is sent chunked, and a `HEAD` answer loses its `Content-Length`: `Ex` cannot announce a length it does not send (SideCars too).
- Header values that are not UTF-8 are dropped from answers and altered in requests: `Ex` holds headers as `str` (SideCars too).
