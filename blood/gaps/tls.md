# TLS

- `tls.awslc` and `crypto.awslc` 0.0.28 cannot carry CodeNomad alone, so `cn.tls` has its own C shim over the same AWS-LC archives. Missing there: TLS 1.2, a pinned certificate whatever its dates or its public key, a certificate chosen by ALPN, issuing certificates, SHA-256, scrypt, random numbers, P-256.
- `tls.ServerConfig` reads and checks private keys with Blood's own unaudited code, even in front of `tls.awslc`. `Live.open_server` therefore refuses it; use `cn.tls.Endpoint.serve`.
- Blood's own code still parses the root certificates (`tls.TrustStore`), because `http.Client` loads them through it. It only sees the list shipped here; AWS-LC parses them again and makes every decision about a server. That parser skips the one P-521 root of 113, e-Szigno TLS Root CA 2023; `ring` does not verify P-521 either.
- `http.BoundServer.run_tls` answers 501 to a protocol upgrade: a listener with WebSockets over HTTPS is written over `cn.ws.Wire`, not over `http`'s.
- AWS-LC has no archive for `android-x64`: the Android emulator on a PC cannot run `cn.tls`.
- Certificate revocation is not checked, as in the Rust server.

## From AWS-LC to Blood's own code

Order agreed with Pascal; AWS-LC is the last library to leave.

1. Our C around AWS-LC goes: Blood calls the archives directly.
2. The fork completes `tls` and `crypto` (TLS 1.2, pinned certificates, issuing, speed) and compares them with AWS-LC: same connections, known attack suites, damaged input, leaks by timing.
3. Used in isolated trials only, never with real accesses.
4. Outside specialists review it. Only then does it protect real accesses, and AWS-LC leaves.
