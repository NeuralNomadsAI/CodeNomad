# OpenCode integrations

An integration connects OpenCode to an application. The public [integration specification](https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/spec) describes the `opencodeIntegration` package marker and RPC contract. CodeNomad recognises the `native` (application host), `vendor-mcp` (vendor MCP server) and `api` families.

## Contract

`packages/server-rs/src/integrations/contract.rs` parses native outputs for spec marker version 0 and RPC contract 1. The backend selects the RPC ID from the reviewed catalog and calls fixed methods. Validate each output before projection; unknown fields are dropped, except that `bindingRead` has a closed schema including its authority and binding objects. Status markers must match the catalog ID and family. Host labels, document names and application versions must also pass the path check.

Integration RPC definitions registered with OpenCode omit JSON Schema `pattern`, which its importer rejects. Handlers enforce the omitted input constraints, such as the offer and session ID formats checked by the fixture registry (`scripts/fixtures/fake-integration/index.mjs` and `core.mjs`). The Rust reader separately validates output shapes, bounds and patterns before projection. The `bindingRead` authority carries service generation, registry generation and a safe-integer revision; the HTTP projection carries state and, for an attached binding, a display label. Use the catalog and inventory to recognise an integration. Native `rpc.unavailable` and `rpc.method_not_found` both indicate an unsupported RPC; application host availability comes from validated `status.host.state`.

For each discovered service, the vendored headless client (`scripts/fixtures/fake-integration/vendor/opencode_service.py`) prepares candidate Locations with a payload-free `status` call. It retries only status reads returning a tagged `rpc.unavailable` with HTTP 400 or 404. It can try another Location during preparation. Once it sends `advertise` or `withdraw` using the selected Location's remaining deadline, it stops trying Locations for that service even if the mutation returns unavailable.

Integration routes in `packages/server-rs/src/integrations/mod.rs` use strict request selectors and `Cache-Control: no-store`. Inventory GET validation and read failures return `{ error }`. A decoded workspace path parameter over 100 UTF-16 units gets the unmatched-route response, HTTP 404 with `{ "message": "Not Found" }`. Unauthorized installation and attachment refusals return the standard HTTP 401 `{ "error": "Unauthorized" }` body; other installation and attachment refusals return `{ error, code }` with fixed business codes. Use fixed route templates for diagnostics (`packages/server-rs/src/bench.rs`); never log request parameters, native errors, host tokens, ports or script handles. The event bridge in `packages/server-rs/src/events/bridge/mod.rs` projects `rpc.neuralnomads.<app>.status_changed` and `.hosts_changed` as payload-free notifications with their Location.

## Catalog

`packages/server-rs/src/plugin_controls/catalog.rs` reads the unauthenticated GitHub Releases API for `NeuralNomadsAI/opencode-integrations`. It selects the highest `catalog-v<n>` on the first qualifying page (up to five 100-entry pages, ignoring drafts and prereleases) and fetches its exact `catalog.json` asset via the API. Follow same-origin `rel="next"` links and select the asset URL from the API origin. Limits are 1 MiB per list page and 256 KiB and 64 entries for the asset. A ten-second deadline covers release discovery and asset download; disk persistence follows the timed step. Validation rejects duplicate IDs, packages, plugin IDs and RPC IDs.

Refreshes share one in-flight operation and a 30-second attempt window. The release list uses an ETag when reusable; assets are keyed by tag, asset ID and update time. Rate-limit responses can defer refresh for up to an hour. The last valid catalog persists as `integrations-catalog.json` under the backend data directory. Reads report `fresh`, `stale` with the last valid catalog, or `unavailable`. `Prefer: codenomad-cached-catalog` may return the known catalog during a refresh; a newly fetched revision publishes `integrations.catalogChanged`. Keep refresh demand-driven.

The conditional ETag request is for page one. A new asset revision downloads again even if the release tag matches. HTTP 403/429 `retry-after` or `x-ratelimit-reset` can defer attempts; failed refreshes retain the last valid catalog with its `fetchedAt`. `unavailable` carries an empty catalog. Read this catalog through the shared backend source; never add a bundled copy or a polling timer.

## Recognition and state

`packages/server-rs/src/integrations/recognition.rs` recognises entries from the workspace's native plugin snapshot, by package name (including npm alias target), catalog Git prefix or native plugin ID. An exact disable rule can identify an inactive integration. An ID-less failed runtime entry can correlate only if its source is `RuntimeSource::Package` and exactly one recognised declaration has the same target. Shared sources, conflicting IDs and competing runtime candidates are ambiguous; withhold runtime attribution and RPC calls.

`GET /api/workspaces/{id}/integrations?directory=…` returns the catalog projection for an owned Location. `packages/server-rs/src/integrations/reader.rs` assigns `absent`, `inactive`, `failed` or `non-conforming` from recognition and calls `status` only for unambiguous loaded entries, four calls at a time with eight seconds per call. Entries qualify whether or not inventory advertises `features.rpc`: plugins can register RPCs in setup, and the reply decides method support. For a JSON HTTP 400 tagged `RpcError`, `rpc.unavailable` and `rpc.method_not_found` map to `unsupported`, and `rpc.invalid_output` maps to `non-conforming`. Other HTTP, transport or response-read failures from the status RPC map to `unknown`, including timeouts. In a readable HTTP 200 JSON reply, a missing or invalid `output` or mismatched marker gives `non-conforming`; a conforming reply gives `ok`. Authority is rechecked before a queued call and before responding; lost Location ownership fails the inventory request with HTTP 403, and a changed OpenCode connection with HTTP 503. Documentation links are restricted to the catalog entry's canonical directory or plugin README in the official repository.

The query parser also recognises `workspaceID`; Location authorization rejects it with HTTP 403 (`packages/server-rs/src/plugin_controls/engine.rs`). Use `directory` to select the Location.

Writable source/rule references carry scope, index and an optional confirmed document revision. Rune correlates these references only when scope and index match, the declaration's path matches the scope's exact write target under server path rules, and the nonempty revision matches that target (`packages/rune-app/src/shell/status_services/plugins.rs`). A native inventory ID can identify the display row independently of removal authority.

An exact disable rule supplies recognition. Source and runtime attribution are computed separately: `plugin.declared` means a recognised source exists, and `plugin.runtime` describes a loaded or failed inventory entry when present. Ambiguous recognition returns `non-conforming` with `ambiguous: true` and withholds the runtime and shared or foreign source attribution. A mismatched status marker also returns `non-conforming`, with the source and runtime facts preserved and the `ambiguous` field omitted. The HTTP view projects display metadata, configuration references, package facts and runtime state. The backend keeps catalog `rpc`, `sources` and `package` server-side and uses the catalog RPC ID to call `status`. A validated status contributes its integration version and any host, connection and notice fields. The connection projection carries only `offers` for native integrations, and only `state` for other families, with `attached` and `available` suppressed. `attachedSessions` is used for validation only. Exact binding reads own conversation-level attachment.

### Installation by catalog ID

`POST /api/workspaces/{id}/integrations/{integrationId}/install?directory=…` accepts `{ scope }`. `packages/server-rs/src/integrations/install.rs` derives `<package>@<range>` from a fresh or stale valid catalog and uses the [ordinary serialized add](PLUGIN_CONTROLS.md#source-declarations), pinned to the original connection and physical Location. Native integrations require Global. Ambiguous entries and an existing source or runtime entry are refused; retained activation rules alone allow installation.

Success returns `{ scope, spec, reloadPending: true }`. Usual refusals are `not-found` (404), `forbidden` (403), `global-only` or `refused` (422), `ambiguous`, `duplicate` or `stale` (409), and `unavailable` or `timeout` (503). The pinned Location and connection are checked again after the write; a failed check at that point returns HTTP 503 with the distinct code `uncertain`. Reconcile before another explicit action. Rune creates its pending hint only after a confirmed write and follows the ordinary source install/reconciliation path.

## Application attachment

Native host routes below share `/api/workspaces/{id}/integrations/{integrationId}` and the `directory` query. The server dispatches their RPCs for one recognised, active native integration:

| Route | Request | Response |
|---|---|---|
| `GET /hosts` | — | `{ offers }` (at most 16) |
| `GET /binding` | `sessionID` query | `{ state: "attached", label }`, `{ state: "none" }` or `{ state: "unknown" }`; request refusals below |
| `POST /attach` | `{ offerID, sessionID }` | `{ outcome: "attached" \| "busy" \| "gone" \| "refused" }` |
| `POST /detach` | `{ sessionID }` | `{ outcome: "detached" \| "none" }` |

`binding`, `attach` and `detach` validate `sessionID` before native I/O: 1–128 ASCII letters, digits, underscores or hyphens, beginning with `ses`. Attach accepts an 8–64 character `offerID` with the same character set (`packages/server-rs/src/integrations/contract.rs`).

`packages/server-rs/src/integrations/attachments.rs` uses one eight-second deadline per operation. Session-scoped calls recheck the exact native session and its canonical Location around RPC and metadata operations, including connection, principal and workspace ownership. Hosts and attach verify the status marker and refuse an `unsupported` host before reading offers. Attach re-reads offers and requires a compatible match. Detach goes straight to `detachHost` after authorization, so it can run after the application closes or becomes unsupported.

Binding reads use exact native session lookup, validate complete authority for `attached`/`none`, and project only the state and safe label. Of binding service errors, invalid, unauthenticated and forbidden requests propagate as HTTP 400, 401 and 403 respectively, including 403 for a Location ownership refusal. Other failures, including inactive or missing integrations, unsupported binding RPCs and timeouts, return HTTP 200 with `{ state: "unknown" }`. `read_binding` in `crates/codenomad-client/src/settings/integrations.rs` maps every unsuccessful HTTP response, including 403, to `BindingState::Unknown`.

The exact Location check refuses a session moved to another worktree, even on the same backend. Binding reads use native `session.get` by exact ID and the plugin's fixed `bindingRead` RPC; keep session enumeration and stored metadata out of binding authority. An authoritative `none` is a conforming reply with its complete authority object.

Attach and detach serialize per session. Attach writes `metadata["codenomad.integrationAttachment"] = { integration, label, attachedAt }` after a successful attachment; detach removes it for `detached` or `none`. The hint uses catalog ID, the offer label and Unix milliseconds. The backend reads the current metadata immediately before replacing the native metadata object to preserve its other keys. Other native clients share whole-object replacement semantics. Live plugin bindings own attachment state. An HTTP error can follow a successful native attach or detach if the subsequent metadata update or ownership check fails. Read the binding again before retrying.

### Confirmed source removal

The [source mutation contract](PLUGIN_CONTROLS.md#mutation-guarantees) applies to integrations. The exact declaration and dependent rules determine removal; the catalog, host availability and binding count are outside this operation. Keep attachment hints, application files and the native package cache intact. Reconcile native reload and attachment display separately.

### Application installation

`POST /api/workspaces/{id}/integrations/{integrationId}/install-host?directory=…` takes `{}` and returns only `outcome`: `installed`, `updated`, `unchanged`, `refused` or `failed`. The backend validates active recognition and status then calls `installHost({ target: "default" })` on the OpenCode machine, including a remote OpenCode host. Both RPCs run without a conversation or host-offer lookup. A conforming status is accepted even when the application is closed; an `unsupported` host is refused. The backend checks the complete output including optional detail before projecting the outcome. Authorization is Location-scoped and uses the known or persisted catalog without a network refresh.

Before catalog or installer I/O, the route returns `unsupported` for a workspace configured for a WSL OpenCode service, including when the backend runs on Windows. The separate Linux host check returns `unsupported` for `WSL_DISTRO_NAME` or a Microsoft kernel, and `unavailable` if it cannot read the kernel identity. Never replay an install request after an uncertain result.

## UI read model

Rune's **Status → Plugins** (`packages/rune-app/src/shell/status_services/plugins_view.rs`) presents the integration name, any installed package version and one application/connection state line on attributed activation-control and runtime rows. Scope switches belong to activation-control rows, with a locked Project switch for native integrations. An ID-less failed runtime row shows the integration name and state when Rune can correlate a writable source reference. The backend can recognise an integration from a single inherited declaration outside the write targets, but that declaration supplies no reference, so Rune shows an ordinary failed plugin row. Attributed rows offer the reviewed documentation link where available; eligible activation-control rows also offer the application install/update/reinstall action. An unmatched source row can use a correlated integration's display name, but its status is **Installing** or **Not confirmed** and its menu supplies only scoped removal and, when applicable, refresh. Integration dialogs use the active backend and Location. Application confirmation (`packages/rune-app/src/settings/integrations/installation.rs`) displays the integration version from its `status` RPC and names the OpenCode machine. Navigation, reconnect and relevant invalidations revoke unsent consent. Rune shows install feedback only if the backend session and Location generation captured at dispatch still match.

**Add an integration…** opens the reviewed catalog with family, scope and catalog availability. Native integrations show a locked **Global** scope selector. The stale catalog notice shows the date of the last valid catalog if `fetchedAt` is available. Install and host actions live in `packages/rune-app/src/shell/status_services/plugins/integration_actions.rs`; shared catalog UI lives in `packages/rune-app/src/settings/integrations/`. Plugin, integration and catalog events dirty the view. `packages/rune-app/src/shell/status_services/plugins.rs` reads only when visible and expanded, holds back refresh while a write is unresolved and discards results superseded by navigation or invalidation.

Catalog and application installation dialogs initially focus **Cancel** and require a 600 ms wait before confirmation. A recognised integration keeps ordinary package and source actions where available; ambiguous sources remain unassociated. For an eligible host, `host.action` selects **Install in application…** or **Update application…**; an absent action gives **Reinstall in application…**. Each sends the same `install-host` request. The backend checks fresh status before calling `installHost({ target: "default" })`. Reopening or refreshing Plugins reconciles its current Location; keep catalog loads and status reads on demand.

### Did the application install request leave the panel?

In **Status → Plugins**, a catalog refresh can follow either a revoked
confirmation or a failed installation. Check the HTTP method and path in the
[recovery fixtures](../packages/rune-app/src/shell/status_services/integration_recovery_tests.rs)
before interpreting the refreshed rows.

| What the fixture observes | What happened |
|---|---|
| Consent is revoked while dispatch is held | The next request is `GET /api/workspaces/owned/integrations`. The panel skipped the install POST. |
| `POST …/install-host` returns HTTP 500 | The request reached the server. The panel reads the catalog again. |
| `POST …/install-host` returns HTTP 200 with `outcome: "failed"` | The [reply handler](../packages/rune-app/src/settings/integrations/installation.rs) reports installation failure. The same catalog read follows. |

[Confirmation](../packages/rune-app/src/shell/status_services/plugins/integration_actions.rs)
pauses integration reads. The task must claim dispatch once and recheck
placement before sending. A reply or a closed reply channel releases the
pending action and marks the catalog dirty.

For the opposite order, hold the POST open and deliver an integration
change event or an old catalog result. [Polling](../packages/rune-app/src/shell/status_services/plugins/poll.rs)
keeps the previous rows and defers the next read until the action settles.
With the panel still visible, expanded and online, the fixtures regain
write access after the fresh read succeeds. For an uncertain result, follow
the [installation safety rule](#application-installation).

## Test fixtures

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml integrations` exercises the HTTP routes against the mock OpenCode server in `packages/server-rs/src/integrations/tests/mod.rs`, covering recognition, output projection, consent boundaries, pinned Location/connection, WSL refusal and remote admission.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml status_services` covers the Rune panel's row correlation, refresh, installation and consent.
- `node --test scripts/fixtures/fake-integration/fake-integration.test.mjs` checks the offer registry's 15-second lease after renewal, replacement only after a successful hello, and offer caps under concurrent announcements.
- The [native fixture cases](NATIVE_FIXTURES.md#plugins-integrations-and-settings) `integrations-recognition`, `integrations-host-install` and `plugin-removal` exercise the Rust routes against a private OpenCode daemon. The catalog fixture uses a loopback release endpoint. `scripts/fixtures/fake-integration/vendor/` holds the marker and RPC schemas and the reference Python client; `VENDORED.json` records their source revision and blob IDs. The recognition fixture validates package markers and raw RPC outputs against those schemas and scans results and shutdown logs for fixture secrets.
- The `integrations-recognition` fixture runs `python-host.py` with `-I -B`. Its audit hook confines audited file access to the private fixture root, with a read exception for the vendored client and its import cache, and limits network connections to the fixture's loopback daemon.
