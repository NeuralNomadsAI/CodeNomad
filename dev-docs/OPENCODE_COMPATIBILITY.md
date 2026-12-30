# OpenCode compatibility and runtime qualification

## Qualification policy

CodeNomad integrates with an independently installed and updated OpenCode service: compatibility depends only on the API/capability contracts actually consumed; the versions pinned to build or test CodeNomad only make its own build reproducible. Never turn tested versions into a daemon allowlist or block a runtime/feature only because its version is untested; a version-specific restriction needs a demonstrated failing test or an identified breaking change in a consumed contract, cited with why the restriction is necessary. Review upstream changes and affected callers rigorously (private API use needs contract scrutiny) instead of exhaustively retesting unchanged contracts. Missing capabilities must fail safely without destructive or mass-loading fallbacks.

The minimum is **2.6.7** (`packages/server-rs/src/opencode/admission.rs`), with **2.7.0** recommended (`packages/server-rs/src/opencode/update.rs`). The minimum is a support choice (one version to maintain), not a technical need. Admission checks authenticated runtime contracts. See [runtime setup](OPENCODE_RUNTIME_SETUP.md#admission).

The placement broker uses native family-cascading `Session.move` for same-Location descendants (`packages/server-rs/src/worktrees/linked/placement.rs` and `packages/server-rs/src/worktrees/linked_move_tests.rs`). Qualify changes against the minimum and `@opencode/cli@latest`. Compare exact published packages and an authenticated isolated `/openapi.json`; retain qualification results in the PR and CI. Optional capabilities use their consumed API shape, such as `POST /api/experimental/automation/{automationID}/run`.

Native regressions live under `scripts/`, including `test-codemode-jobs-native.mjs`, `test-opencode-browser-attach-native.mjs`, `test-output-limit-native.mjs` and `test-promise-tool-failure-native.mjs`. Review the fixture's declared arguments before use. Preserve strict schemas and bounds in each Rust broker.

## Files CodeNomad writes in OpenCode

A served server writes the agents and skills of enabled extensions in the global
configuration folder of the connected OpenCode; see
[panel extensions](PANEL_EXTENSIONS.md). A fixture or development launch does so
only with `CNRS_WRITE_OPENCODE_FILES`, and `CNRS_OPENCODE_PROFILE_ROOT` confines
its folder (`CNRS_PLUGIN_PROFILE_ROOT` for a service installed by 2.0.7) (`packages/server-rs/src/config.rs`,
`packages/server-rs/src/opencode_folder.rs`).

While no older CodeNomad runs, a server that creates the Missions record removes,
on each connection and when they come back, the
plugin entries an older CodeNomad generated under `plugins/`, and the record of
that installation, in the folder OpenCode reports and, with OpenCode stopped, in
the recorded and default folders. A file of the user stays
(`packages/server-rs/src/older_install.rs`). It also removes residual rules for retired CodeNomad plugin IDs (`codenomad`, `codenomad.automation`, `codenomad.memory`, and after the Missions move `codenomad.missions`) from `opencode.json` and `opencode.jsonc` in each folder once their entrypoints are absent. The `missions` entry stays until the
[Missions move](MISSIONS_ENGINE.md) is done.

The [native event-relay fixture](NATIVE_FIXTURES.md#opencode-runtime) checks per-recipient FIFO during a held worktree lookup and verifies that a separate native subscriber and daemon survive CodeNomad server shutdown.

## Background shell inventory

`GET /api/workspaces/:id/background-shells?directory=…` in
[`shells.rs`](../packages/server-rs/src/opencode_proxy/shells.rs) verifies
directory ownership first, allows 10 s to acquire the authenticated connection,
and runs `GET /api/experimental/job?kind=shell&status=running` alongside the
Location's `GET /api/shell` (`shell.list`), each with a separate 10 s timeout.
The broker matches jobs to shells by ID. A job can supply a missing or blank
`metadata.sessionID`. Session placement takes precedence over `cwd`; a Location
with `workspaceID` is rejected. Shells without a session can use `cwd`.

Compare the [fixture data](../packages/server-rs/src/opencode_proxy/p95_contracts_tests.rs)
with the [inventory results](../packages/server-rs/src/opencode_proxy/p95_contracts_tests/background_shells.rs):

| Shell | Why it appears or disappears |
|---|---|
| `sh_owned` | The job supplies the owned session ID. |
| `sh_session_tmp` | The session belongs to the workspace even though its shell runs outside it. |
| `sh_linked` | The shell has no matching running job. |
| `sh_foreign_session_in_root` | Its session belongs elsewhere despite a local `cwd`. |

The server checks the principal, connection and workspace before returning
the list with `Cache-Control: no-store`. A failed job lookup returns 502.

For [output and removal](UI_SHELL.md#following-a-background-shell), the proxy
inspects `GET /api/shell/:id` again. If it needs the [job's session ID](../packages/server-rs/src/opencode_proxy/regression_proxy.rs),
it omits `status=running` so the final output can still be read after exit.
Foreign shells return 403. A `ShellNotFoundError` on inspection maps to 404;
an untagged 404 maps to 502. `DELETE` also checks the owning and requested
checkouts and returns 409 during worktree removal.

### Side questions (`/btw`)

Rune's `packages/rune-app/src/composer/btw.rs` calls session-scoped native text generation and displays the side answer in its own window. Closing the window cancels that request; the composer and transcript retain their ordinary send paths. Side generation leaves the session environment untouched, refuses foreign sessions and schedule carriers, and returns HTTP 409 while the worktree is being removed (`packages/server-rs/src/opencode_proxy/p95_contracts_tests/session_contracts.rs`). `scripts/test-session-aside-native.mjs` covers the session generation contract.

### Session goal (`/goal`)

`GET /api/workspaces/:id/sessions/:session/goal` (`packages/server-rs/src/sessions/goal.rs`) verifies session placement, waits for `opencode.goal` activation at that Location, calls the fixed `opencode.goal/get` RPC and rechecks ownership before publishing a bounded projection. A missing method reports `unsupported`; activation and read failures report `unavailable`. Rune consumes the `changed` event in `packages/rune-app/src/shell/status_services.rs`; Pause, Resume and Clear use the normal `goal` command path (`packages/rune-app/src/shell/status_goal.rs`).

### Session automations (`/automation`)

`packages/server-rs/src/sessions/automations.rs` serves the session list and pause/resume/run/edit/delete controls, including **Clear done**. It filters the 4 MiB native list by session and project. A moved session keeps its automations, which still run in the folder they were created in, as long as the server may open that folder. Upstream list responses with HTTP 404, 405 or 501 report `unsupported`; transport or decode failures report `unavailable`. Mutations check the exact automation and current session authority before dispatch in the automation's directory. Rune's Status section is in `packages/rune-app/src/shell/status_automations/`.

Editing (`sessions/automations/edit.rs`) is offered when OpenCode exposes `PATCH` on an automation, for a prompt on a timer whose name, schedule and prompt the projection shows whole and whose expiry it can read; such an automation carries a `revision`, a digest of its stored name, trigger, action, zone and expiry. Only changed fields are sent, and OpenCode keeps the rest. A changed trigger or action is the stored object with that change, naming the zone the automation runs in. An expiry in the hour the clocks repeat is shown with its offset. OpenCode's update takes no precondition: the route compares the revision the person started from with a fresh read and answers `409` (`code: "changed"`) without writing, which leaves the moment between that read and the write unprotected. `time.updated` also moves on every run, so it cannot serve as the revision.

The route refuses session IDs starting with `ses_cn_schedule_`. Its session-record check matches the presence of `codenomad.schedule-carrier`, model provider `codenomad-missions-local` or the title **Mission schedule carrier**.

#### Where did the target model and timeout go?

Compare three views of a prompt automation:

1. In the [server test](../packages/server-rs/src/sessions/automations/tests.rs),
   `aut_watch_1` runs every 15 minutes with a five-minute timeout. The
   [projection](../packages/server-rs/src/sessions/automations/projection.rs)
   maps `action.to` to `action.target`, preserving `reviewer` and
   `google/gemini-helium#high`. The interval stays under `trigger.every`;
   `timeout` stays at the top level. The extra `secret` field drops out.
2. In the [client test](../crates/codenomad-client/src/automations.rs),
   `aut_fail` carries a target model and a 90-second timeout. Its failed
   outcome puts it ahead of `aut_soon` despite its later due time.
3. In [Status](../packages/rune-app/src/shell/status_automations/model.rs),
   `detail_rows` takes the action text from `prompt`. Inspect the parsed
   `target_model` and `timeout` fields to check the destination and time limit.

### Contract notes

- The workspace instance proxy returns HTTP 403 before forwarding unlisted method/path pairs (`packages/server-rs/src/opencode/allowlist.txt`, `packages/server-rs/src/opencode_proxy/guards.rs`). This includes OpenCode's native pairing routes (`/api/pair` and `/auth/connect/*`), raw credential export (`GET /api/credential`), raw creation (`POST /api/credential`), generic plugin RPC (`/api/rpc/…`) and `/api/experimental/voice/session`. Credential refusals carry `Cache-Control: no-store`. Backend brokers call native credential export and plugin RPC internally. Ordinary workspace session creation treats an empty body as `{}`, requires a JSON object when a body is supplied, and refuses `parentID` (`packages/server-rs/src/opencode_proxy/mutation/body.rs`).
- Instance proxy location selectors are directory-only. When present, a single percent-encoded `X-CodeNomad-Location` header must decode to a JSON object with exactly one field, a nonblank, NUL-free `directory` string (`packages/server-rs/src/opencode_proxy/guards.rs`). The query parser refuses `workspace`, `workspaceID`, `location[workspace]` and `location[workspaceID]` and rejects duplicate `directory` or `location[directory]` parameters (`packages/server-rs/src/opencode_proxy/request.rs`).
- Global Form reply and cancellation reject `X-OpenCode-Workspace`. The optional `X-OpenCode-Directory` must be a single encoded, nonblank, NUL-free directory owned by the workspace. A supplied `X-CodeNomad-Location` must agree with that directory or, when the native header is absent, the opened workspace directory (`packages/server-rs/src/opencode_proxy/request.rs`).
- Rune shows **Always Allow** for requests with a usable native `save` pattern (`crates/codenomad-client/src/agent_permissions.rs`, `packages/rune-app/src/agent/view.rs`).
- Agent memory checks the optional native session-instruction entry contract and writes the named instruction at prompt admission, once per conversation until something may have changed it. The Rust sync is advisory, limited to two seconds, and attempts removal of its named entry after an uncertain PUT if ownership still holds (`packages/server-rs/src/session_instructions.rs`). See [Agent memory](AGENT_MEMORY.md).
- Image replay recognizes `generate_image` and `experimental_image_generate` in Code Mode calls and stored direct tool parts (`packages/server-rs/src/sessions/history/native/gallery/proof.rs`). On a runtime that supports image generation, the settings reader treats an unset `experimental.image_generate` as enabled; only explicit `false` disables it (`packages/server-rs/src/opencode_settings/images.rs`). The settings reader resolves `experimental.media_blob` per key on OpenCode 2.7.0+ (`packages/server-rs/src/opencode/admission.rs`) and by whole `experimental` block on 2.6.x, while keeping whole-block masking guards for non-flag `experimental` keys such as `subagent_depth`. OpenCode owns model job execution.
- Codex quota uses the owned session integration's selected native OAuth identity; see [Provider accounts](PROVIDER_ACCOUNTS.md). The [native provider-usage fixture](NATIVE_FIXTURES.md#workspace-and-session-fixtures) uses synthetic credentials and loopback quota responses.

### Replay contract

The server reads split `session_part` rows in ordinal order, then inline content, including mixed messages (`packages/server-rs/src/sessions/history/native/`). History, search, navigation windows, gallery and pruning share this storage contract. Cleanup hashes content under the names OpenCode gives stored parts and preserves surviving stored parts on write. See [stored-part coverage and timeline projection](SESSION_HISTORY_QUERIES.md#stored-part-coverage).

Schema admission (`packages/server-rs/src/opencode/admission.rs`) requires `native` on assistant text and `metadata` on completed compaction. It rejects `state` on assistant text and top-level `recent` on completed compaction, even when the required fields are present. Replay uses `metadata.keepID` and `metadata.recent` for kept content, and `native.messages` for provider compaction. Preserve original cursor bytes and directory-based placement checks at the server boundary.

Session archive and restore send the native patch `{ "archived": true|false }` through the workspace proxy (`crates/codenomad-client/src/session_actions.rs`). OpenCode sets `time.archived` on archive and clears it on restore; the catalogue consumes `session.archived` and `session.unarchived` (`crates/codenomad-client/src/stream/catalogue.rs`). `scripts/test-session-archive-native.mjs` checks idempotence, filtered pagination, and preservation of the transcript and child.

### Loaded-only pending recovery

The [broker](../packages/server-rs/src/sessions/pending.rs) reads
`/api/debug/location`, `/api/form` and `/api/permission/request`, present from
OpenCode 2.4.2; its read bounds and partial answers are in the
[pending recovery contract](NATIVE_INTERRUPTION_PERMISSIONS.md#pending-recovery).
Preserve read bounds, per-kind mutation fences and settlement tombstones.

Require a distinct result for each admitted directory. Follow
[reconciliation per directory](SESSION_RECOVERY.md#pending-request-recovery-after-reconnect)
to see which drafts survive.

## Which conversation receives a job update?

Start with `job_1` in the [event key test](../packages/server-rs/src/events/bridge/tests/mod.rs).
For `experimental.job.updated`, [`event_session_id`](../packages/server-rs/src/events/bridge/routes.rs)
uses `data.sessionID` when it is a string and otherwise reads `data.info.sessionID`.
The nested value `ses_job` puts the update in the `session:ses_job` queue
alongside the conversation's other events.

[Delivery](../packages/server-rs/src/events/bridge/delivery.rs) validates that
ID and resolves the Location before checking workspace ownership. With no
Location in the event or cache, follow `GET /api/session/ses_job`. Without
a usable session ID, the job needs a local directory in the event itself.

The [routing tests](../packages/server-rs/src/events/bridge/tests/routing.rs)
exercise the same lookup with session text events. `ses_retry` succeeds
after one HTTP 500. Two failures for `ses_fail` trigger resynchronization.
A 404 for `ses_gone` ends the lookup after one request, without a resync.

## Agent conventions

- The shared upstream event relay (`packages/server-rs/src/events/bridge/`) preserves per-session, PTY and Shell ordering and verifies Location ownership. Global events and `session.deleted` can proceed without a resolved directory when there is no foreign-workspace scope. Other session events whose Location lookup remains unavailable stay unpublished and request an `error`/`connected` resync pulse for the session's still-open prior recipients, or every open workspace if none are known. When an ownership lookup returns `Unavailable`, the relay retries it once while the connection and workspace stay current; if the workspace's worktree inventory revision changes during the lookup, the relay repeats routing. With a resolved directory, `permission.asked`, `permission.replied` and `session.deleted` can fall back to verified loaded-directory ownership when the normal check returns `Unavailable` or `NotOwned`. When ownership still cannot be established, the relay withholds delivery and requests a workspace resync after an unavailable check or when a prior recipient loses ownership (`delivery.rs`, `routes.rs`). Pulse backoff doubles from one second up to 30 seconds. The relay sends `session.moved` to eligible source and destination owners and to still-open workspaces recorded as prior recipients, even when the event names only the destination.
  Delivery uses per-workspace queues. Exhausting the shared routing queue budget or exceeding a routing job's deadline breaks and reopens the upstream SSE subscription while retaining the authenticated daemon connection (`delivery.rs`, `lanes.rs`, `mod.rs`). Recorded recipients survive reconnects; closing a workspace removes its recipient entries and cancels its pending resync pulse. The downstream SSE hub (`packages/server-rs/src/events/hub.rs`) bounds subscriber backlogs and offers resynchronization on overflow.
