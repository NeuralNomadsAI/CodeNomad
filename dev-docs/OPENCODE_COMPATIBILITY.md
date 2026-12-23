# OpenCode compatibility and runtime qualification

## Qualification policy

The minimum is **2.4.2** (`packages/server-rs/src/opencode/admission.rs`), with **2.6.7** recommended (`packages/server-rs/src/opencode/update.rs`). The bundled plugins pin OpenCode client/schema/plugin **2.6.7** and Effect **4.1.0** in `packages/opencode-plugins/package.json`. Admission checks authenticated runtime contracts independently of these pins. See [runtime setup](OPENCODE_RUNTIME_SETUP.md#admission).

The minimum covers background subagent results, native image generation in Code Mode, replay, JavaScript job ordering, native Mission Automations, browser tool permission checks and native family-cascading `Session.move`. The placement broker uses that cascade for same-Location descendants (`packages/server-rs/src/worktrees/linked/placement.rs` and `packages/server-rs/src/worktrees/linked_move_tests.rs`). `packages/opencode-plugins/src/opencode/runtime-support.ts` records the upstream contract references and `runtime-version-fixture.ts` supplies test versions. Qualify changes against the minimum and `@opencode/cli@latest`. Compare exact published packages and an authenticated isolated `/openapi.json`; retain qualification results in the PR and CI. Optional capabilities use their consumed API shape, such as `POST /api/experimental/automation/{automationID}/run`.

Native regressions live under `scripts/`, including `test-codemode-jobs-native.mjs`, `test-session-images-native.mjs`, `test-opencode-browser-attach-native.mjs`, `test-output-limit-native.mjs` and `test-promise-tool-failure-native.mjs`. Review the fixture's declared arguments before use. Preserve strict schemas and bounds in `packages/opencode-plugins/src/` and each Rust broker.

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

`packages/server-rs/src/sessions/automations.rs` serves the session list and pause/resume/run/edit/delete controls, including **Clear done**. It filters the 4 MiB native list by session, project and saved-directory ownership, including a moved session's automation in an owned checkout. Upstream list responses with HTTP 404, 405 or 501 report `unsupported`; transport or decode failures report `unavailable`. Mutations check the exact automation and current session authority before dispatch in the automation's verified directory. Rune's Status section is in `packages/rune-app/src/shell/status_automations/`.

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
- Agent memory checks the optional native session-instruction entry contract and refreshes the named instruction at prompt admission. The Rust sync is advisory, limited to two seconds, and attempts removal of its named entry after an uncertain PUT if ownership still holds (`packages/server-rs/src/memory/routes.rs`). See [Agent memory](AGENT_MEMORY.md) and `packages/opencode-plugins/src/memory/instructions-capability.ts`.
- Image replay recognizes `generate_image` and `experimental_image_generate` in Code Mode calls and stored direct tool parts (`packages/opencode-plugins/src/opencode/session-pruning/assets-gallery-proof.ts`). On a runtime that supports image generation, the settings reader treats an unset `experimental.image_generate` as enabled; only explicit `false` disables it (`packages/server-rs/src/opencode_settings/images.rs`). OpenCode owns model job execution.
- Codex quota uses the owned session integration's selected native OAuth identity; see [Provider accounts](PROVIDER_ACCOUNTS.md). The [native provider-usage fixture](NATIVE_FIXTURES.md#workspace-and-session-fixtures) uses synthetic credentials and loopback quota responses.

### Replay contract

The ordered-content SQL in `packages/opencode-plugins/src/opencode/session-pruning/message-storage.ts` reads split `session_part` rows in ordinal order, then inline content, including mixed messages. History, search, navigation windows, gallery and pruning share this storage contract. `planner.ts` in the same directory hashes the `SessionLegacy` projection and preserves surviving stored parts on write. See [stored-part coverage and timeline projection](SESSION_HISTORY_QUERIES.md#stored-part-coverage).

Schema admission (`packages/server-rs/src/opencode/admission.rs`) requires `native` on assistant text and `metadata` on completed compaction. It rejects `state` on assistant text and top-level `recent` on completed compaction, even when the required fields are present. Replay uses `metadata.keepID` and `metadata.recent` for kept content, and `native.messages` for provider compaction. The plugin reads stored data through `SessionLegacy`. Preserve original cursor bytes and directory-based placement checks at the server boundary.

Session archive and restore send the native patch `{ "archived": true|false }` through the workspace proxy (`crates/codenomad-client/src/session_actions.rs`). OpenCode sets `time.archived` on archive and clears it on restore; the catalogue consumes `session.archived` and `session.unarchived` (`crates/codenomad-client/src/stream/catalogue.rs`). `scripts/test-session-archive-native.mjs` checks idempotence, filtered pagination, and preservation of the transcript and child.

### Capability-checked loaded-only pending recovery

The [broker](../packages/server-rs/src/sessions/pending.rs) calls
`codenomad.pending-requests/snapshot` from a verified bootstrap root.
Cold activation has up to 15 seconds inside the 30-second route budget.
For recognized RPC absence, reactivation and scoped fallback, use the
[pending recovery contract](NATIVE_INTERRUPTION_UX.md#pending-recovery).

`packages/opencode-plugins/src/opencode/session-pruning/pending-snapshot.ts` reads the native loaded Location map through existing-only leases and rechecks identity. Cold directories can contribute empty coverage without loading them. The plugin has its own two-second read deadline and caps the read at 64 directories, 2,048 loaded keys and 4 MiB output. The 1,024-request limit applies separately to Forms and permissions, both per placement and across all placements for each requested directory. The Rust broker checks the per-directory totals (`packages/server-rs/src/sessions/pending.rs`). Preserve read bounds, per-kind mutation fences and settlement tombstones; see [Native interruption UX](NATIVE_INTERRUPTION_UX.md).

Require a distinct result for each admitted directory. A native `workspaceID`
marks its directory `not-owned`; other directories can retain coverage.
Derive empty coverage from the verified native directory. Before reporting
`supported: false`, verify exact-root support, the registered bootstrap root
and the original workspace, connection and root worktree fences. Follow
[reconciliation per directory](SESSION_RECOVERY.md#pending-request-recovery-after-reconnect)
to see which drafts survive.

### Fixed pruning broker admission

Pruning, history, navigation and media brokers (`packages/server-rs/src/sessions/`) prepare the exact caller-authorized native Location before using a fixed RPC. History placement's five-second readiness budget covers both catalogue activation and the proof challenge (`packages/server-rs/src/sessions/history/placement.rs`). Keep the captured connection, workspace and placement fences through readiness, revalidate ownership immediately before dispatch and fence publication after I/O. Extension media also checks the exact package grant (`packages/server-rs/src/extensions/scripts.rs`). After a recognized `rpc.unavailable` on the first panel image lookup, the broker can wait for pruning readiness at the verified Location and recheck placement and the package grant before retrying (`packages/server-rs/src/sessions/pruning_panel.rs`). Use the original request budget through preparation and dispatch.

## History works in one checkout but fails in another

Start with the exact native directory of the affected session. A `<lease>.ready`
file records agreement on the loaded bundle digest. A history request also
needs a registered plugin at its own Location. Two sessions in the same
directory can share that proof; a linked worktree has a different directory.

### Trace the first history window

1. The [history broker](../packages/server-rs/src/sessions/history/navigation.rs)
   captures placement. On a readiness cache miss it releases the navigation
   slot while waiting, so a slow checkout leaves capacity for ready sessions.
   [`prepare_readiness_until`](../packages/server-rs/src/sessions/history/placement.rs)
   checks the captured endpoint's lease, polls `/api/plugin` for the directory
   and checks placement again. Catalogue activation and the proof share at
   most five seconds within the request deadline.
2. With bundled provisioning active, the [Rust owner](../packages/server-rs/src/bundled_plugins/readiness.rs)
   creates `<lease>.prepare/<nonce>.json`. The [registered follower](../packages/opencode-plugins/src/opencode/desktop-plugin-readiness.ts)
   answers a matching request with `<nonce>.ack`. The nonce identifies the
   request; `incarnation` identifies the registration answering it. The owner
   checks the echoed fields and the `<incarnation>.scope` file beside the
   lease before caching the scope file's identity.
3. The broker reacquires a slot and rechecks placement before calling the
   history RPC. On the next request, [`check_cached_ready`](../packages/server-rs/src/bundled_plugins/lifecycle/readiness_gate.rs)
   requires the same endpoint, directory, live lease and scope file identity.
   A missing scope forces fresh preparation. A replacement at the same path
   also loses the cached proof when the file identity changes.

### Distinguish a retry from a method fallback

The [history readiness fixture](../packages/server-rs/src/sessions/history/readiness_tests.rs)
counts calls for `window` against a simulated service. Compare the increments
per request in `cached_readiness_skips_plugin_poll_and_mid_recheck_and_retries_fail_closed_on_rpc_error`:

| Request | Catalogue polls | Challenges | Session reads | RPC calls |
|---|---:|---:|---:|---:|
| First window in the directory | 1 | 1 | 3 | 1 |
| Another session in that directory | 0 | 0 | 2 | 1 |
| Cached call reports `rpc.unavailable`, then succeeds | 1 | 1 | 3 | 2 |
| Scope file removed before lookup | 1 | 1 | 3 | 1 |

For a recognized `rpc.method_not_found` with a supported fallback, the broker
tries the next method first. On the cached path, `rpc.unavailable` triggers
one fresh preparation and retry of the same method within the original
deadline. `rpc.method_not_found` takes that path only after exhausting the
available fallbacks. A transport failure invalidates the cached
proof and returns `unavailable`.

If files disappear during cleanup, compare the [Rust cache tests](../packages/server-rs/src/bundled_plugins/readiness_tests.rs)
with the [plugin ownership tests](../packages/opencode-plugins/src/opencode/desktop-plugin-readiness-ownership.test.ts).
Recreating the presence directory with the same lease name yields a new
registration and challenge. The old writer must leave another writer's
replacement request, acknowledgement or scope intact.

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

- Build the unified minified plugin bundle (`packages/opencode-plugins/dist/plugins/codenomad/plugin.mjs`) with `packages/opencode-plugins/package.json` (`bun run --cwd packages/opencode-plugins build`, script `packages/opencode-plugins/scripts/build-codenomad-plugin.mjs`) using the pinned OpenCode Bun runtime (`.opencode-bun`); `packages/opencode-plugins/scripts/native-plugin-build.mjs` bundles with `Bun.build` and externalizes Effect and the public plugin SDK so daemon-loaded plugins share the host runtime. The bundle exports `desktopPlugin` (`id: "codenomad"`) and `missionsPlugin` (`id: "codenomad.missions"`). Its first-line `CodeNomad plugin IDs` descriptor (`["codenomad","codenomad.missions"]`) is covered by the payload digest.
- Provisioning follows the authenticated daemon's first discovery directory from `GET /api/config` (`packages/server-rs/src/bundled_plugins/provision.rs`). It installs two managed shims (`codenomad.ts` importing `desktopPlugin` and `codenomad-missions.ts` importing `missionsPlugin`) that point at the exact same content-addressed `<sha256>.mjs` payload under `.codenomad/<root-hash>/codenomad/` while keeping separate `presence` directories (`codenomad/presence` and `missions/presence`). Provisioning reuses existing managed storage outside the watched root and sets the shim to read both the chosen storage's `presence` directory and the presence paths recorded in the existing shim. `packages/server-rs/src/bundled_plugins/artifact.rs` checks a single-link regular file, matching pathname and open-handle identity, exact size, SHA-256 and EOF. It repairs a bad payload by renaming a complete temporary copy, with bounded retries for transient locks. Recheck identity immediately before publishing the shim; if the payload changed, verify it in full again. `packages/server-rs/src/bundled_plugins/lifecycle.rs` (with `lifecycle/lease.rs` and `lifecycle/sync.rs`) binds installations to the captured connection, writes combined JSON leases (`opencode`, `memory: true`, `automation: true`) for `codenomad`, follows readiness and renews leases. Content-addressed `<sha256>.mjs` bundles attest `{version:1,sha256}` in `<lease>.ready` once every follower for that presence directory agrees on the same digest (`desktop-plugin-presence.ts`); `lifecycle/sync.rs` marks a feature ready only when `<lease>.ready` matches `Installed.sha256`, nudges the managed shim atomically after 4 seconds without reloading the whole daemon if convergence stalls, and records `activeSha256` and `stale` in `plugin-provision.json` past 15 seconds while continuing to accept late convergence on lease renewals. Shutdown releases owned leases; retained payloads are content-addressed.
- Targeted pruning readiness uses a fresh `<lease>.prepare/<nonce>.json` and an exact `<nonce>.ack` plus live `<incarnation>.scope` proof (`packages/server-rs/src/bundled_plugins/readiness.rs`, `packages/opencode-plugins/src/opencode/desktop-plugin-readiness.ts`). Authorize before reading the Location catalogue. Match version, nonce, lease, directory, expiry and incarnation within the caller's deadline; each challenge lasts at most five seconds. The follower writes proof for its exact Location after registration. Reads admit bounded, regular, single-link proof files with matching pathname and open-handle device and inode, in plain directories. Exclusive creation retains a handle; cleanup on either side removes only a regular, single-link name that still points to the held file, preserving replacements. Missing proof fails closed.
  Readiness proofs are bounded to 8,192 bytes and directory strings to 4,096 UTF-8 bytes. Each backend lease allows up to 32 live challenges; the follower accepts up to 64 entries per `.prepare` directory before filtering, reading one extra entry to detect overflow. Each follower allows 64 leases and 64 responses, with 256 namespace entries per Location, including crash residues. Followers validate the whole bounded request set and recheck the lease before publishing each ACK. The lease mtime must be less than 15 seconds old, with at most one second of future skew. A full scope namespace preserves existing records and refuses new reservations.
- Inside the unified `codenomad` plugin (`packages/opencode-plugins/src/opencode/codenomad/plugin.ts`), both the memory tool (`memory: true`) and desktop/browser automation tools plus the `codenomad.browser` context hook (`automation: true`) follow live lease demand in one reconciliation loop using `ctx.tool.reload`; when the runtime lacks `ctx.tool.reload`, the memory tool stays registered while the plugin is active (`packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts`). The backend enforces enablement and checks session provenance on every operation. Keep revision-conditional deletion and never replay an uncertain write.
- Enabled Rune panel packages with `opencode.agents` contribute files only when adding the package keeps the serialized `codenomad` lease within 1 MiB (`packages/server-rs/src/extensions/scripts.rs`, reserving headroom for the `memory` and `automation` flags). The presence follower enforces the 1 MiB limit on each lease for both agent files and feature flags (`packages/opencode-plugins/src/opencode/desktop-plugin-presence.ts`). The unified `codenomad` plugin registers both transforms once at load, provided both catalogues support `transform` and `reload`. Load-time registration keeps the user's permissions in force and their same-ID definitions take precedence. When lease contents change, the plugin updates the supplied content and reloads both catalogues (`packages/opencode-plugins/src/opencode/extension-agents.ts`, `packages/opencode-plugins/src/opencode/codenomad/plugin.ts`). The Design agent and skills ship in the [Design panel](https://github.com/NeuralNomadsAI/CodeNomad-Panels).
- The shared upstream event relay (`packages/server-rs/src/events/bridge/`) preserves per-session, PTY and Shell ordering and verifies Location ownership. Global events and `session.deleted` can proceed without a resolved directory when there is no foreign-workspace scope. Other session events whose Location lookup remains unavailable stay unpublished and request an `error`/`connected` resync pulse for the session's still-open prior recipients, or every open workspace if none are known. When an ownership lookup returns `Unavailable`, the relay retries it once while the connection and workspace stay current; if the workspace's worktree inventory revision changes during the lookup, the relay repeats routing. With a resolved directory, `permission.asked`, `permission.replied` and `session.deleted` can fall back to verified loaded-directory ownership when the normal check returns `Unavailable` or `NotOwned`. When ownership still cannot be established, the relay withholds delivery and requests a workspace resync after an unavailable check or when a prior recipient loses ownership (`delivery.rs`, `routes.rs`). Pulse backoff doubles from one second up to 30 seconds. The relay sends `session.moved` to eligible source and destination owners and to still-open workspaces recorded as prior recipients, even when the event names only the destination.
  Delivery uses per-workspace queues. Exhausting the shared routing queue budget or exceeding a routing job's deadline breaks and reopens the upstream SSE subscription while retaining the authenticated daemon connection (`delivery.rs`, `lanes.rs`, `mod.rs`). Recorded recipients survive reconnects; closing a workspace removes its recipient entries and cancels its pending resync pulse. The downstream SSE hub (`packages/server-rs/src/events/hub.rs`) bounds subscriber backlogs and offers resynchronization on overflow.
