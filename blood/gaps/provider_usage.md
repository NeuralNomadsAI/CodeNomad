# provider_usage

Readers, display registry, plugin replies and the status read are in `server/provider_usage/`. Account selection and quota recovery: `provider_accounts.md`.

## To plug in

- `route(memory, provider, raw_query)` behind `GET /api/usage/{provider}`, with `Cache-Control: no-store`, `refusal_answer` for refusals and one `Memory` for the server.
- Layers for `Net` (HTTPS, user agent `node`, no proxy, same-origin redirects only, never for strict requests), `Source` and `Machine`.
- `Source.fence` and `Source.fence_holds` come from account selection's connection state.

## Differences from the Rust server

- Concurrent requests for the same credential each read upstream: no shared flight yet. The Codex generation fence still refuses overlapping account changes.
- The route's 15 s budget (30 s for OpenCode Console), the reserve left after Google and plugin reads and the principal's cancellation are the HTTP core's to apply.
- OpenCode Console's optional balance is read after usage, within 3 s, not concurrently.
- The Claude Code configuration directory is not NFC-normalized.
