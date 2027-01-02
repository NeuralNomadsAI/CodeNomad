# Blood's own TLS and cryptography

Step 1 of `tls.md`'s "From AWS-LC to Blood's own code". The fork's branch `own-tls` (from v0.0.30) completes them, and the application moves to them as soon as they carry it. Passing vectors is not a claim of safety.

## What we use, and what Blood 0.0.30 has

"Theirs" means Blood's own CI already runs these vectors (`tools/wycheproof`, 52 files; `tools/tls-limbo` for certificate chains).

| # | We call | In Blood 0.0.30 | Missing | Public vectors |
|---|---|---|---|---|
| 1 | P-256 for Web Push: make, PKCS#8, ES256 signature, ECDH | curve, DER signatures, ECDH | the key as one value, PKCS#8 in, `r\|\|s` signatures | RFC 6979 A.2.5; RFC 8291 A; Wycheproof `ecdsa_secp256r1_sha256_p1363`, `ecdh_secp256r1_ecpoint` |
| 2 | SHA-256, HMAC, HKDF, AES-128-GCM, Ed25519 check, constant-time compare, random | all | nothing; only the comparison | NIST CAVP SHA, HMAC and GCM; RFC 4231, 5869, 8032; Wycheproof (theirs) |
| 3 | scrypt | yes | our bounds (256 MiB, `p`) | RFC 7914 §12 |
| 4 | Pinned server: leaf or same key, whatever its dates and names | no: a certificate always has to lead to a root | a pin in `ClientConfig`, and the key it learns | none exist; our `material_tests` |
| 5 | Certificate shown by ALPN (application or browser) | chosen by server name only | the second choice | none exist; our `material_tests` |
| 6 | RSA-2048: make a key, write it as PKCS#1, sign PKCS#1 v1.5 | reads keys, signs PSS, checks both | making primes, writing, v1.5 signing | FIPS 186-5 A and B.3; Wycheproof `primality`, `rsa_pkcs1_2048_sig_gen`; NIST CAVP `SigGen15` |
| 7 | Certificates: RSA authority and leaf, several names, UTF-8 or Printable name, reading dates, serial and key | P-256 only, one name, empty subject | the rest | x509-limbo (theirs: 21 chains wrongly accepted, 1 wrongly refused); field-by-field comparison with AWS-LC |
| 9 | TLS 1.3, client and server | yes | nothing known | RFC 8448; BoGo (theirs, by hand: 200 tests turned off, 20 known failures); tlsfuzzer |
| 10 | Speed | AES and SHA-256 by the processor | measure against AWS-LC: signatures, handshake, 1 GB | none |
| 11 | Leaks by timing | `tools/binsec`, `tools/ctgrind`: Linux x86-64 only; they accept listed findings in RSA, ECDSA, P-256 and record opening | arm64, and a judgement on each finding | dudect, and their tools |

Blood's `crypto.awslc` is no help here: it is AWS-LC again, now with RSA, P-256 and P-384. Its own-code counterpart, `crypto.Unaudited`, answers `Unsupported` for all three.

## Order

4 and 5, then `cn.tls` on Blood's code, while 6 and 7 are built beside it; 2, 3, 9 and 10 are compared on the way. Row 11 runs on every piece.

Row 6 is not checked for timing leaks: neither its signing nor its prime-making code (`pkg/tls/rsa_prime.blood`) has been through `tools/ctgrind` or `tools/binsec`.

## TLS 1.2

There is no row 8. Not built: Pascal pairs his own devices only. Without it we no longer reach, or are no longer reached by, what speaks nothing newer:

- Services we call: none found. GitHub, npm, the Web Push services, Telegram, Slack, Discord, the model providers and their usage pages all accept TLS 1.3 (tried with curl on 1 January 2027). `relay.opentunnel.dev` answered in no version.
- Old browsers and phones: before iOS 12.2 and Android 10.
- Not tried: a company proxy that opens HTTPS, a self-hosted GitLab or model server behind an old proxy.

## A piece is done when

- its public vectors pass, each file pinned by its SHA-256;
- `tools/awslc-compare` gives the same inputs to AWS-LC, damaged ones included: same answers, same refusals, or a difference written in its README with the reason;
- keys are wiped and compared in constant time;
- it is committed on `own-tls`, with what comes next in `tools/awslc-compare/README.md`.

## Before the switch: HTTPS pairing

`blood/tools/pairing.mjs` proves it (its head says how). Today's AWS-LC builds are the reference, kept in `R:\cn-blood\pairing` (`reference-server.exe`, `reference-app.exe`); at the switch the candidate is `--server`/`--app` and the reference `--before`/`--before-app`. Give servers the interface with `--ui R:\cn-blood\pairing\public`.

```
node blood/tools/pairing.mjs --server <server> --app <app> --before <reference server> --before-app <reference app>
  --rust <codenomad-rs> --rust-app <codenomad-rune> --edge --android
  --safari codenomad-mac=<its address> --remote codenomad-vm --remote-server <linux server there> --remote-lan <its address>
```

## Where Blood's own code already guards secrets in CodeNomad

Not through `cn.tls`. It stays, as Blood's code is where we are going, and is to be looked at before a public release:

- `server/auth/scrypt.blood`, `password.blood`: the password record, with a scrypt of ours though `cn.tls.scrypt` exists.
- `server/devices/registry.blood`, `server/bridge/codes.blood`: SHA-256 of device secrets and pairing codes.
- `server/plugin_controls/pin.blood`, `server/sessions/history/ranked.blood`: HMAC signatures.
- `server/auth/auth.blood`, `server/bridge/store.blood`: constant-time comparison.
