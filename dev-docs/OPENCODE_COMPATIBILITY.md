# OpenCode compatibility and runtime qualification

## Qualification policy

The minimum is **2.4.2** (`packages/server-rs/src/opencode/admission.rs`), with **2.4.5** recommended (`packages/server-rs/src/opencode/update.rs`). The bundled plugins pin OpenCode client/schema/plugin **2.4.5** and Effect **4.1.0** in `packages/opencode-plugins/package.json`. Admission checks authenticated runtime contracts independently of these pins. See [runtime setup](OPENCODE_RUNTIME_SETUP.md#admission).

The minimum covers background subagent results, native image generation in Code Mode, replay, JavaScript job ordering, native Mission Automations, browser tool permission checks and native family-cascading `Session.move`. The placement broker uses that cascade for same-Location descendants (`packages/server-rs/src/worktrees/linked/placement.rs` and `packages/server-rs/src/worktrees/linked_move_tests.rs`). `packages/opencode-plugins/src/opencode/runtime-support.ts` records the upstream contract references and `runtime-version-fixture.ts` supplies test versions. Qualify changes against the minimum and `@opencode/cli@latest`. Compare exact published packages and an authenticated isolated `/openapi.json`; retain qualification results in the PR and CI. Optional capabilities use their consumed API shape, such as `POST /api/experimental/automation/{automationID}/run`.

Native regressions live under `scripts/`, including `test-codemode-jobs-native.mjs`, `test-session-images-native.mjs`, `test-opencode-browser-attach-native.mjs`, `test-output-limit-native.mjs` and `test-promise-tool-failure-native.mjs`. Review the fixture's declared arguments before use. Preserve strict schemas and bounds in `packages/opencode-plugins/src/` and each Rust broker.

## Background shell inventory

`GET /api/workspaces/:id/background-shells?directory=…` intersects native running shell job IDs with the selected Location's `shell.list`, then verifies shell/session ownership. The authenticated request is connection-fenced; missing or invalid inventory is a load failure. Output and removal use the native Shell proxy. See `packages/server-rs/src/opencode/proxy/shells.rs` and `packages/rune-app/src/shell/status_background_shells/`.

### Side questions (`/btw`)

Rune's `packages/rune-app/src/composer/btw.rs` calls session-scoped native text generation and displays the side answer in its own window. Closing the window cancels that request; the composer and transcript retain their ordinary send paths. `scripts/test-session-aside-native.mjs` covers the session generation contract.

### Session goal (`/goal`)

`GET /api/workspaces/:id/sessions/:session/goal` (`packages/server-rs/src/sessions/goal.rs`) verifies session placement, waits for `opencode.goal` activation at that Location, calls the fixed `opencode.goal/get` RPC and rechecks ownership before publishing a bounded projection. A missing method reports `unsupported`; activation and read failures report `unavailable`. Rune consumes the `changed` event in `packages/rune-app/src/shell/status_services.rs`; Pause, Resume and Clear use the normal `goal` command path (`packages/rune-app/src/shell/status_goal.rs`).

### Session automations (`/automation`)

`packages/server-rs/src/sessions/automations.rs` serves the session list and pause/resume/run/delete controls, including **Clear done**. It filters the 4 MiB native list by session, project and saved-directory ownership, including a moved session's automation in an owned checkout. Mutations check the exact automation and current session authority before dispatch in the automation's verified directory; reserved Mission carriers use their own controls. Rune's Status section is in `packages/rune-app/src/shell/status_automations.rs`.

### Contract notes

- The instance proxy keeps its explicit method/path allowlist (`packages/server-rs/src/opencode/allowlist.txt` and `packages/server-rs/src/opencode/proxy/guards.rs`). Pairing, raw credential export and generic plugin RPC stay behind their own boundaries. Session creation requires inspectable JSON and refuses `parentID` on the ordinary workspace path.
- Agent memory checks the optional native session-instruction entry contract and refreshes the named instruction at prompt admission. See [Agent memory](AGENT_MEMORY.md), `packages/server-rs/src/memory/` and `packages/opencode-plugins/src/memory/instructions-capability.ts`.
- Images match `generate_image` calls inside Code Mode and stored direct image-tool parts (`packages/opencode-plugins/src/opencode/session-pruning/assets-gallery-proof.ts`). Image settings live in `packages/server-rs/src/opencode_settings/images.rs`; OpenCode owns model job execution.
- Codex quota uses the owned session integration's selected native OAuth identity; see [Provider accounts](PROVIDER_ACCOUNTS.md).

### Replay contract

The ordered-content SQL in `packages/opencode-plugins/src/opencode/session-pruning/message-storage.ts` reads split `session_part` rows in ordinal order, then inline content, including mixed messages. History/search, navigation, gallery, pruning and Mission assistant projections share the storage contract. `planner.ts` in the same directory hashes the `SessionLegacy` projection and preserves surviving stored parts on write. See [stored-part coverage](SESSION_HISTORY_QUERIES.md#stored-part-coverage).

The canonical assistant text carries `native`; completed compaction carries `metadata`. Replay uses the native schema's `metadata.keepID` and `metadata.recent` for kept content, and `native.messages` for provider compaction. `packages/server-rs/src/opencode/admission.rs` checks the declared canonical fields, while the plugin reads stored data through `SessionLegacy`. Preserve original cursor bytes and directory-based placement checks at the server boundary.

### Capability-checked loaded-only pending recovery

`GET /api/workspaces/:id/pending-requests` (`packages/server-rs/src/sessions/pending.rs`) validates the bootstrap root and candidate ownership, then calls the fixed `codenomad.pending-requests/snapshot` RPC. Cold activation targets the owned root with up to 15 seconds inside a 30-second route budget; a warm root can reactivate once after a recognized native missing-RPC response. Dispatch and publication retain the original connection and placement fences. Only a strict HTTP 400 native `RpcError` with `rpc.unavailable` or `rpc.method_not_found` establishes unsupported capability; ordinary failures stay non-authoritative.

`packages/opencode-plugins/src/opencode/session-pruning/pending-snapshot.ts` reads the native loaded Location map through existing-only leases and rechecks identity. Cold directories can contribute empty coverage without loading them. The plugin caps the read at 64 directories, 2,048 loaded keys, 1,024 requests of each kind per placement and 4 MiB output. Preserve read bounds, per-kind mutation fences and settlement tombstones; see [Native interruption UX](NATIVE_INTERRUPTION_UX.md).

### Fixed pruning broker admission

Pruning, history, navigation and media brokers (`packages/server-rs/src/sessions/`) prepare the exact caller-authorized native Location before using a fixed RPC. Keep the captured connection, workspace and placement fences through readiness, revalidate ownership immediately before dispatch and fence publication after I/O. Extension media also checks the exact package grant (`packages/server-rs/src/extensions/scripts.rs`). Use the original request budget through preparation and dispatch.

## Agent conventions

- Build plugins with `packages/opencode-plugins/package.json`; `packages/opencode-plugins/scripts/native-plugin-build.mjs` externalizes Effect and the public plugin SDK so daemon-loaded plugins share the host runtime. The first-line `CodeNomad plugin IDs` descriptor is covered by the payload digest.
- Provisioning follows the authenticated daemon's first discovery directory from `GET /api/config` (`packages/server-rs/src/extensions/provision.rs`). Keep changing leases outside the watched tree in the sibling `.codenomad/<root-hash>/` namespace. Verify payload digest and regular-file identity before publishing the entry and lease. `packages/server-rs/src/extensions/artifact.rs` owns bounded verification and atomic repair; `packages/server-rs/src/extensions/lifecycle.rs` binds installations to the captured connection, follows readiness and renews lease contents. Shutdown releases owned leases; retained payloads are content-addressed. The Rust host handles plugin-root filesystem access on its own execution host.
- Targeted pruning readiness uses a fresh `<lease>.prepare/<nonce>.json` and an exact `<nonce>.ack` plus live `<incarnation>.scope` proof (`packages/server-rs/src/extensions/readiness.rs`, `packages/opencode-plugins/src/opencode/desktop-plugin-readiness.ts`). The five-second backend budget includes Location activation; authorize before reading the Location catalogue. Match version, nonce, lease, directory, expiry and incarnation. Keep bounded capacity, owner-checked cleanup and lease checks; missing proof fails closed.
- The memory tool follows live lease demand (`packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts`). The backend rechecks enablement and session provenance on every operation. Keep revision-conditional deletion and never replay an uncertain write.
- Enabled Rune panel scripts with `opencode.agents` contribute bounded files to pruning leases (`packages/server-rs/src/extensions/scripts.rs`). The pruning plugin registers agent and skill transforms once before following presence (`packages/opencode-plugins/src/opencode/extension-agents.ts` and `packages/opencode-plugins/src/opencode/session-pruning/desktop-plugin.ts`). It changes contents and reloads the catalogues as lease demand changes; user definitions take precedence. The Design agent and skills ship in the [Design panel](https://github.com/NeuralNomadsAI/CodeNomad-Panels).
- The shared upstream event relay (`packages/server-rs/src/events/bridge/`) preserves per-session ordering, verifies Location ownership and targets resync after a failed route lookup. Session moves notify eligible old and new recipients. The SSE hub (`packages/server-rs/src/events/hub.rs`) bounds subscriber backlogs and offers resynchronization on overflow. Keep slow recipients independent.
