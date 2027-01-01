# Previews: what is missing

- Remote devices cannot create previews, and revocation, the remote switch and the `Referer` fallback (`referred`) are not wired.
- A relayed write is given up after 30 seconds without progress, not at the 15 second deadline (`cn.ws.Wire.push`).
- Remote backend sources (`backend.rs`, `remote.rs`, `ssh.rs`) are not ported.
- `openPage` is ignored: needs `native_browser`.
- `Content-Encoding: br` documents are refused: Blood has no Brotli decoder.
- An upstream body cut mid-way ends like a complete one: `Ex` cannot abort an answer.
- Header values that are not UTF-8 are dropped from answers and altered in requests: `Ex` holds headers as `str` (SideCars too).
