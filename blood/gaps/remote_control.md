# remote_control

The tunnel client is ported from the `opentunnel` 0.7.0 source, not linked: linking needs `cargo` and brings its own TLS and cryptography.

- The bridge ignores `HTTP(S)_PROXY`, the machine's roots and `OPENTUNNEL_CA_CERT`: it trusts Mozilla's roots only.
- Waiting for certificate issuance stops at the start timeout but cannot be cancelled by Stop.
- Previews through the tunnel answer 404 (`remote_preview` in `auth`). Unblocked by the previews area.
- QR codes stop at version 10: a pairing link past 271 bytes prints without one (the Rust server draws up to version 40).
- The tunnel serves 64 connections at once and the next one waits (each holds a task); Rust has no limit. Unblocked by connections that do not hold a task.
- A registry file removed while a request is being approved answers 503, not Rust's 401.
