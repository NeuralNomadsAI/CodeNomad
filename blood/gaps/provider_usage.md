# provider_usage

Readers, display registry, plugin replies and the status read are in `server/provider_usage/`. Account selection and quota recovery: `provider_accounts.md`.

## Differences from the Rust server

- A Console read runs on its request's thread: the caller cannot stop waiting and leave it running, so a free-model read may answer at 15 s instead of 12 s.
- A caller signed out is answered 503 at the next check rather than at once. A read cut at its deadline answers a failed reading, not 503.
- The Claude Code configuration directory is not NFC-normalized.
- The body of a refused upstream answer is not cut off after two seconds; the request budget bounds it.
