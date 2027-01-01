# provider_usage

Readers, display registry, plugin replies and the status read are in `server/provider_usage/`. Account selection and quota recovery: `provider_accounts.md`.

## Differences from the Rust server

- Nothing here rotates accounts yet (`provider_accounts.md`): a reading compares the credentials it used with the ones OpenCode holds afterwards, one more read of them than Rust makes.
- Concurrent requests for the same credential each read upstream: no shared flight yet. The Codex generation fence still refuses overlapping account changes.
- The 15 s budget (30 s for OpenCode Console) bounds the calls to OpenCode, not the provider requests, which have their own timeouts. A caller signed out is answered 503 at the next check rather than at once.
- OpenCode Console's optional balance is read after usage, within 3 s, not concurrently.
- The Claude Code configuration directory is not NFC-normalized.
- The body of a refused upstream answer is not cut off after two seconds; the request budget bounds it.
