# WebSockets

- `server.Ex` reads its plain socket itself, so it does not speak TLS yet and cannot hand an area its connection. Unblocked by holding a `cn.ws.Wire` in `Ex` instead of a descriptor and a poller: `Ex.upgrade` then gives a `cn.ws.Socket`, and previews a `cn.ws.relay`.
- Resolving a name cannot be cut or timed: `std.sys.Dns` blocks. The rest of a connection attempt can.
- `relay` ends both ways when one side ends; Rust's `copy_bidirectional` lets the other direction finish. WebSockets do not need it.
- No compression (`permessage-deflate`), as in the Rust server.