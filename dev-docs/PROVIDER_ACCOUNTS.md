# Provider accounts: direct selection and opt-in rotation

## Visible accounts

Settings → Providers uses a native picker for the active account and the ordinary Connect flow for **Add account** (`packages/rune-app/src/settings/providers/accounts.rs`, `packages/rune-app/src/settings/providers/manager/`). Connectable providers show the action even with zero connections. The picker requires a saved credential and is disabled while busy. Selection activates the native credential service-wide. Environment connections are read-only; rename drafts follow credential identity, including through refresh and failed writes.

## Login-derived names

`GET /api/workspaces/:id/provider-accounts/:integration` (`packages/server-rs/src/provider_usage/accounts.rs`) requires a `directory` query parameter and reads the owned Location's native integration and credentials. Only the `default` label can show a bounded email projected by the supported adapter. The returned account snapshot carries display data and policy state; raw credentials and claims stay on the backend. Preserve explicit aliases.

## Supported integrations

Selection adapters (`packages/server-rs/src/provider_usage/selection.rs`) read one explicit eligible credential without activating it; non-Google adapters also avoid refreshing tokens. The Anthropic reader skips a network read if a parseable expiry is within two minutes or has passed (`packages/server-rs/src/provider_usage/subscriptions.rs`). The Google adapter (`packages/server-rs/src/provider_usage/google.rs`) reuses the bounded in-memory OAuth refresh cache and scopes quota checks to the active model (Gemini CLI) or model family (Antigravity). The independent display registry (`packages/server-rs/src/provider_usage/mod.rs`) also serves pay-as-you-go providers, environment-based readers and plugin usage.

| Integration | Selection credential | Unknown candidate |
|---|---|---|
| `openai` | ChatGPT browser/headless OAuth | Rejected |
| `opencode-go` | Go key | Accepted unless marked |
| `opencode` | Console device OAuth or service-account key, for the `opencode-go` provider | Accepted unless marked |
| `anthropic` | Native Anthropic OAuth | Accepted unless marked |
| `google` | Native `gemini-cli` or `antigravity` OAuth (Antigravity requires a recorded project) | Accepted unless marked |
| `github-copilot` | Public GitHub OAuth | Rejected |
| `zai-coding-plan`, `zhipuai-coding-plan`, `kimi-for-coding`, `minimax-coding-plan`, `minimax-cn-coding-plan` | Plan key | Rejected |

### Usage display

The owned conversation requests `GET /api/usage/:provider` with `instanceId`, `sessionId` and optional `modelId`. The backend projects active native credentials, rechecks placement before publication and keeps a bounded in-memory cache keyed by reader, credential and consumed provider settings. Codex shares quota reads across sessions with the same connection, directory, provider and selected credential, and rechecks selection before publication. `packages/rune-app/src/shell/status_usage/` binds the display to the current backend/session and renders the translated reasons and fixed actions. Rune shows bare and scoped balance windows (`credits_balance`, `credits_balance:Team`) only when `showProviderUsageCreditBalance` is explicitly enabled (`packages/rune-app/src/shell/status_usage/view.rs`). Balance and credit windows (`credits_balance`, `credits`) show plain numbers without a currency sign, including USD wallets (`shared::balance` on the server, `balanceUSD` in Rune); key limits and spending rows stay monetary; Hyper shows its credit count rather than its dollar equivalent.

Readers that use effective `baseURL` or `apiKey` consume location-scoped `provider.get` results. The native daemon owns config substitution. The server verifies the returned provider ID and directory, retains an explicitly invalid or unresolved destination for validation, and accepts a configured key only when resolved. `packages/server-rs/src/provider_usage/shared.rs` admits quota base URLs with a qualified HTTPS DNS name and optional path prefix; credentials, ports, queries, fragments, IP literals and localhost names fail validation. This is URL and hostname syntax validation: DNS may still return private addresses. Credentialed Codex, Copilot, OpenRouter, z.ai, Zhipu, Kimi, Cursor, OpenCode Go and OpenCode Console quota calls use the strict HTTPS transport, which disables redirects and caps response bodies at 64 KiB. The other transport permits bounded same-origin redirects. Preserve safe public failure reasons, never upstream bodies or secret material.

| Reader | Wire and display notes |
|---|---|
| Codex (`subscriptions.rs`, `mod.rs`) | Uses the owned integration's first connection and matching active native `chatgpt-browser` or `chatgpt-headless` OAuth credential. `chatgpt-token-sharing` yields the **View ChatGPT usage** action and unknown quota. Codex unlimited credits use the structured unlimited consumption marker. |
| Copilot (`subscriptions.rs`) | `quota_snapshots` supplies chat, completions and premium requests. Each snapshot's `quota_reset_at` takes precedence over account-level reset dates. Counted gauges prefer `percent_remaining` and fall back to `quota_remaining` relative to entitlement. Used counts subtract `quota_remaining` from entitlement when both are valid; without a usable remaining count they derive usage from entitlement and the percentage. Unlimited windows show credits used when shared. Recognized `access_type_sku` or `copilot_plan` values map to plan labels in Rune's usage footer (`packages/rune-app/src/shell/status_usage/view.rs`). An Enterprise hostname or HTTPS root that passes the syntax check selects `https://api.<host>/copilot_internal/user`; the credentialed request follows no redirects. Invalid metadata yields `invalid-base-url` before any request; absent metadata uses `api.github.com`. Enterprise display is outside automatic selection. |
| Claude (`subscriptions.rs`, `mod.rs`) | `anthropic`/`claude` use OpenCode's native OAuth. After HTTP 429 the display reader backs off for `Retry-After` (default five minutes, capped at one hour) and reuses the last successful reading for that credential when available. Account selection reads fresh quota without that cooldown or cached fallback. `claude-code` and `claude-agent` read the Claude Code login on the host (`claude_host`): `CLAUDE_CODE_OAUTH_TOKEN` from server settings or the process, otherwise the macOS keychain or `.credentials.json` in `CLAUDE_CONFIG_DIR` or `~/.claude`. That login can differ from the account Claude Agent uses. |
| OpenCode Go and Cursor (`special.rs`) | Go keys read `/zen/go/v1/usage` rolling, weekly and monthly meters; a Console OAuth Go read uses `access.meters` and a separate wallet. The display reader can use the configured Go workspace and cookie when native Go authorization is absent; selection remains credential-only. Only HTTP 401 with `api_key_expired` offers the fixed Console login action. Cursor reads its environment token and displays eligible personal usage or team caps; it stays outside automatic selection. |
| Ollama Cloud (`special.rs`) | Uses `OLLAMA_CLOUD_COOKIE` to read session, weekly and premium usage from `https://ollama.com/settings` for display only. |
| z.ai and Zhipu (`plans.rs`) | A usable effective native `apiKey` takes precedence; otherwise the display reader uses the projected stored key or token. It projects credit, token and separate MCP-tool windows; automatic selection excludes the MCP-tool window. Business failures expose only the allowlisted numeric code. |
| Kimi (`plans.rs`) | Prefers the session integration. `kimi-code-plan-global` credentials go to `api.kimi.ai`; other supported Kimi credentials go to `api.kimi.com`. Reads deduplicate by host and key and share a 12-second quota budget. Supports five-hour, weekly, monthly total and monthly coding windows; monthly caps apply to selection. |
| MiniMax (`plans.rs`) | Tries Token Plan, then Coding Plan for the selected region. A successful response with no shared quota rows yields `minimax-limits-not-shared`. |
| OpenRouter (`plans.rs`) | The reader resolves a usable key first and returns the credential error if that fails. It then validates `baseURL` (`invalid-base-url` on failure) and requires available provider settings before sending the bearer key. With available settings, an absent `baseURL` selects `https://openrouter.ai/api/v1`; an admissible configured HTTPS prefix is preserved. The redirect-free `/key` read supplies the key limit, and an optional redirect-free `/credits` read supplies a separate row. |

The relative Rust filenames in this table are under `packages/server-rs/src/provider_usage/`.

The Go selection quota reader (`packages/server-rs/src/provider_usage/special.rs`, `go_selection`) checks the projected `server` field for both OAuth tokens and API keys. The projection preserves any `server` value for `opencode` credentials, and only strings for `opencode-go` credentials (`packages/server-rs/src/provider_usage/selection.rs`). The projected field may be absent; when present it must parse to the origin `https://opencode.ai` before the reader sends credentials. Console OAuth also requires an organization ID for the `x-org-id` header and a declared expiry more than two minutes ahead. A numeric JWT expiry within that window or in the past blocks the read. A skipped read yields unknown quota for selection.

## Google usage

`packages/server-rs/src/provider_usage/google.rs` uses the active native `google` credential with its `gemini-cli` or `antigravity` OAuth method. Gemini CLI project discovery is read-only. Gemini CLI prefers the saved project then the managed project. When neither is recorded, it reads existing Code Assist context and fails the quota read if that supplies no project. Antigravity prefers the managed project and requires a recorded project. The reader prefers an unexpired native access token, then an unexpired cached refresh result for the same credential. If neither is usable, it sends the refresh token only to `https://oauth2.googleapis.com/token` through the strict redirect-free transport (`packages/server-rs/src/provider_usage/shared.rs`). The bounded in-memory refresh cache stores only the returned access token and expiry under the credential digest. Projected quota labels exclude token material. Gemini CLI displays per-model limits, and Antigravity separates five-hour and weekly windows by recognised family.

Google quota reads for the same credential identity serialize and reuse a still-valid cached result. An uncached Google quota fetch times out three seconds before the 15-second route deadline (`packages/server-rs/src/provider_usage/mod.rs`).

## OpenCode Console usage display

`packages/server-rs/src/provider_usage/special.rs` reads the fixed public Console API for paid `opencode` sessions. Native OpenCode OAuth takes precedence over a key and requires `server` exactly `https://opencode.ai/console`, an `org_` or `wrk_` ID and an unexpired access token. An invalid or expired selected OAuth credential ends the read with the credential error before any key fallback. Keys may omit `server` or declare that same exact URL. `Usage › Read` covers the required 24-hour, 7-day and 30-day summaries and checked 30-day model pages (up to 20 pages and 1,000 model rows). The concurrent billing request has a three-second bound and can delay a settled usage result by at most 250 ms. A usable balance is converted at 100,000,000 micro-cents to one USD. Late or failed billing replies, including HTTP 401, leave successful paid Console usage available without a balance. The Go OAuth reader treats a billing 401 as a failure of the quota read. Budget status is unavailable. Invalid credentials, denied access, malformed responses and transport failures have distinct public reasons.

Paid and free Console quota reads run in separate tasks. Each task gives its upstream read a 15-second deadline measured from task start; the caller can stop waiting without cancelling the task. Cached results expire no later than the OAuth credential's recorded expiry when present (`packages/server-rs/src/provider_usage/mod.rs`).

## OpenCode free-model display

Free `opencode` models (`big-pickle` and `*-free`) use the sum of the Console's free-model counts over its 24-hour range against an observed 800-request reference, plus the optional balance. The display-only `freeEstimate` carries the count or null and the reference; the `daily` gauge reports `resetAt: null`. Native activity stats stay separate.

## Auto-select account

- Opt in per integration under `providerAccounts.autoSelect.<integrationID>`. The owned account route reports support once two eligible credentials exist. Rune displays **Auto-select account** when the catalog and server support it. The account write returns HTTP 409 for integrations outside the rotation adapter registry or when enabling rotation on an account snapshot that lacks support (`packages/server-rs/src/provider_usage/accounts.rs`).
- The server decides before the next ordinary prompt or custom command and at each `session.step.ended`, with one rule (`packages/server-rs/src/provider_usage/selection/rotate.rs`). An account is spent when an applicable window is full, or it has a live exhaustion mark without a fresh available reading; it is nearly spent when an applicable window reaches the margin (`margin` in `selection/quota.rs`): 95%, or 90% while three or more conversations are at work on the provider. At work means a turn that sent that provider a step in the last ten minutes and has not ended (`at_work` in `quota_marks.rs`, fed by the step and execution events). A nearly spent account is left only at a step end, and only for one whose readable windows, for every model, are all under the same margin; send admission and refusals act on spent accounts alone. A spent one is left for the first such account, else for the first usable one in native order. Once a usable account is found for a spent one, the later ones are looked up in recent readings and never asked. A step end without either condition leaves the account alone, as does missing or unreadable quota. It considers at most 20 native candidates in order under a 15-second preflight. Unknown, unmarked candidates replace only a spent account, and only for reactive adapters. Definite HTTP 4xx responses other than 408/429 reject the candidate. A fresh available read clears a mark; nearness never creates one.
- Step checks run off the event stream, for owned projects and for folders the server may reach without one. They reuse an account's reading for a minute and ask a silent account at most once a minute; send admission reads the active account anew each time. A send or a refusal never waits for a step check: the check is dropped unless its activation is already sent.
- An account activated outside this service (`credential.switched` naming another account than the one the service just picked) is kept until it is full, unless a reading shows it under the margin. This is in memory: a server restart forgets it, and re-activating the already active account publishes no event.
- Codex rotation requires quota windows with distinct positive durations, percentages within `[0,100]` and future reset times. A malformed window or an exhaustion flag without a full window makes the reading unusable (`packages/server-rs/src/provider_usage/selection.rs`).
- `packages/server-rs/src/provider_usage/selection.rs` serializes decisions per native connection. A session with a native `location.workspaceID` bypasses rotation; the server checks for the field before quota lookup and again before activation. The preflight resolves the provider-to-integration binding once. Before activation it rereads the selected integration's connections and credential identities, then rechecks session placement and model. A local manual switch or policy edit wins a race. Native activation is one request; uncertainty blocks that send with `PROVIDER_ACCOUNT_SELECTION_FAILED`. Other OpenCode clients can still change the global selection after the last read. Cross-model/family Google switches enforce a 15-second anti-ping-pong cooldown against immediately switching back to the credential just left for another scope.
- Keep send-admission preflight independent of open Settings, the display cache, Shell and `/btw`. Without an acceptable same-integration candidate, leave ordinary send admission in charge.

## Mid-turn quota recovery and reset wait

`turn_recovery.rs` reads quota refusals off the event stream; `claude-agent` rotates its own configuration directories. When a turn stops on a quota refusal, CodeNomad restarts the conversation once at the announced reset, within 26 hours. A provider with an account adapter (`ADAPTERS`) does so with **Auto-select account** on, and restarts at once when another account can serve. A provider without one, built-in or plugin such as `agy-agent`, does so without any setting, dated by its Usage reading or the error.

- Serialized on the same per-connection gate, `quota_recovery.rs` checks whether another session already rotated the integration to a usable account after the failing step started (without falsely marking the new account), marks the exhausted credential for its applicable model/family scope, and rotates to an available candidate. A quota refusal (`provider.quota`, `provider.free-limit`, `provider.go-limit`, `provider.chatgpt-limit`, `provider.chatgpt-workspace-limit`, `provider.budget-limit`, `provider.model-budget-limit`) or a quota-exhausted HTTP 429 qualifies.
- `session.retry.scheduled`: a quota refusal changes account as above, without setting a delay; a rate limit leaves the account only if it is spent.
- `session.execution.failed` on a quota refusal: the account is changed, then `session.synthetic` (ID `<failed step>_quota`, so OpenCode accepts it once) restarts the turn. The conversation's provider, model and integration are noted before the change: on another model by the end, it gets no restart and no wait. The restart is written to `quota-waits.json` before the account changes, which goes on even if that write fails, and stays there until it is sent or called off: after a killed server, or a message that could not be checked or sent, the timer tries it. Without accounts, its time is the reset the error announces, when it does. A later refusal of the same conversation that comes to nothing leaves what was owed, and a restart owed at a reset keeps that standing. The file is taken in before the row is looked up; while it cannot be read, a restart counts as possibly owed.
- No restart for a subagent, a Mission conversation (store.drives, or the `codenomad.mission` session metadata when this server holds no Missions), a conversation where anything followed the failure, after a restart that made no progress, or when no other account can take over.
- When every account is full, the server computes the restart time (`Ask::Stopped`: earliest announced reset, at most 26 hours, plus the margin and per-session stagger) and `quota_wait.rs` holds it: one timer, rows in `quota-waits.json` in the server's data. Writes run on blocking threads. **Cancel** answers once the row is off the disk, else 503 and nothing changes, a file that cannot be read included, and the application says the control failed; a cancellation from OpenCode's events holds at once and is written just after, without holding the event stream. A file that cannot be read is read again and never written over; one that does not parse is set aside as `quota-waits.json.unreadable`.
- A stop, a send, an archive, a deletion or an account switch this server did not ask for is counted (`Waits::mark`): one arriving while the refusal is handled or the restart prepared still cancels it, and is asked again right before the message leaves. A stop or an account switch made while the server reads no events is not seen.
- At the time, the send admission check reads the accounts once (`Checked`). The turn restarts when an account can serve or the active one cannot be read. With all still full it waits for the next reset. A busy or unreachable check, or an announced reset already past, is tried again after one minute, then twice as long each time, 30 minutes at most. One conversation is tried per turn of the timer, the earliest first. Without an adapter, that check is a fresh Usage reading, and an unreadable one restarts. Another model or an archived conversation drops the row, as does a time more than 26 hours old, and Auto-select off for an adapter provider.
- The restart carries `metadata.waited`: it may follow an immediate restart that got nowhere, never another restart at a reset. Its ID comes from the failed step, so two servers sharing a data folder cannot restart one refusal twice. The server announces every row, but a restart owed at once and not yet put off (`immediate`), as `storage.stateChanged` with owner `quotaWaits`, replayed to each new event subscriber; the application shows it as the quota notice (`shell/retry.rs`) while the conversation is idle and no live retry runs, and **Cancel** there sends `DELETE /api/quota-waits/{session}`. The conversation stays idle in the list, tabs and notifications.

### A quota resets during the Usage read

In the [timing tests](../packages/server-rs/src/provider_usage/quota_scope_time_tests.rs),
account A has an hour left to wait. B resets one second after the lookup
starts. Reading Usage for A takes two seconds. With exhaustion confirmed,
the next restart is due **two seconds after the read finishes**: B's wait
has elapsed and only the short retry margin remains.

1. **Before reading Usage**, [`decide_retry`](../packages/server-rs/src/provider_usage/quota_recovery.rs)
   records the start time and selection epoch. Built-in and plugin providers
   can supply missing quota data. After the read, a stale native connection
   or a changed epoch returns `keep`. A [manual switch](../packages/server-rs/src/provider_usage/selection/service.rs)
   changes the epoch even if the user switches back.
2. **For the active account**, `ActiveWait::resolve` combines quota and any
   independent budget. Both must clear, so the later applicable reset wins.
3. **Across accounts**, `schedule_retry` takes the earliest reset strictly
   after the start time. If none qualifies, it uses a valid
   [error hint](../packages/server-rs/src/provider_usage/quota_marks/parse.rs)
   (`retryAfterMs`, then the body or message). It subtracts the completion
   time, flooring the wait at zero. This excludes resets already stale at
   the start and preserves those crossed during the read, whichever account
   recovered first.

With neither confirmed failure nor exhaustion in the active reading, an unknown
wait or one under 60 seconds sets no restart time; an unknown wait or one over 26
hours sets none either. For a scheduled restart, add two seconds below one minute;
longer waits add 15 seconds plus up to 30 seconds of stagger based on the session
ID.

## Reactive quota marks

`packages/server-rs/src/provider_usage/quota_marks.rs` and `selection.rs` observe structured usage-limit step/execution failures (`is_limit_error`) on every native event, open project or not. A step is attributed to the account active when its request was sent (`data.started`). They deduplicate failures, admit up to eight pending attributions per connection, and attribute them off the event relay. The observer retains the switch watermark and step-start evidence (including model ID for model/family-scoped Google marks), waits 500 ms after reading the active credential and verifies unchanged selection and identity before marking. A switch since the step began (or within 60 seconds when the start was unobserved) fences the mark. The in-memory cap is 256 per connection; marks use the reported reset time when available (capped at 24 hours), else five hours for rolling five-hour limits and 24 hours otherwise. An explicit local account change clears the marks.

## When an account refresh partly fails

Check **Settings**, **Usage** and next-prompt eligibility separately after a partial
refresh.

In **Settings**, a failed [account lookup](../crates/codenomad-client/src/settings/provider_auth/tests.rs)
leaves that provider without login details and hides its
[**Auto-select account** switch](../packages/rune-app/src/settings/providers/accounts.rs).
Sibling providers keep their results. When the whole catalogue refresh fails,
[`poll.rs`](../packages/rune-app/src/settings/providers/manager/poll.rs) retains
the previous snapshot and [the view](../packages/rune-app/src/settings/providers/manager/view.rs)
offers **Refresh**. Server-side `autoSelect` still governs Send.

In **Usage**, [`reading`](../packages/server-rs/src/provider_usage/read.rs) caches by
credential identity. With accounts A and B in
[`freshness_tests.rs`](../packages/server-rs/src/provider_usage/freshness_tests.rs),
a `503` or `429` on B keeps A's cached `20%` reading and Claude `429` fallback intact,
and a late `503` on A after switching to B keeps B's newer `35%` reading. Status
clears only the failing active panel while other credentials' server entries remain
([`status_usage.rs`](../packages/rune-app/src/shell/status_usage.rs)).

In the **inverse order**, switching A → B while A's `200` read is in flight makes
[`ReadFence`](../packages/server-rs/src/provider_usage/accounts.rs) reject stale
publication, and switching to C while
[`before_send`](../packages/server-rs/src/provider_usage/selection/before_send.rs)
probes A aborts rotation early
(`manual_switch_during_inflight_read_fences_display_and_rotation`).

For the **next prompt**, when automatic selection applies, `before_send`
compares fresh quota with
[`QuotaMarks`](../packages/server-rs/src/provider_usage/quota_marks.rs):
- On a transient `503`, an unmarked active account stays eligible; a marked one probes
  candidates (reactive adapters accept unmarked unknown candidates, strict adapters
  require available quota).
- Partial `200` reads clear only reported limits; clearing a generic failure requires
  both shared windows available (`session` + `weekly_all` on Claude, `chat` +
  `premium_interactions` on Copilot) or a full window explaining it
  (`incomplete_reads_preserve_confirmed_failures_across_claude_copilot_and_google`).

For **refusals during a turn**, follow [`decide_retry`](../packages/server-rs/src/provider_usage/quota_recovery.rs).
In the [Copilot fixture](../packages/server-rs/src/provider_usage/quota_join/reconciliation.rs),
repeated `429` errors with usage reads returning `503` yield `keep`. After
measuring `0%` remaining on the chat counter, the next matching error yields
`stop`. A later available reading restores `keep` in this scenario. For a
manual switch, trace `QuotaMarks::manual_change` in the
[rotation tests](../packages/server-rs/src/provider_usage/selection_tests/rotation_and_fences.rs).

## Agent conventions

- Keep native credential export on the backend. Display enrichment and quotas never write or activate credentials. Cache display snapshots by consumed credential/settings identity. Send admission and refusals read the active account anew; only step checks and the search past a first usable account reuse a reading, for one minute. Keep one account choice (`selection/rotate.rs`).
- Plugin quotas feed the display and the reset wait, never account rotation. Eligible provider IDs outside the built-in registry are 1-100 ASCII letters, digits, `.`, `_` or `-` without `..`. For eligible IDs, the server verifies ownership and placement, then calls `provider-usage.<providerID>/read` with just the authorized `location[directory]` and optional `modelId` as selectors (`packages/server-rs/src/provider_usage/plugin.rs`). It rechecks placement before returning a plugin result or continuing to any Codex alias probe or built-in credential/settings lookup (`packages/server-rs/src/provider_usage/mod.rs`). Keep the 256 KiB response bound, maximum 16 windows, window keys of at most 64 UTF-16 units without control characters or reserved Object prototype names (including before `:`), trimmed `providerName` and `valueLabel` strings of at most 128 UTF-16 units without control characters, numeric bounds and complementary percentages. A recognized missing-method error or an absent route permits the Codex alias probe. An absent route is a non-JSON 404 or a parsed JSON 404 without a `LocationNotFoundError`, `SessionNotFoundError`, `RpcError` or `RpcInternalError` tag. Malformed JSON 404s and 404s with those tags fail the read. An expired plugin read deadline, malformed successful reply or recognized plugin-error response yields a redacted unavailable reading. Connection retirement and unrecognized transport failures return HTTP 503.
- Account and quota regressions: `packages/server-rs/src/provider_usage/selection_tests.rs`, `packages/server-rs/src/provider_usage/quota_recovery_tests.rs` and `packages/rune-app/src/settings/providers/tests/manager.rs`. The `provider-usage` and `provider-account-selection` [native fixtures](NATIVE_FIXTURES.md#workspace-and-session-fixtures) use isolated daemon storage, synthetic credentials and loopback quota responses.
