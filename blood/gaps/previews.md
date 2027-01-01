# Previews: what is missing

- A relayed write is given up after 30 seconds without progress, not at the 15 second deadline (`cn.ws.Wire.push`).
- Remote backend sources (`backend.rs`, `remote.rs`, `ssh.rs`) are not ported.
- An upstream body cut mid-way ends like a complete one: the area does not call `ex.abort` yet.
- Header values that are not UTF-8 are dropped from answers and altered in requests: `Ex` holds headers as `str` (SideCars too).
