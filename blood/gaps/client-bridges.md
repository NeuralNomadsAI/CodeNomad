# Client bridges: what is missing

- `previews/pinned.rs` (one loopback origin per pinned preview) is not ported: no web preview of a server paired by certificate pin. Needs a streaming pinned-TLS relay with upgrade.
- `live_voice`'s browser WebSocket (`connect` on wasm32) is not ported: `run` dials a TCP socket, which a web build has not. Needs a WebSocket service over the browser's.
