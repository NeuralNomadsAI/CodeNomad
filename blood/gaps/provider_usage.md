# provider_usage

Readers, display registry, plugin replies and the status read are in `server/provider_usage/`. Account selection and quota recovery: `provider_accounts.md`.

## Differences from the Rust server

- A Console read runs on its request's thread and is cut with it: Rust leaves it running, and a later read finds it cached.
- A caller signed out during a reading is answered 503 at the next check rather than at once; no reading reaches them either way.
- The body of a refused upstream answer has the request's budget, not two seconds of its own: the HTTP client has one bound for every body.
