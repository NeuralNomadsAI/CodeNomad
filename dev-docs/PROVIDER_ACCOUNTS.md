# Provider accounts: direct selection and opt-in rotation

## Visible accounts

Settings → Providers uses a native picker for the active account and the ordinary Connect flow for **Add account** (`packages/rune-app/src/settings/providers/accounts.rs`, `packages/rune-app/src/settings/providers/manager/`). Connectable providers show the action even with zero connections. The picker requires a saved credential and is disabled while busy. Selection activates the native credential service-wide. Environment connections are read-only; rename drafts follow credential identity, including through refresh and failed writes.

## Login-derived names

`GET /api/workspaces/:id/provider-accounts/:integration` (`packages/server-rs/src/provider_usage/accounts.rs`) requires a `directory` query parameter and reads the owned Location's native integration and credentials. Only the `default` label can show a bounded email projected by the supported adapter. The returned account snapshot carries display data and policy state; raw credentials and claims stay on the backend. Preserve explicit aliases.

## Supported integrations

Selection adapters (`packages/server-rs/src/provider_usage/selection.rs`) read one explicit eligible credential without activating it or refreshing its token. The Anthropic reader skips a network read if a parseable expiry is within two minutes or has passed (`packages/server-rs/src/provider_usage/subscriptions.rs`). The independent display registry (`packages/server-rs/src/provider_usage/mod.rs`) also serves pay-as-you-go providers, environment-based readers and plugin usage. Google token refresh belongs to its separate [display reader](#google-usage).

| Integration | Selection credential | Unknown candidate |
|---|---|---|
| `openai` | ChatGPT browser/headless OAuth | Rejected |
| `opencode-go` | Go key | Accepted unless marked |
| `opencode` | Console device OAuth or service-account key, for the `opencode-go` provider | Accepted unless marked |
| `anthropic` | Native Anthropic OAuth | Accepted unless marked |
| `github-copilot` | Public GitHub OAuth | Rejected |
| `zai-coding-plan`, `zhipuai-coding-plan`, `kimi-for-coding`, `minimax-coding-plan`, `minimax-cn-coding-plan` | Plan key | Rejected |

### Usage display

The owned conversation requests `GET /api/usage/:provider` with `instanceId`, `sessionId` and optional `modelId`. The backend projects active native credentials, rechecks placement before publication and keeps a bounded in-memory cache keyed by reader, credential and consumed provider settings. Codex shares quota reads across sessions with the same connection, directory, provider and selected credential, and rechecks selection before publication. `packages/rune-app/src/shell/status_usage/` binds the display to the current backend/session and renders the translated reasons and fixed actions. Rune shows `credits_balance` windows only when `showProviderUsageCreditBalance` is explicitly enabled.

Readers that use effective `baseURL` or `apiKey` consume location-scoped `provider.get` results. The native daemon owns config substitution. The server verifies the returned provider ID and directory, retains an explicitly invalid or unresolved destination for validation, and accepts a configured key only when resolved. `packages/server-rs/src/provider_usage/shared.rs` admits quota base URLs with a qualified HTTPS DNS name and optional path prefix; credentials, ports, queries, fragments, IP literals and localhost names fail validation. This is URL and hostname syntax validation: the ordinary HTTP resolver may return private addresses. Strict HTTPS quota reads are bounded to 64 KiB with redirects disabled; the other transport permits bounded same-origin redirects. Preserve safe public failure reasons, never upstream bodies or secret material.

| Reader | Wire and display notes |
|---|---|
| Codex (`subscriptions.rs`, `mod.rs`) | Uses the owned integration's first connection and matching active native `chatgpt-browser` or `chatgpt-headless` OAuth credential. `chatgpt-token-sharing` yields the **View ChatGPT usage** action and unknown quota. |
| Copilot (`subscriptions.rs`) | `quota_snapshots` supplies chat, completions and premium requests. Each snapshot's `quota_reset_at` takes precedence over account-level reset dates. Counted gauges prefer `percent_remaining` and fall back to `quota_remaining` relative to entitlement. Used counts subtract `quota_remaining` from entitlement when both are valid; without a usable remaining count they derive usage from entitlement and the percentage. Unlimited windows show credits used when shared. Recognized `access_type_sku` or `copilot_plan` values map to plan labels in Rune's usage footer (`packages/rune-app/src/shell/status_usage/view.rs`). An Enterprise hostname or HTTPS root that passes the syntax check selects `https://api.<host>/copilot_internal/user`, using the same ordinary resolver. Invalid metadata yields `invalid-base-url` before any request; absent metadata uses `api.github.com`. Enterprise display is outside automatic selection. |
| Claude (`subscriptions.rs`) | `anthropic`/`claude` use OpenCode's native OAuth. `claude-code`/`claude-agent` use the separate Claude Code host credential path and share its reading. |
| OpenCode Go and Cursor (`special.rs`) | Go keys read `/zen/go/v1/usage` rolling, weekly and monthly meters; a Console OAuth Go read uses `access.meters` and a separate wallet. The display reader can use the configured Go workspace and cookie when native Go authorization is absent; selection remains credential-only. Only HTTP 401 with `api_key_expired` offers the fixed Console login action. Cursor reads its environment token and displays eligible personal usage or team caps; it stays outside automatic selection. |
| Ollama Cloud (`special.rs`) | Uses `OLLAMA_CLOUD_COOKIE` to read session, weekly and premium usage from `https://ollama.com/settings` for display only. |
| z.ai and Zhipu (`plans.rs`) | Effective native key takes precedence. The reader projects credit, token and separate MCP-tool windows; automatic selection excludes the MCP-tool window. Business failures expose only the allowlisted numeric code. |
| Kimi (`plans.rs`) | Prefers the session integration and shares a 12-second quota budget among distinct active host/key pairs. Supports five-hour, weekly, monthly total and monthly coding windows; monthly caps apply to selection. |
| MiniMax (`plans.rs`) | Tries Token Plan, then Coding Plan for the selected region. A successful response with no shared quota rows yields `minimax-limits-not-shared`. |
| OpenRouter (`plans.rs`) | The reader resolves a usable key first and returns the credential error if that fails. It then validates `baseURL` (`invalid-base-url` on failure) and requires available provider settings before sending the bearer key. With available settings, an absent `baseURL` selects `https://openrouter.ai/api/v1`; an admissible configured HTTPS prefix is preserved. `/key` supplies the key limit; an optional `/credits` read supplies a separate row. |

The relative Rust filenames in this table are under `packages/server-rs/src/provider_usage/`.

The Go selection quota reader (`packages/server-rs/src/provider_usage/special.rs`, `go_selection`) checks the projected `server` field for both OAuth tokens and API keys. The projection preserves any `server` value for `opencode` credentials, and only strings for `opencode-go` credentials (`packages/server-rs/src/provider_usage/selection.rs`). The projected field may be absent; when present it must parse to the origin `https://opencode.ai` before the reader sends credentials. Console OAuth also requires an organization ID for the `x-org-id` header and a declared expiry more than two minutes ahead. A numeric JWT expiry within that window or in the past blocks the read. A skipped read yields unknown quota for selection.

## Google usage

`packages/server-rs/src/provider_usage/google.rs` uses the active native `google` credential with its `gemini-cli` or `antigravity` OAuth method. Gemini CLI prefers the saved project then the managed project, and can read existing Code Assist context when neither is recorded; Antigravity prefers the managed project and requires a recorded project. The reader prefers an unexpired native access token, then an unexpired cached refresh result for the same credential. If neither is usable, it sends the refresh token only to `https://oauth2.googleapis.com/token` through the strict redirect-free transport (`packages/server-rs/src/provider_usage/shared.rs`). The bounded in-memory refresh cache stores only the returned access token and expiry under the credential digest. Projected quota labels exclude token material. Gemini CLI displays per-model limits, and Antigravity separates five-hour and weekly windows by recognised family. Both stay display-only.

Google quota reads for the same credential identity serialize and reuse a still-valid cached result. An uncached Google quota fetch times out three seconds before the 15-second route deadline (`packages/server-rs/src/provider_usage/mod.rs`).

## OpenCode Console usage display

`packages/server-rs/src/provider_usage/special.rs` reads the fixed public Console API for paid `opencode` sessions. Native OpenCode OAuth takes precedence over a key and requires `server` exactly `https://opencode.ai/console`, an `org_` or `wrk_` ID and an unexpired access token. An invalid or expired selected OAuth credential ends the read with the credential error before any key fallback. Keys may omit `server` or declare that same exact URL. `Usage › Read` covers the required 24-hour, 7-day and 30-day summaries and checked 30-day model pages (up to 20 pages and 1,000 model rows). The concurrent billing request has a three-second bound and can delay a settled usage result by at most 250 ms. A usable balance is converted at 100,000,000 micro-cents to one USD. Late or failed billing replies, including HTTP 401, leave successful paid Console usage available without a balance. The Go OAuth reader treats a billing 401 as a failure of the quota read. Budget status is unavailable. Invalid credentials, denied access, malformed responses and transport failures have distinct public reasons.

## OpenCode free-model display

Free `opencode` models (`big-pickle` and `*-free`) use the sum of the Console's free-model counts over its 24-hour range against an observed 800-request reference, plus the optional balance. The display-only `freeEstimate` carries the count or null and the reference; the `daily` gauge reports `resetAt: null`. Native activity stats stay separate.

## Auto-select account

- Opt in per integration under `providerAccounts.autoSelect.<integrationID>`. The owned account route reports support once two eligible credentials exist. Rune displays **Auto-select account** when the catalog and server support it. The account write returns HTTP 409 for integrations outside the rotation adapter registry or when enabling rotation on an account snapshot that lacks support (`packages/server-rs/src/provider_usage/accounts.rs`).
- Before the next ordinary prompt or custom command, the server considers a switch only when the current account has a full applicable window or a live exhaustion mark without a fresh available reading. It considers at most 20 native candidates in order under a 15-second preflight. Unknown, unmarked candidates are eligible only for reactive adapters. Definite HTTP 4xx responses other than 408/429 reject the candidate. A fresh available read clears a mark.
- Codex rotation requires quota windows with distinct positive durations, percentages within `[0,100]` and future reset times. A malformed window or an exhaustion flag without a full window makes the reading unusable (`packages/server-rs/src/provider_usage/selection.rs`).
- `packages/server-rs/src/provider_usage/selection.rs` serializes decisions per native connection. A session with a native `location.workspaceID` bypasses rotation; the server checks for the field before quota lookup and again before activation. The preflight resolves the provider-to-integration binding once. Before activation it rereads the selected integration's connections and credential identities, then rechecks session placement and model. A local manual switch or policy edit wins a race. Native activation is one request; uncertainty blocks that send with `PROVIDER_ACCOUNT_SELECTION_FAILED`. Other OpenCode clients can still change the global selection after the last read.
- Keep preflight independent of open Settings, the display cache, Shell, `/btw` and autonomous native steps. Without an acceptable same-integration candidate, leave ordinary send admission in charge.

## Reactive quota marks

`packages/server-rs/src/provider_usage/quota_marks.rs` and `selection.rs` observe structured `provider.quota` step/execution failures routed to owned workspaces. They deduplicate failures, admit up to eight pending attributions per connection, and attribute them off the event relay. The observer retains the switch watermark and step-start evidence, waits 500 ms after reading the active credential and verifies unchanged selection and identity before marking. A switch since the step began (or within 60 seconds when the start was unobserved) fences the mark. The in-memory cap is 256 per connection; five-hour marks last five hours and other limits are rechecked after 24 hours. An explicit local account change clears the marks.

## Agent conventions

- Keep native credential export on the backend. Display enrichment and quotas never write or activate credentials. Cache display snapshots by consumed credential/settings identity and keep selection reads fresh.
- Plugin quotas are display-only. For eligible provider IDs outside the built-in registry, the server verifies ownership and placement, then calls `provider-usage.<providerID>/read` with just the authorized `location[directory]` and optional `modelId` as selectors (`packages/server-rs/src/provider_usage/plugin.rs`). It rechecks placement before returning a plugin result or continuing to any Codex alias probe or built-in credential/settings lookup (`packages/server-rs/src/provider_usage/mod.rs`). Keep the 256 KiB response bound, maximum 16 windows, checked display labels, numeric bounds and complementary percentages. A recognized missing-method error or an absent route permits the Codex alias probe. An absent route is a non-JSON 404 or a parsed JSON 404 without a `LocationNotFoundError`, `SessionNotFoundError`, `RpcError` or `RpcInternalError` tag. Malformed JSON 404s and 404s with those tags fail the read. An expired plugin read deadline, malformed successful reply or recognized plugin-error response yields a redacted unavailable reading. Connection retirement and unrecognized transport failures return HTTP 503.
- Account and quota regressions: `packages/server-rs/src/provider_usage/selection_tests.rs`, `packages/rune-app/src/settings/providers/tests/manager.rs` and `scripts/test-provider-accounts-native.mjs`. Use isolated daemon storage and synthetic provider credentials.
