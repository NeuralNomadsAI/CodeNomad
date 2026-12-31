# codenomad-rs

Rust server for CodeNomad: it serves Rune's HTTP/SSE/WebSocket API and connects to the shared OpenCode daemon. The desktop host starts the server automatically; for a standalone server, see [Launch](#launch).

## Desktop host

Rune (`packages/rune-app/src/platform/host/`) starts `codenomad-rs serve --desktop-daemon` with the launch contract below, or attaches to the one already running. The server outlives the windows until **Settings → Info → Troubleshooting → Stop server**; see [architecture](../../dev-docs/architecture.md#from-a-desktop-launch-to-a-connected-window). `CNRS_FIXTURE_PANIC=1` (fixtures only) panics at startup to check the backtrace the host logs.

## Launch

Run `serve` from the intended workspace root, or set it with `--workspace-root <path>`. By default, the server rejects workspace directories outside that root.

Browser access, including password setup, requires a UI bundle. Place the [Rune WebAssembly bundle](../../BUILD.md#web--webassembly-bundle) or a supplied Solid bundle in `public/` beside the binary, or pass `--ui-dir <path>` to `serve`.

- **Paired headless access:** `codenomad-rs serve --remote-control` starts or resumes Remote Control under the configuration's owner lease, without requiring a password. Startup prints a one-use pairing link and QR code only in a terminal. Run `codenomad-rs pair` in a terminal as the server user with the same configuration for a fresh link, or [approve another device from a paired one](../../docs/help/en/remote-control.md#add-device-from-paired-one). Without a password, loopback sign-in requires a bootstrap token requested with `--generate-token`.
- **Local password:** For a fresh profile, run `codenomad-rs serve --generate-token`. On the host, use the printed **Local Connection URL** and token to open `<Local Connection URL>/auth/token#<token>`, then save a persistent password in **Settings → Remote Access**. Start without the token flag thereafter using the same profile. Alternatively, set `CODENOMAD_SERVER_PASSWORD` and run `codenomad-rs serve`.

Use `pair --invite --name <label> [--days N]` to create a one-use tunnel invitation valid for 7 days by default (1–30). `pair --invites` lists invitation dates and use; `pair --revoke-invite <name> [--with-devices]` revokes the invitation and optionally its paired device. Run these commands on the tunnel host as the server user with the same configuration.

`src/host/cli.rs` parses launch flags and their environment equivalents. `--config` selects a directory or YAML file (default `~/.config/codenomad/config.yaml`). `src/settings/` owns `config.yaml`, `state.yaml` and the stable server identity claim; owner patches preserve unrelated keys and refuse unreadable documents. The backend keeps instance records, auth/TLS data, paired devices, memory and permission receipts under the selected storage directory.

`serve` prints its local and remote addresses and, with `--generate-token`, a bootstrap token. With `CODENOMAD_NATIVE_PARENT=1`, `src/host/native_parent.rs` exchanges native requests with the desktop parent; `codenomad:shutdown` drains the server and returns `CODENOMAD_SHUTDOWN_STATUS:complete|incomplete`. `--log-level` and `--log-destination` control the Rust log file (`src/host/log_file.rs`).

Use `codenomad-rs upgrade [stable|preview|alpha]` on a portable server archive. It replaces the executable and `public/` in the executable's directory. `upgrade --check` can run while the server is up; stop the backend before applying an upgrade, then start it again. Both modes require the updater public key embedded at build time (`src/host/upgrade/mod.rs`); set `TAURI_UPDATER_PUBKEY` to the intended feed's base64-encoded minisign public key before compiling a source build. The updater requires `latest-rune.json.sig` for stable versions and verifies it on prereleases when present. It verifies the archive signature before installation on every feed.

For a [signed user-service installation](install/README.md), use the service update procedure, which admits a signed release alongside the existing ones. Never replace files in a service-managed release directory in place: the active release and rollback target must remain unchanged.

Use an IP literal or `localhost` for `--host`. An HTTP-only standalone launch requires the host to resolve to `127.0.0.1`; leave `--host` unset or use `127.0.0.1` or `localhost`. `--launch` is rejected; start the client separately.

With HTTPS enabled, `--host 0.0.0.0` listens on all IPv4 interfaces; `--host ::` listens on all IPv6 interfaces and enables IPv4 on the same socket when the OS permits dual stack (`src/host/mod.rs`). `CODENOMAD_LOCKED_HOST` takes precedence over `--host` and `CLI_HOST`. With `--host-from-config` and no address override, a native desktop launch uses `0.0.0.0` for `server.listeningMode: all` in the selected configuration, and `127.0.0.1` otherwise. Only local requests may change the saved listening mode. HTTPS application routes use paired-device admission; `CODENOMAD_REMOTE_CONTROL=disabled` disables pairing. The local URL always points to the HTTP listener on `127.0.0.1`.

`CODENOMAD_ALLOWED_ORIGINS` accepts comma-separated, canonical HTTP(S) origins and refuses invalid entries at startup. Only its HTTPS entries extend the direct listener's accepted `Host` values and, for non-loopback and non-unspecified hosts, its pairing origins. The local status API lists eligible aliases in `directOrigins` for Rune's HTTPS address picker. Device authentication and browser source checks use the matched HTTPS origin. A TLS-terminating reverse proxy must preserve the original `Host` and any `Origin` header and use HTTPS to reach the backend; see the [reverse-proxy example](../../docs/help/en/remote-access.md#upgrading). For generated certificates, use `--tlsSANs` for names or IPs that the proxy verifies.

`serve` reads `server.opencodeBinary` from the selected profile at startup. A saved custom executable takes precedence over automatic discovery. An empty selection, `opencode`, `opencode2`, or a path in or resolving into the private CodeNomad OpenCode runtime (`.local/share/codenomad/opencode`) uses automatic discovery.

Use `--ui-dir` to supply a static UI bundle or place it in `public/` alongside the server (macOS bundles use `Contents/Resources/public`). The HTTPS listener recognizes Rune bundles by `index.html`, `boot.js` and the WASM asset, and supplied Solid bundles by `index.html` with both Rune boot assets absent (`src/host/ui.rs`). Eligible non-HTML Solid assets, including a PWA manifest, can load before pairing (`src/auth/remote.rs`); the application entry uses device admission. Static routes negotiate encodings, including unpacking a Brotli-only WASM asset for clients without Brotli.

Set a nonempty `CNRS_SERVER_PASSWORD` before starting the positional form, `codenomad-rs <root> <identity.json> <port or 0> <opencode-binary-or-empty>` (`src/bench.rs`). This form stores data in the sibling `.data` path and defaults settings there unless `CLI_CONFIG` is set. It also reads `CLI_UNRESTRICTED_ROOT`, `CNRS_HTTPS_*` and `CNRS_TLS_*`.

## Architecture

```
Rune client ─HTTP + SSE─▶ codenomad-rs ──HTTP, basic auth, loopback──▶ OpenCode daemon
   local: cookie session                    │  /instance relay, database reads, agent tools
   remote: paired device over HTTPS         └─ event stream ◀── daemon /api/event
```

| Path | Role |
|---|---|
| `src/main.rs` | Startup and route assembly per domain; local and HTTPS listeners |
| `src/host/` | `serve` options, stdout lines and stdin commands, native requests to the desktop host, UI bundle and dev proxy |
| `src/app.rs`, `config.rs` | Shared state and JSON error shape; production settings from the environment |
| `src/bench.rs`, `src/bench/` | Positional launch and fixture configuration (`CNRS_FIXTURE_*`) |
| `src/meta.rs`, `service.rs`, `workspaces.rs`, `storage.rs` | Server identity, user service mode, workspace lifecycle, per-instance documents |
| `src/settings/` | YAML owner reads and merge patches, Missions conditions, server identity, OpenCode config file editor |
| `src/auth/` | Local password session (`auth.json`, bootstrap token, `/login`); paired devices, HTTPS admission, TLS |
| `src/auth_types/` | Shared route predicates and request types. Local, remote and preview handlers use `is_integrations_path` to preserve `Cache-Control: no-store` on integration refusals. |
| `src/remote_control/` | Tunnel ownership and launch resume, paired-device management, and the local `pair` command |
| `src/opencode/` | Shared daemon connection, executable validation and update status, OpenCode installation and updates without Node or npm (`install/`) |
| `src/opencode_proxy/` | Workspace `/instance` relay, mutation admission and dispatch |
| `src/events/` | Per-session daemon event routing and SSE backlog thresholds (4 MiB per subscriber, 32 MiB shared). The per-subscriber threshold excludes the largest queued frame. Backlogs fold superseding events; overflow triggers workspace resynchronization. |
| `src/files/`, `search/`, `git/` | Project files and links, folder browser (any local folder with `--unrestricted-root`), file search, Git status/diff/history/mutations |
| `src/worktrees/` | Owned checkouts, linked worktrees, location ownership, deletion fence |
| `src/sessions/` | Pending requests, permission receipts, permission modes, favorites, history navigation |
| `src/memory/` | Agent memory: private Git store, Preferences routes, native tool bridge |
| `src/tool_link.rs`, `src/agent_tools.rs`, `src/help/` | Tools given to OpenCode over `client-mcp`: the links the Mission tools share, the wait of a send for them, [`codenomad.memory`](../../dev-docs/AGENT_MEMORY.md#native-tool), [`codenomad.direct`](../../dev-docs/DIRECT_CHANNEL.md#the-agent-tool), [`codenomad.session_search`](../../dev-docs/SESSION_HISTORY_QUERIES.md#agent-search-tool) and [`codenomad.help`](../../dev-docs/AGENT_MEMORY.md#native-tool) |
| `src/extensions/` | Panel extensions |
| `src/opencode_folder.rs`, `older_install.rs` | OpenCode's configuration folder; removal of the plugin entries an older CodeNomad installed |
| `src/subagent_depth/` | `subagent-depth` settings and JSONC edits |
| `src/sidecars/` | SideCars: `config.yaml` records, port probe and events; HTTP and WebSocket proxy on loopback and opted-in direct HTTPS |
| [`src/usage/`](src/usage/) | Settings › Stats: service totals, the display cache in `state.yaml` and [filtered project and tool usage](../../dev-docs/SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#reading-project-stats-without-changing-the-saved-period) |
| `src/provider_usage/` | Conversation Status usage: native session ownership, cached built-in quota readers, and bounded location-scoped RPC to the user's OpenCode plugins |
| `src/previews/` | Preview tokens, cookie-free HTTP/WS proxy and bounded document rewriting; saved-profile HTTP(S) and SSH relay generations, isolated loopback origins and paired-device path capabilities |
| `src/missions/` | One-time and recurring Mission HTTP admission and observation, exact receipts, family controls; `engine/` runs the [Rust engine](../../dev-docs/MISSIONS_ENGINE.md). |
| `src/automation/` | `inspect`, `act` and `screenshot` tools and the `automation-bridges/` registration by which servers see each other; browser and window requests forwarded to the desktop host; the server's own diagnostics |
| `src/shared/` | Cross-domain helpers |
| `contracts/`, `tests/fixtures/` | Checked-in schemas and request/response cases |
| `install/` | User-service install, signed updates and rollback for Windows and Linux ([README](install/README.md)) |

## Develop

Set `CNRS_MUTATION_FENCE_TRACE` to trace session input (`src/opencode_proxy/request.rs`) and linked-worktree deletion (`src/worktrees/linked/remove.rs`).

Run from the repository root:

```sh
cargo +1.99.1 test --locked --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 fmt --manifest-path packages/server-rs/Cargo.toml -- --check
cargo +1.99.1 build --release --locked --manifest-path packages/server-rs/Cargo.toml
```

Workspace agent controls (`src/opencode/controls.rs`) relay native model changes, permission replies, Form replies and cancellation, and interruption. Exact pending-request reads fence settlement; native confirmation supplies durable CodeNomad permission receipts and reasons (`src/sessions/receipts.rs`). Malformed decisions, oversized reasons, invalid interruption options and stale requests are refused. Before forwarding, the bounded root proof checks the opened checkout and common Git identity without enumerating sibling worktrees.

`src/sessions/permission_mode/` owns conversation permission mode records in private `sessionPermissionBlocks` state. Creation and fork evidence can record copied rules. An owned root block is rewritable; verified copied deny rules can refresh additively. Sends, native events and reconnects refresh known targets; exact native deletion clears their records.

Prompt forwarding keeps native fields (`text`, `files`, `agents`, `skills`, `metadata`, `resume`, `id`, `delivery`) and their native validation. Prompt bodies admit 32 MiB of JSON. Up to ten inline `files[].uri` data payloads share [20 MiB of decoded bytes](../../dev-docs/PROMPT_DELIVERY.md#which-attachment-limit-applies). One file can use the entire allowance. The inline budget precedes Location and file-path ownership. Known body selectors and `x-codenomad-location` retain their ownership checks; conflicting explicit directories and context return 400. Project file URI/path ownership is checked before forwarding; HTTP(S) and data URI keep their native meaning. Other relayed mutations keep their 1 MiB bound. Rejected bodies drain up to 64 KiB beyond their admission bound, for at most two seconds, to preserve the HTTP 413 response under both declared and chunked framing.

Slash commands retain native `name`, `text`, delivery and attachment fields inside the 1 MiB mutation bound. Sends read the profile environment at admission, preserve native session ownership and use the same validated connection for the environment and input writes.

Prompt and command sends and session instruction writes accept sessions in existing subfolders of the opened workspace or a live linked checkout. The proxy verifies the physical directory and native checkout registration before writing. A directory selector on an instruction write must resolve to the native session directory.

The proxy reserves `x-codenomad-before-dispatch: 1` for refusals before dispatch. Once the dispatch gate opens, transport failures leave delivery unconfirmed; relayed responses retain only the allowlisted native headers.

Instance storage accepts workspace IDs and directory keys. A verified linked checkout of an open project uses its supplied directory spelling as the document key. The shared GET and PUT carry the same document.

The OpenCode installer verifies registry integrity and requires consent before changing a detected incompatible npm installation (`src/opencode/install/`).

Prompt parsing treats an empty body as `{}`. A nonempty body must be an `application/json` object; a different content type or invalid body receives HTTP 400 (`src/opencode/prompt.rs`).
