# Standalone server

Run CodeNomad on a machine without the desktop app, such as a home server, and use it from a browser, a phone or the desktop app. Your projects and agents stay on that machine.

## Run or install {#run}

1. [Install the server](download.md#standalone-server) and check [what it needs](#prerequisites).
2. Go to the folder that holds your projects and start it:

```sh
codenomad-rs serve --remote-control
```

3. Open the pairing link it prints, on your phone or computer.

This uses [Remote Control](remote-control.md#headless-server): no password, no open port. Run `codenomad-rs --help` to see all options. If `codenomad-rs` is not on your `PATH`, start it with its full path.

### Use a browser on the same machine {#local-browser}

```sh
codenomad-rs serve --generate-token
```

Then [set a password](security.md#bootstrap) with the printed token. On later starts, leave out `--generate-token`, or set `CODENOMAD_SERVER_PASSWORD` each time.

### Use your own network {#local-network}

Without `--remote-control`, the server needs a password: [save one](security.md#bootstrap) or set `CODENOMAD_SERVER_PASSWORD`. Then, with your server's IP address:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

Next, [pair a device](remote-access.md#headless-local-network).

### Keep it running {#keep-running}

Closing a browser leaves the server running. Closing its terminal or pressing Ctrl+C stops it, and Remote Control with it. To keep it running unattended, use your system's service manager, and keep passwords out of logs and public service files.

Conversations continue in OpenCode while CodeNomad is stopped, but its own features wait for it to return. See [Missions](missions.md) for scheduled work.

## Prepare the host {#prerequisites}

- OpenCode 2.6.7 or later. See [OpenCode setup](opencode.md).
- Git on the server's `PATH`. On Windows, Git inside WSL is not enough.
- The `public/` folder beside the program. The downloaded archive includes it; if you [build from source](support.md#build-from-source), put it there.

Node.js is not needed. Without Git, you can use conversations only in the folder you opened, and Git and worktree actions fail. Restart the server after changing `PATH`.

`--workspace-root` limits which folders you can open, not what [agents can do](security.md#host-boundary).

## Addresses and ports {#addresses}

At startup the server prints its Local Connection URL and, when there is one, its Remote Connection URL. Use them as printed: an address with `127.0.0.1` or `localhost` works only on the server itself.

HTTPS uses port 9898 and HTTP, when you enable it, port 9899. If that port is busy, a free one is used. A port you set yourself must be free; `0` picks a free one.

To open the server to other devices, see [Direct remote access](remote-access.md).

## Maintenance and updates {#maintenance}

On a server installed from the archive:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` only looks, and works while the server runs. Stop the server before upgrading, then start it again. The upgrade checks the download's signature and replaces the program and its `public/` folder.

To replace the files yourself, see [Updates](updates.md). OpenCode keeps running at its current version.

### Details and limits {#upgrade-details}

- Add `stable`, `preview` or `alpha` to choose the channel. Without it, `CODENOMAD_UPDATE_FEED` applies, then the channel of your installed version. `--upgrade` does the same as `upgrade`.
- A server built from source, or an unsigned preview, cannot upgrade itself. A server that belongs to the desktop app is updated with the app.
- A [signed service installation](../../../packages/server-rs/install/README.md) keeps releases side by side: follow its procedure, and never upgrade or replace the active or rollback release in place.
- To keep two servers apart, give each `--config` its own folder. Files in the same folder share state, password and paired devices. OpenCode's data is shared in all cases.

## Public CLI reference {#cli-reference}

For the desktop app, see [Desktop launch arguments](desktop.md#desktop-cli).

A flag overrides its environment variable. Write values as `--flag <value>` or `--flag=<value>`; switches take no value.

| Flag or command | Environment | Default and effect |
| --- | --- | --- |
| `-h, --help` | | Print help. |
| `-v, --version` | | Print the version. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. An IP address or `localhost`. HTTP stays on `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. HTTPS or HTTP must be enabled. |
| `--http <enabled>` | `CLI_HTTP` | `false`, or `true` with `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` picks a free port. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; enables HTTP unless `--http=false`; `0` picks a free port. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Your PEM private key; requires `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Your PEM certificate; requires `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Optional PEM chain. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Extra names or IPs for the generated certificate, separated by commas. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Current folder. Root for opening projects. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Browse the whole disk. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. A folder or a YAML file. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (default), `warn` or `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` in the configuration folder; `stdout` writes no file. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. A saved password keeps its own user name. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Password for this run only; overrides the saved one. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Characters other than letters, digits, `_` and `-` become `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. Print a sign-in token, valid once for 60 seconds. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Start Remote Control, without requiring a password. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Removes the password: read [the risk](security.md#transport) first. |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` beside the program (`Contents/Resources/public` in a macOS `.app`). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | For development: proxy the interface over local HTTP (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Accepted, no effect. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | See [updates](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Print a one-use pairing link for the running server: through Remote Control, or directly with `--address` or when the tunnel is off. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Print a tunnel invitation, valid 7 days (1 to 30). |
| `pair --invites` | `CLI_CONFIG` | List invitations. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Revoke an invitation, and with `--with-devices` its device. |

`--launch` (`CLI_LAUNCH`) is not supported and stops with an error.

`CLI_HTTPS` and `CLI_HTTP` are on with `1`, `true`, `yes`, `y` or `on`. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` and `CODENOMAD_SKIP_AUTH` are on with `1`, `true`, `yes` or `on`, off with `0`, `false`, `no`, `off`, empty or unset. Case and surrounding spaces are ignored. Any other value turns `CLI_HTTPS` or `CLI_HTTP` off; for the other six, it stops the server from starting.

### Additional deployment environment {#deployment-environment}

| Variable | Effect |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Repository checked for releases. Default: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | `http` or `https` origin of a self-hosted relay. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [turns Remote Control off](remote-control.md#administrator-policy). Unset or empty: no effect. Other values stop startup. |
| `CODENOMAD_LOCKED_HOST` | [Fixes the listening address](remote-access.md#administrator-policy). Spaces only stop startup. An address other than `127.0.0.1` prevents HTTP-only startup. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Extra accepted addresses](remote-access.md#upgrading). Invalid entries stop startup. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Sign-in expiry in seconds. Defaults: `86400` without use, `604800` in total. |
| `NODE_EXTRA_CA_CERTS` | Extra PEM certificate authority for SideCar HTTPS, also given to an OpenCode service that CodeNomad starts. |

## Configuration and storage ownership {#storage}

Protect the whole configuration folder with your system's permissions. These paths are in the home folder of the user running the server; `--config` moves them.

| Data | Where |
| --- | --- |
| Preferences | `~/.config/codenomad/config.yaml` |
| State | `~/.config/codenomad/state.yaml` |
| Running instances | `~/.config/codenomad/instances/` |
| Password (stored as a hash) | `auth.json`, beside the configuration file |
| Certificates and private keys | `tls/` |
| Remote Control and paired devices | `remote-control-devices.json` |
| Temporary projects | `temporary-workspaces.json` and `temporary-workspaces/` |
| Panel extensions and permission records | `panel-extensions.json` and `permission-receipts/` |
| Conversations and provider connections | OpenCode's own storage, not CodeNomad's folder |
| Desktop app restore data | `%LOCALAPPDATA%\CodeNomad\rune` on Windows, `~/Library/Application Support/CodeNomad/rune` on macOS, `~/.local/share/CodeNomad/rune` on Linux. See [Desktop](desktop.md). |

Environment variables for agents' commands are set in [OpenCode setup](opencode.md#session-environment).

## Events and reconnects {#events}

After a lost connection, check whether a send, delete or answer happened before you do it again. Drafts and pending requests stay. See [Permissions](permissions.md) and [Troubleshooting](troubleshooting.md).
