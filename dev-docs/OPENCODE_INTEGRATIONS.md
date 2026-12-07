# OpenCode integrations

An integration connects OpenCode to an application. The public [integration specification](https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/spec) describes the `opencodeIntegration` package marker and RPC contract. CodeNomad recognises the `native` (application host), `vendor-mcp` (vendor MCP server) and `api` families.

## Contract

`packages/server-rs/src/integrations/contract.rs` parses native outputs for spec marker version 0 and RPC contract 1. The backend selects the RPC ID from the reviewed catalog and calls fixed methods. Validate each output before projection; unknown fields are dropped, except that `bindingRead` has a closed schema including its authority and binding objects. Status markers must match the catalog ID and family. Host labels, document names and application versions must also pass the path check.

Integration routes in `packages/server-rs/src/integrations/mod.rs` use strict request selectors and `Cache-Control: no-store`. Inventory GET validation and read failures return `{ error }`; installation and attachment refusals use fixed business codes. Use fixed route templates for diagnostics (`packages/server-rs/src/bench.rs`); never log request parameters, native errors, host tokens, ports or script handles. The event bridge in `packages/server-rs/src/events/bridge/mod.rs` projects `rpc.neuralnomads.<app>.status_changed` and `.hosts_changed` as payload-free notifications with their Location.

## Catalog

`packages/server-rs/src/plugin_controls/catalog.rs` reads the unauthenticated GitHub Releases API for `NeuralNomadsAI/opencode-integrations`. It selects the highest `catalog-v<n>` on the first qualifying page (up to five pages, ignoring drafts and prereleases) and fetches its exact `catalog.json` asset via the API. Limits are 1 MiB per list page, 256 KiB and 64 entries for the asset, and ten seconds per refresh. Validation rejects duplicate IDs, packages, plugin IDs and RPC IDs.

Refreshes share one in-flight operation and a 30-second attempt window. The release list uses an ETag when reusable; assets are keyed by tag, asset ID and update time. Rate-limit responses can defer refresh for up to an hour. The last valid catalog persists as `integrations-catalog.json` under the backend data directory. Reads report `fresh`, `stale` with the last valid catalog, or `unavailable`. `Prefer: codenomad-cached-catalog` may return the known catalog during a refresh; a newly fetched revision publishes `integrations.catalogChanged`. Keep refresh demand-driven.

## Recognition and state

`packages/server-rs/src/integrations/recognition.rs` recognises entries from the workspace's native plugin snapshot, by package name (including npm alias target), catalog Git prefix or native plugin ID. An exact disable rule can identify an inactive integration. A failed runtime entry without an ID correlates only through one recognised declaration of its exact target. Shared sources, conflicting IDs and competing runtime candidates are ambiguous; withhold runtime attribution and RPC calls.

`GET /api/workspaces/{id}/integrations?directory=…` returns the catalog projection for an owned Location. `packages/server-rs/src/integrations/reader.rs` assigns `absent`, `inactive` or `failed` from recognition and calls `status` only for unambiguous loaded entries, four calls at a time with eight seconds per call. A missing RPC gives `unsupported`; timeout or transport failure gives `unknown`; ambiguous recognition, invalid output or a marker mismatch gives `non-conforming`. A valid reply gives `ok` with projected status. Authority is rechecked before a queued call and before responding. Documentation links are restricted to the catalog entry's canonical directory or plugin README in the official repository.

The query parser also recognises `workspaceID`; Location authorization rejects it with HTTP 403 (`packages/server-rs/src/plugin_controls/engine.rs`). Use `directory` to select the Location.

Writable source/rule references carry scope, index and an optional confirmed document revision. Rune correlates these references only when scope and index match, the declaration's path matches the scope's exact write target under server path rules, and the nonempty revision matches that target (`packages/rune-app/src/shell/status_services/plugins.rs`). A native inventory ID can identify the display row independently of removal authority.

### Installation by catalog ID

`POST /api/workspaces/{id}/integrations/{integrationId}/install?directory=…` accepts `{ scope }`. `packages/server-rs/src/integrations/install.rs` derives `<package>@<range>` from a fresh or stale valid catalog and uses the [ordinary serialized add](PLUGIN_CONTROLS.md#source-declarations), pinned to the original connection and physical Location. Native integrations require Global. Ambiguous entries and an existing source or runtime entry are refused; retained activation rules alone allow installation.

Success returns `{ scope, spec, reloadPending: true }`. A post-write authority failure returns `uncertain`: reconcile before another explicit action. Rune creates its pending hint only after a confirmed write and follows the ordinary source install/reconciliation path.

## Application attachment

Native host routes below share `/api/workspaces/{id}/integrations/{integrationId}` and the `directory` query. The server requires one recognised, active native integration:

| Route | Request | Response |
|---|---|---|
| `GET /hosts` | — | `{ offers }` (at most 16) |
| `GET /binding` | `sessionID` query | `{ state: "attached", label }`, `{ state: "none" }` or `{ state: "unknown" }`; request refusals below |
| `POST /attach` | `{ offerID, sessionID }` | `{ outcome: "attached" \| "busy" \| "gone" \| "refused" }` |
| `POST /detach` | `{ sessionID }` | `{ outcome: "detached" \| "none" }` |

`packages/server-rs/src/integrations/attachments.rs` uses one eight-second deadline per operation. Session-scoped calls recheck the exact native session and its canonical Location around RPC and metadata operations, including connection, principal and workspace ownership. Hosts and attach verify the status marker and refuse an `unsupported` host before reading offers. Attach re-reads offers and requires a compatible match. Detach goes straight to `detachHost` after authorization, so it can run after the application closes or becomes unsupported. Binding reads use exact native session lookup, validate complete authority for `attached`/`none`, and project only the state and safe label. Inconclusive reads return `unknown`; invalid, unauthenticated and forbidden requests return HTTP 400, 401 and 403 respectively. A Location ownership refusal is forbidden.

Attach and detach serialize per session. Attach writes `metadata["codenomad.integrationAttachment"] = { integration, label, attachedAt }` after a successful attachment; detach removes it for `detached` or `none`. The backend reads the current metadata before replacing the native metadata object to preserve its other keys. Live plugin bindings own attachment state.

### Confirmed source removal

The [source mutation contract](PLUGIN_CONTROLS.md#mutation-guarantees) applies to integrations. The exact declaration and dependent rules determine removal; the catalog, host availability and binding count are outside this operation. Keep attachment hints, application files and the native package cache intact. Reconcile native reload and attachment display separately.

### Application installation

`POST /api/workspaces/{id}/integrations/{integrationId}/install-host?directory=…` takes `{}` and returns only `outcome`: `installed`, `updated`, `unchanged`, `refused` or `failed`. The backend validates active recognition and status then calls `installHost({ target: "default" })` on the OpenCode machine. Authorization uses the known/persisted catalog without a network refresh, and needs neither a session nor an offer.

The route refuses WSL before catalog or installer IO, including a Linux backend reporting `WSL_DISTRO_NAME` or a Microsoft kernel. An unreadable Linux kernel identity also fails closed. Never replay an install request after an uncertain result.

## UI read model

Rune's **Status → Plugins** (`packages/rune-app/src/shell/status_services/plugins_view.rs`) presents the integration name, installed package version, scope switches and one application/connection state line. Native integrations have a locked Project switch. The row menu offers the reviewed documentation link and, when supported, the application install/update/reinstall action alongside ordinary plugin actions. Integration dialogs use the active backend and Location. Application confirmation (`packages/rune-app/src/settings/integrations/installation.rs`) displays the integration version from its `status` RPC and names the OpenCode machine. Navigation, reconnect and relevant invalidations revoke unsent consent.

**Add an integration…** opens the reviewed catalog with family, scope and catalog availability. Its install and host actions live in `packages/rune-app/src/shell/status_services/plugins/integration_actions.rs`; shared catalog UI lives in `packages/rune-app/src/settings/integrations/`. Plugin, integration and catalog events dirty the view. `packages/rune-app/src/shell/status_services/plugins.rs` reads only when visible and expanded, holds back refresh while a write is unresolved and discards results superseded by navigation or invalidation.

## Test fixtures

- `cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml integrations` exercises the HTTP routes against the mock OpenCode server in `packages/server-rs/src/integrations/tests/mod.rs`, covering recognition, output projection, consent boundaries, pinned Location/connection, WSL refusal and remote admission.
- `cargo +1.99.1 test --manifest-path packages/rune-app/Cargo.toml status_services` covers the Rune panel's row correlation, refresh, installation and consent.
