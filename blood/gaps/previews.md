# Previews: what is missing

- A relayed write is given up after 30 seconds without progress, not at the 15 second deadline (`cn.ws.Wire.push`).
- A saved server's previews (`remote.rs`, `/api/backends/{id}/preview-capabilities`) are not ported.
- Over SSH, each channel looks at `ssh`'s output and at its socket in turn, at most 20 ms apart: a child's pipes
  cannot be waited for with a socket (anomalyco/blood#7676).
- An upstream body cut mid-way ends like a complete one: `Upstream.pipe` (SideCars, previews, saved servers) does not call `ex.abort` yet.
- Header values that are not UTF-8 are dropped from answers and altered in requests: `Ex` holds headers as `str` (SideCars too).
