# TLS

`cn.tls` runs on Blood's own `tls` and `std.crypto`, completed in our fork (branch `030/own-tls`). Nobody outside has reviewed that code: to be done before a public release, and it holds nothing back. Passing tests is not a claim of safety.

- TLS 1.3 only: Pascal pairs his own devices. Every service we call accepts it, but for `relay.opentunnel.dev`, which answered in no version. Out of reach: browsers and phones before iOS 12.2 and Android 10. Not tried: a company proxy that opens HTTPS, a self-hosted GitLab or model server behind an old proxy.
- Leaks by timing are not measured for what we added: RSA keys and signatures (`rsa_key.blood`, `rsa_prime.blood`, `rsa_sign.blood`), the P-256 key, certificates. Blood's `tools/ctgrind` and `tools/binsec` do it, on Linux x86-64 only; they already list accepted findings in RSA, ECDSA, P-256 and record opening.
- Blood's own suites keep exceptions: 21 certificate chains wrongly accepted and 1 wrongly refused, none of which concerns us (`tools/tls-limbo/README.md` in the fork); BoGo, run by hand, has 200 tests turned off and 20 known failures.
- `tls.TrustStore` skips the one P-521 root of 113, e-Szigno TLS Root CA 2023; `ring` does not verify P-521 either.
- `http.BoundServer.run_tls` answers 501 to a protocol upgrade: a listener with WebSockets over HTTPS is written over `cn.ws.Wire`, not over `http`'s.
- Certificate revocation is not checked, as in the Rust server.
- A development build makes an RSA key in several seconds, against a fraction of one in release: a test that only needs one takes it from `tls/keys_tests.blood`.

## Before changing the encryption

1. In the fork, `tools/awslc-compare` gives the same inputs to Blood and to AWS-LC, damaged ones and public vectors included. A difference is corrected, or written in its README with the reason. Secrets are wiped and compared in constant time.
2. `bl.ps1 test tls`.
3. `blood/tools/pairing.mjs` proves HTTPS pairing (its head says how). `R:\cn-blood\pairing` keeps the last builds on AWS-LC (`reference-server.exe`, `reference-app.exe`) for `--before` and `--before-app`, and the interface for `--ui`.

```
node blood/tools/pairing.mjs --server <server> --app <app> --before <reference server> --before-app <reference app>
  --rust <codenomad-rs> --rust-app <codenomad-rune> --edge --android
  --safari codenomad-mac=<its address> --remote codenomad-vm --remote-server <linux server there> --remote-lan <its address>
```

## Secrets that do not go through `cn.tls`

They use Blood's `std.crypto` directly, and are part of the same review:

- `server/auth/scrypt.blood`, `password.blood`: the password record, with a scrypt of ours though `cn.tls.scrypt` exists.
- `server/devices/registry.blood`, `server/bridge/codes.blood`: SHA-256 of device secrets and pairing codes.
- `server/plugin_controls/pin.blood`, `server/sessions/history/ranked.blood`: HMAC signatures.
- `server/auth/auth.blood`, `server/bridge/store.blood`: constant-time comparison.