# Previews: what is missing

- A relayed write is given up after 30 seconds without progress, not at the 15 second deadline (`cn.ws.Wire.push`).
- A saved server's previews (`remote.rs`, `/api/backends/{id}/preview-capabilities`) are not ported.
- SSH (`ssh.rs`) is not ported: `ssh-hosts` answers 501 and a saved profile with `ssh` answers `ssh_unavailable`.
- An upstream body cut mid-way ends like a complete one: `Upstream.pipe` (SideCars, previews, saved servers) does not call `ex.abort` yet.
- Header values that are not UTF-8 are dropped from answers and altered in requests: `Ex` holds headers as `str` (SideCars too).
