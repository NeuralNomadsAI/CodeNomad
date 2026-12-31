# remote_control

The tunnel client is ported from the `opentunnel` 0.7.0 source, not linked: linking needs `cargo` and brings its own TLS and cryptography.

- No tunnel carries traffic: the bridge session (WebSocket, TLS termination per connection, forwarding, reconnection, certificate refresh) is not written. Unblocked by a sans-I/O TLS server in `cn.tls`.
- `CertificateRequests` (P-256 key and CSR) has no production layer. Unblocked by `cn.tls`.
- The `Manager` steps are not run by anything, and `/api/remote-control*` is not mounted. Unblocked by the tunnel and by the device registry (`auth`).
- The device-restricted ingress and local CLI pairing (`cli_pair`, which also prints a QR code) are not ported. Unblocked by `auth`; Blood has no QR package.
- Waiting for issuance stops at the start timeout but cannot be cancelled by Stop.
