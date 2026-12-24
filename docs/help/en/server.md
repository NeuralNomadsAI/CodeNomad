# Standalone server

Run `codenomad-rs` where your projects and tools live, then connect from a WebAssembly browser workspace, a native mobile app (Android or iOS), or a desktop client.

Browser and mobile access do not move execution off the host.

## Prepare the host {#prerequisites}

1. Extract the complete server archive, or [build from source](support.md#build-from-source) and place `public/` (WebAssembly UI) and `plugins/` (bundled OpenCode plugins) beside `codenomad-rs`. No Node.js runtime is required on the host to run `codenomad-rs`.
2. Put Git on the **backend process's PATH**. Git inside WSL alone does not satisfy a Windows backend.
3. Install or select OpenCode: **2.4.3** is the required minimum (**2.6.7** recommended). See [OpenCode setup](opencode.md).
4. Choose the folder from which to start the server, or pass `--workspace-root` explicitly.

Without Git, conversations remain available only in the explicitly opened physical folder; Git and worktree operations fail. Install Git and restart the backend after a PATH change. A workspace root limits opening/browsing, not agent execution: see [Security](security.md).

## Run or install {#run}

For a headless server with paired devices, see [Remote Control](remote-control.md#headless-server) or [Headless server on a local network](remote-access.md#headless-local-network).

From your workspace directory, start the extracted binary by its full path with a one-use local bootstrap token. Replace the example path below; in Windows PowerShell, use `& "C:\path\to\codenomad-rs.exe"`:

```sh
"/path/to/codenomad-rs" serve --generate-token
```

By default, `codenomad-rs` serves the WebAssembly UI bundle from `public/` beside the binary (or `Contents/Resources/public` inside a macOS `.app` bundle). Pass `--ui-dir <path>` to point to another UI bundle directory.

1. In a browser on the host, open `<Local Connection URL>/auth/token#<token>`. Use the printed **Local Connection URL** and replace `<token>` with the value printed after `CODENOMAD_BOOTSTRAP_TOKEN:`. Then [save a persistent server password](security.md).
2. On subsequent starts, omit `--generate-token`; alternatively supply `CODENOMAD_SERVER_PASSWORD` on every start.
3. Use the same binary path with `--help` to inspect its options.

`codenomad-rs` runs in the foreground. Closing the terminal or sending Ctrl+C stops that backend and its Remote Control connection. For unattended availability, run the same command under your OS process/service manager with explicit configuration, working directory, environment and restart policy. Do not put secrets in service logs or a public unit file.

Closing a browser leaves a standalone backend running. Closing a project tab detaches it immediately and CodeNomad tries to delete its backend workspace record in the background. **Restore previous state** reopens tabs from saved client state. When you leave a browser page, CodeNomad can save that state and send background requests to delete old workspace records. OpenCode sessions continue even if the CodeNomad backend shuts down. Backend-dependent features are unavailable until CodeNomad returns; see [Missions](missions.md) for the separate native scheduling lifetime.

## Addresses and ports {#addresses}

Startup prints **Local Connection URL** and **Remote Connection URL**. In HTTP-only mode, **Remote Connection URL** is a `localhost` alias for the loopback listener. Use the printed scheme and port. Loopback addresses are reachable only on the host; LAN addresses require routing and firewall access.

HTTPS prefers port **9898**. The private HTTP listener uses an OS-assigned port by default and prefers **9899** only when HTTP is explicitly enabled. With no port override, an occupied preferred port falls back to an OS-assigned port. An explicit nonzero port does not fall back; `0` requests an OS-assigned port. Ports accept integers from 0 through 65535.

For listener exposure, certificates and pairing on another device, use [Direct remote access](remote-access.md). For access without an inbound port, use [Remote Control](remote-control.md).

## Public CLI reference {#cli-reference}

Launching the desktop app (`CodeNomad`)? See [Desktop launch arguments](desktop.md#desktop-cli) for `--new-window`, desktop profiles and executable examples. This table covers the standalone `codenomad-rs` server binary.

Flags override their environment counterparts. Value-taking flags accept `--flag <value>` or `--flag=<value>`; switches do not take a value. HTTPS/HTTP values recognize `1`, `true`, `yes`, `y` and `on` as enabled, case-insensitively; use explicit `true`/`false` for clarity.

**Strict boolean environment variables** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` and `CODENOMAD_SKIP_AUTH`) enable their switches with `1`, `true`, `yes` or `on`, ignoring case and surrounding whitespace. `0`, `false`, `no`, `off`, empty/whitespace-only values or unset variables leave the switches off. Any other value prevents server startup, even with the corresponding CLI flag. A CLI flag enables its switch over a valid off value; otherwise, the `false` defaults below apply.

| Flag or command | Environment | Default and effect |
| --- | --- | --- |
| `-h, --help` | — | Print help and exit. |
| `-v, --version` | — | Print the server version and exit. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` normalizes to IPv4 loopback. Must be an IP address; IPv6 zone identifiers are rejected. HTTP always binds to `127.0.0.1` only. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS listener. At least one of HTTPS or HTTP must be enabled. |
| `--http <enabled>` | `CLI_HTTP` | `false`, or `true` with `--http-port`; use `true` to enable selection of the loopback HTTP port. Otherwise the private listener uses an OS-assigned port. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` preferred; `0` automatic. |
| `--http-port <number>` | `CLI_HTTP_PORT` | Sets the loopback HTTP port and enables HTTP unless `--http=false`; `9899` preferred, `0` automatic. An invalid value prevents startup even with `--http=false`. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Unset; PEM private key, requires `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Unset; PEM certificate, requires `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Unset; optional PEM CA chain for supplied certificates. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Unset; additional comma-separated DNS names/IPs for generated certificates. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Process working directory; local absolute directory used as the root for opening workspaces. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; allow full-filesystem browsing. Not an agent sandbox setting. |
| `--config <path>` | `CLI_CONFIG` | Resolved active default: `~/.config/codenomad/config.yaml`. Accepts a directory or YAML file for explicit placement. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Minimum level for the server log: `trace`, `debug`, `info` (default), `warn`, `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Server log file; defaults to `logs/server.log` under the configuration directory. `stdout` disables file logging. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; runtime auth username. A stored auth file retains its stored username when no runtime password overrides it. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Unset; runtime-only password, takes precedence over the managed auth file. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; characters outside letters, digits, `_` and `-` become `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; print a one-use, 60-second local bootstrap token. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; start Remote Control without requiring a password. Prints a one-use pairing link and QR code when stdout is a terminal. |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Print a fresh one-use pairing link and QR code in a terminal on the running server's host, as its user. Uses the running Remote Control tunnel by default, or the recommended direct HTTPS address when no tunnel is active; `--address` selects a direct HTTPS address and forces direct pairing even while a tunnel runs. Use the same configuration as `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Print a one-use tunnel invitation link and QR code in a terminal. Default: 7 days; range: 1–30. |
| `pair --invites` | `CLI_CONFIG` | List invitation names, creation and expiry dates, use status, and last use. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Revoke an invitation. Add `--with-devices` to also revoke the device it paired. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; bypasses password authentication on loopback HTTP only. Direct HTTPS and OpenTunnel still require a paired device. See [Security](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` beside the binary (or `Contents/Resources/public` in a macOS `.app` bundle); an explicit override serves that WebAssembly UI bundle. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Unset; proxy UI through the local HTTP listener. For development, use `--https=false --http=true`; the HTTPS listener does not proxy the dev UI. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Accepted for CLI compatibility; `codenomad-rs` serves its bundled or `--ui-dir` UI directly. |

`--launch` (`CLI_LAUNCH`) is not supported by `codenomad-rs` and exits with an error if passed. Use `--upgrade [stable|preview|alpha]` (or `codenomad-rs upgrade [stable|preview|alpha] [--check]`) on a portable server archive. The upgrade replaces the executable, `public/` and `plugins/` in the executable's directory. `--check` can run while the server is up. Stop the backend before applying an upgrade, then start it again. Both modes require the updater public key embedded at build time (`TAURI_UPDATER_PUBKEY`); a source or unsigned Preview build without the key exits before checking. The updater requires the detached manifest signature `latest-rune.json.sig` for stable versions and verifies it on prereleases when present. It verifies the archive signature before installation on every feed.

### Additional deployment environment {#deployment-environment}

| Variable | Default and scope |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; repository queried for release offers. |
| `CODENOMAD_REMOTE_CONTROL_API` | Unset: hosted OpenTunnel API. Set an `http`/`https` origin for a self-hosted relay deployment. |
| `CODENOMAD_REMOTE_CONTROL` | Unset or empty: no administrator policy. `disabled` disables Remote Control ([policy](remote-control.md#administrator-policy)); case and surrounding whitespace are ignored. Other values, including whitespace-only values, prevent startup. |
| `CODENOMAD_LOCKED_HOST` | Unset or empty: no lock; whitespace alone prevents startup. A locked address overrides `--host`, `CLI_HOST` and the listening switch ([policy](remote-access.md#administrator-policy)). HTTP stays on `127.0.0.1`; a non-loopback lock such as `0.0.0.0` prevents standalone HTTP-only startup. |
| `CODENOMAD_ALLOWED_ORIGINS` | Comma-separated exact HTTP(S) origins; invalid entries prevent startup. Only eligible HTTPS entries enable additional pairing addresses. See [Allowed origins](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Positive integers in seconds for direct session expiration (defaults: `86400` idle, `604800` absolute). |
| `NODE_EXTRA_CA_CERTS` | Optional additional PEM CA file loaded for SideCar upstream HTTPS verification and passed when starting a missing OpenCode daemon. Does not change an already running daemon. |

## Configuration and storage ownership {#storage}

Default paths below use the backend user's home. An explicit `--config` directory changes the configuration base; a YAML filename selects that file with sibling state/storage. Use one intentional configuration identity for a deployment and protect the whole directory with OS permissions.

| Owner/data | Default location or rule |
| --- | --- |
| Stable CodeNomad preferences | `~/.config/codenomad/config.yaml` |
| Mutable CodeNomad state | `~/.config/codenomad/state.yaml` |
| CodeNomad instance metadata | `~/.config/codenomad/instances/` |
| Password hash | `auth.json` beside the active YAML configuration; app-managed. |
| Generated TLS certificates and private keys | `tls/` under the configuration base. |
| Remote Control route, enabled choice and device hashes | `remote-control-devices.json` under the configuration base. |
| Temporary workspace registry and folders | `temporary-workspaces.json` and `temporary-workspaces/` under that base. |
| Installed HTML panel extensions and permission receipts | `panel-extensions.json` and `permission-receipts/` under that base. |
| OpenCode conversations, messages, service registration and provider connections | OpenCode's own global storage on the execution host, not the CodeNomad instance directory. |
| Desktop restore state | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` on Windows, `~/Library/Application Support/CodeNomad/rune` on macOS, `~/.local/share/CodeNomad/rune` on Linux); see [Desktop](desktop.md) for profile/window scope. |

Startup environment affects a newly started daemon only. Separately, the configured complete session environment is applied before each prompt, custom command or session shell request, not when preferences are merely viewed or edited. See [OpenCode setup](opencode.md).

## Events and reconnects {#events}

A reconnect is not permission to repeat a send, delete, answer or other mutation whose reply was lost. Check the resulting state first. Known pending requests and drafts are retained when recovery is incomplete; see [Permissions](permissions.md) and [Troubleshooting](troubleshooting.md).

## Maintenance and updates {#maintenance}

Use a separate directory for `--config` to isolate CodeNomad data. Different YAML filenames in the same directory share `state.yaml`, `instances/`, `auth.json` and `remote-control-devices.json`. OpenCode storage remains shared. **Settings → Info → Updates → Update feed** controls update offers in the app. The standalone `upgrade` command uses its feed argument, then a valid `CODENOMAD_UPDATE_FEED`, then the installed version label.

To update a portable server manually, stop the running process. Replace the `codenomad-rs` binary and its `public/` and `plugins/` directories together from the same release, or rebuild all three from the same source revision. Start the server again with your intended configuration and flags. The shared OpenCode service keeps running at its current version. For a [signed user-service installation](../../../packages/server-rs/install/README.md), use the service update procedure to install releases side by side. Keep the active release and rollback target unchanged: do not use in-place upgrades or manual replacement in those directories.

See [Updates](updates.md) for desktop and Android maintenance, [Build from source](support.md#build-from-source) for source-build commands, and [Providers](providers.md) for provider plan usage.
