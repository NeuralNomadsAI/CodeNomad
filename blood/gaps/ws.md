# WebSockets

- On Windows `peer` does not know an IPv6 visitor's address, because `std` hides the socket: only the HTTPS listener's overall budget counts that visitor, not the one per address.
- A name whose resolution was given up keeps its system thread until the system's own resolver returns.
- `relay` ends both ways when one side ends; Rust's `copy_bidirectional` lets the other direction finish. WebSockets do not need it.
- No compression (`permessage-deflate`), as in the Rust server.