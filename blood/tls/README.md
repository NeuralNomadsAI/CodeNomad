# cn.tls

TLS, certificates and cryptography on AWS-LC. Blood's own TLS is unaudited and is not used.

```blood
Dep { name: "cn.tls", source: .Path { path: "../tls" }, caps: [.Clock, .Fs, .Random], allow_ffi: true }
```

The program's root, or a test, provides `cn.tls.Native`; functions say `needs { cn.tls.Native }`.

## HTTPS

`Live` is a `tls.Tls` for the `http` package, in TLS 1.2 and 1.3.

```blood
// Requests to the internet: Mozilla's roots, not the machine's. `std.sys.Host` and `http.Client.Host`
// bring the machine's: provide `Mozilla` inside the former, and spell the latter out.
provide { std.sys.Host, std.tasks.PoolTasks, cn.tls.Native } {
    provide { cn.tls.Mozilla, cn.tls.Live(.None), http.DnsLookup } {
        provide { http.Client.Live } { http.Client.get(url)? }
    }
}

// In a composite layer, which takes no argument: `cn.tls.Open` is `Live(.None)`.

// A paired server. The pin replaces dates, names and roots, so keep this scope to that server.
let .Some(pin) = cn.tls.Pin.new(leaf, stored_key) else { return }
provide { cn.tls.Live(.Some(pin)), std.sys.TlsRoots.Empty, http.DnsLookup, http.Client.Live } {
    http.Client.get(url)?                            // another server: a TLS error, `UnknownIssuer`
    if cn.tls.Endpoint.learned_key() is .Some(key) { }  // store it beside the pin
}

// The listener. `dir` is made if absent, and private to its owner.
let m = cn.tls.material(cn.tls.Settings { dir, ip: "0.0.0.0", name: "localhost" })?
let server = cn.tls.Endpoint.serve(m)?
bound.run_tls(server)?
```

| Rust | here |
|---|---|
| `tls_material::material`, `fresh` | `material`, `fresh`; same files, names, dates and renewal |
| `tls::Listener`: the certificate by ALPN | `Endpoint.serve` |
| its `fingerprint` and `pin` | `Leaf.read(m.chain)`, `Leaf.read(m.paired)`: `sha256`, `key` |
| `TlsPin`, `TlsPin::learn`, `key()` | `Pin.new(leaf, key)`, `Endpoint.learned_key()` |
| `pairing_fragment` | `pairing_fragment` |
| `webpki_roots` | `Mozilla` |

`material` returns `warnings` to log. It keeps no state: call it at start.

## Cryptography

| For | Call |
|---|---|
| tokens, salts, keys | `random(len)`, `equal(a, b)` |
| digests | `sha256`, `sha256_hex`, `hmac_sha256` |
| `auth.json` | `scrypt(password, salt, n, r, p, maxmem, len)`, with `password.rs`'s bounds |
| Web Push | `P256.new`, `from_der`, `sign`, `shared`, `hkdf_sha256`, `aes128gcm_seal` |
| updates | `ed25519_verify` |

## Sources

- `package.blood` pins the AWS-LC 5.19.0 archives of `tls.awslc`, by the same hashes. `native.c` is the
  only code between them and Blood; `folder.c` makes the keys' folder private.
- `roots.c` is Mozilla's list as published by curl. To update it: download
  `https://curl.se/ca/cacert.pem`, check it against `cacert.pem.sha256`, run `roots.ps1`.
- The HTTPS tests need `openssl` and `curl`; on Windows, those of Git.
