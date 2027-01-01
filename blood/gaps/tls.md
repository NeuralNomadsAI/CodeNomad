# TLS

- `tls.awslc` and `crypto.awslc` 0.0.30 cannot carry CodeNomad alone, so `cn.tls` calls the same AWS-LC archives directly. Missing there: TLS 1.2, a pinned certificate whatever its dates or its public key, a certificate chosen by ALPN, issuing certificates, SHA-256, scrypt, random numbers. P-256 signing came with 0.0.30 (`crypto.p256`), not tried.
- `tls.ServerConfig` reads and checks private keys with Blood's own unaudited code, even in front of `tls.awslc`. `Live.open_server` therefore refuses it; use `cn.tls.Endpoint.serve`.
- Blood's own code still parses the root certificates (`tls.TrustStore`), because `http.Client` loads them through it. It only sees the list shipped here; AWS-LC parses them again and makes every decision about a server. That parser skips the one P-521 root of 113, e-Szigno TLS Root CA 2023; `ring` does not verify P-521 either.
- `http.BoundServer.run_tls` answers 501 to a protocol upgrade: a listener with WebSockets over HTTPS is written over `cn.ws.Wire`, not over `http`'s.
- AWS-LC has no archive for `android-x64`: the Android emulator on a PC cannot run `cn.tls`.
- Certificate revocation is not checked, as in the Rust server.

## From AWS-LC to Blood's own code

Decided by Pascal: the application leaves AWS-LC as soon as Blood's own `tls` carries it (`tls-own-code.md`).

1. The fork completes `tls` and `crypto`, and each piece is compared with AWS-LC.
2. `cn.tls` keeps its functions and calls Blood's code. Keys, certificates and pairings already on disk stay good. Branch `blood-own-tls`.
3. AWS-LC leaves: archives, `awslc.blood`, build settings. It stays in the fork's `tools/awslc-compare`.

A review by an outside specialist, before a public release, holds nothing back.