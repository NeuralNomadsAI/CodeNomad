# Direct remote access

Other devices pair over HTTPS, either directly or through [Remote Control](remote-control.md). Plain HTTP and server-password sign-in are limited to loopback on the host.

## Choose an access path {#access-paths}

| Path | What you administer |
| --- | --- |
| Same-machine browser | Keep loopback binding; use the printed local URL. |
| LAN or VPN | Bind a reachable HTTPS interface, restrict the firewall to intended clients, and pair the device. |
| Reverse proxy | Use trusted TLS for the public address and connect to the backend over [HTTPS](#upgrading). Pair on the public address. |
| Remote Control | Pair through the tunnel without opening an inbound port. |
| Saved SSH server | Forward to the destination's loopback listener and sign in there. See [Save a remote server](#saved-servers). |

Binding does not create firewall rules, port forwarding, DNS or a VPN. Read [Security](security.md) before exposing the server.

## Enable direct access {#enable-direct-access}

1. On the host, open **Settings → Remote Access** and expand **Direct access (local network, advanced)**.
2. Turn on **Allow connections from other IPs** under **Listening mode**, choose **Confirm**, then choose **File → Quit Completely** and reopen CodeNomad.
3. Use a LAN or Tailscale address from **Reachable addresses**, or [configure a DNS alias](#upgrading). For a generated certificate on a direct address, CodeNomad verifies it using the pairing link or QR code. Browsers and configured aliases use [trusted TLS](#tls).
4. In **Remote Control → Direct HTTPS pairing**, select that address in **HTTPS address**, then choose **Create HTTPS pairing link**. Under **Connect another device**, scan the pairing QR or open the one-use link on the other device. The tunnel can stay stopped.
5. To reconnect from the same paired browser, open its HTTPS address. Under **Reachable addresses**, **Show QR** displays the address for scanning; it carries no pairing code.

The disclosure opens automatically while the server listens beyond localhost. To stop listening on network interfaces, turn the switch off, choose **File → Quit Completely** and reopen CodeNomad, or relaunch the CLI with loopback binding. Until then, the server keeps listening. If you also use a reverse proxy, remove its route to stop access through it.

To use another HTTPS port, enter it in **Port** under **Listening mode** (1024 to 65535; leave empty for 9898), choose **Save**, then **File → Quit Completely**, and reopen CodeNomad. If the port is busy at launch, CodeNomad uses a free one and shows it in **Reachable addresses**. Devices paired over direct HTTPS must be paired again after a port change.

### Headless server on a local network {#headless-local-network}

1. Start the server on a reachable interface. Standalone `serve` without `--remote-control` still requires a password (`CODENOMAD_SERVER_PASSWORD`, `--password`, or a saved `auth.json`), `--generate-token`, or `--dangerously-skip-auth` (see [Authentication](security.md#authentication)). With the generated certificate, pass `--tlsSANs` with the IP address or hostname clients will use:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

2. When started in a terminal with an eligible direct HTTPS address, startup prints the `codenomad-rs pair` command to run (no pairing credential is printed at startup). Run `codenomad-rs pair` in a terminal on the server host as the server user, using the same configuration (`--config <path>` or `CLI_CONFIG` if set).
3. If the server has multiple direct HTTPS addresses, `pair` uses the recommended address and lists the others. Pass `--address <address>` (for example `codenomad-rs pair --address 192.0.2.10` or `codenomad-rs pair --address https://192.0.2.10:9898`) to choose a specific address or to issue a direct link while a [Remote Control](remote-control.md) tunnel is running.
4. Open the one-use link or scan the QR code on the target device. CodeNomad apps verify the generated certificate using the link. Browsers show a certificate warning until the certificate is trusted; see [Configure trusted TLS](#tls).

### Listener binding matrix {#binding-matrix}

`--host` defaults to `127.0.0.1`; `localhost` normalizes to that address. The following rules apply to the enabled listeners:

| Launch/mode | HTTP binds to | HTTPS binds to |
| --- | --- | --- |
| Standalone, HTTPS only (default) | Private loopback listener only | `--host` |
| Standalone, HTTP only | `127.0.0.1` only | Not enabled |
| Standalone, both listeners | `127.0.0.1` regardless of `--host` | `--host` |
| Native desktop backend | Its HTTP listener stays on `127.0.0.1`, including its host-internal listener | `--host` when HTTPS is enabled |

An explicit HTTPS bind address must be loopback, private IPv4, or unique-local IPv6. The server rejects explicit public addresses. `0.0.0.0` listens on all IPv4 interfaces; `::` listens on all IPv6 interfaces and accepts IPv4 only if dual-stack setup succeeds. Use a reachable address in a browser. IPv6 zone identifiers are not supported in `--host`.

A standalone HTTPS launch without `--remote-control` requires a configured password or bootstrap token (see [Authentication](security.md#authentication)); you can then pair devices from a terminal with `codenomad-rs pair` or from the local UI. For a generated certificate, replace `192.0.2.10` with the advertised address the client will use:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

For loopback-only HTTP:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Do not assume port 9898 or 9899: omitted ports can fall back when busy. An explicit nonzero `--https-port`, or `--http-port` with HTTP enabled, pins the port and fails if it cannot bind; `0` asks the OS to assign one. The printed **Local Connection URL** and **Remote Connection URL**, and refreshed **Reachable addresses**, are authoritative for that run. See the complete [server CLI reference](server.md).

## Administrator policy {#administrator-policy}

An administrator can fix the listening address: set `CODENOMAD_LOCKED_HOST` machine-wide to the address the server must use, then restart CodeNomad. It takes precedence over `--host`, `CLI_HOST` and **Allow connections from other IPs**. Use an intranet address for direct HTTPS pairing on that network, or `127.0.0.1` for local access. `CODENOMAD_REMOTE_CONTROL=disabled` turns off the tunnel and disables both new pairings and existing device credentials, including those for direct HTTPS. See [Remote Control policy](remote-control.md#administrator-policy). On desktop, restart with **File → Quit Completely**: closing the windows leaves the server running.

## Accepted HTTPS addresses {#upgrading}

For a DNS alias or reverse proxy, set `CODENOMAD_ALLOWED_ORIGINS` to exact origins separated by commas, for example `https://code.example.test,https://vpn.example.test:8443`. Use the scheme, host and any non-default port; omit paths, credentials and wildcards. The backend trims whitespace, skips empty entries and refuses startup on an invalid entry. Only HTTPS entries extend the direct listener’s accepted origins; non-loopback, non-unspecified HTTPS entries can also be pairing addresses. After restarting, select the device-facing origin in **HTTPS address** or run `codenomad-rs pair --address <origin>` to [pair over direct HTTPS](remote-control.md#direct-https).

Before running this example with a proxy on the same host, make sure the server has a password. For a fresh profile, complete [first-launch setup on the host](security.md#bootstrap) first.

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Give the proxy a certificate trusted by clients for `code.example.test`. Configure it to connect to the backend's printed HTTPS address, preserving the original `Host` and any `Origin` header. The proxy must trust the backend's certificate and verify its name or IP. For a generated certificate, use `CLI_TLS_SANS` if the upstream name or IP needs to be added.

When updating a separately hosted UI, deploy the UI and reload open tabs and windows before updating the server. If the server serves the UI, reload open tabs and windows after the update.

Use host loopback for Remote Control management (`/api/remote-control/`), the plugin bridge (`/api/opencode-plugin/`), remote window proxies (`/api/remote-proxy/`), password changes and token bootstrap. SideCar pages (`/sidecars/`) and WebSockets use host loopback by default. Turn on **Open SideCars over HTTPS** in **Settings → SideCars** on the host to allow them in [browsers paired over direct HTTPS](remote-control.md#direct-https), including on configured aliases. The tunnel blocks both.

The `/api/sidecars` registration APIs are available to local clients and paired devices. Web preview content (`/previews/`) requires a valid capability token and the host's **Web previews** setting. For server management, see [Save a remote server](#saved-servers).

## Configure trusted TLS {#tls}

### Supply your own certificate {#custom-certificates}

1. Use a certificate whose Subject Alternative Names (SANs) cover the address the browser opens: the advertised IP or the hostname of a [configured HTTPS alias](#upgrading). For a private LAN IP, use the [generated local CA](#generated-certificates) or another CA that your browser trusts.
2. Supply both `--tls-key <path>` and `--tls-cert <path>` as PEM files. Add `--tls-ca <path>` if your deployment needs a CA chain. If a reverse proxy terminates browser TLS, put the browser-facing certificate on the proxy and configure the backend certificate for the proxy’s HTTPS connection separately.
3. Restart CodeNomad, choose the matching **HTTPS address** for pairing, then open the link in a browser that trusts the certificate for that address. On desktop, restart with **File → Quit Completely**: closing the windows leaves the server running.

Custom certificate files are read at startup and are never rewritten by CodeNomad. You own renewal and the restart needed to load renewed files. `--tlsSANs` configures generated certificates; it cannot add names to a supplied certificate. Protect private keys and trust only certificates whose host identity you have verified.

### Use the generated local CA {#generated-certificates}

With HTTPS enabled and no supplied key/certificate pair, CodeNomad creates a local CA and server certificate under the configuration base:

| File | Purpose |
| --- | --- |
| `tls/ca-cert.pem` | Public CA certificate to distribute securely to clients you administer. |
| `tls/ca-key.pem` | CA private key; never distribute. |
| `tls/server-cert.pem` | Server certificate. |
| `tls/server-key.pem` | Server private key; never distribute. |

1. Add the DNS names or IP addresses used to reach the backend over TLS to `CLI_TLS_SANS` before launching CodeNomad, separated by commas, or pass `--tlsSANs "host.example.test,192.0.2.10"` to a standalone server. With a wildcard listener, explicitly include the advertised LAN IP if clients will use it.
2. Restart the backend to generate/recheck the certificate.
3. Verify the host/CA through a trusted channel, then import **only the CA certificate** into each intended client/browser trust store. Alternatively, supply a publicly trusted certificate.

For browser pairing, use the advertised IP or configured HTTPS alias and make sure the browser trusts the certificate it receives. For a generated certificate on a direct LAN or Tailscale address, [pair CodeNomad using the link or QR code](remote-control.md#direct-https); CodeNomad verifies the certificate using the fingerprint in the link. Configured aliases and supplied certificates use standard TLS trust.

The generated server certificate lasts 30 days. Startup renews it within three days of expiry, when required SANs are missing, when the certificate fails its checks, or when its private-key file is missing. The generated CA lasts 365 days and is replaced when expired, when its certificate fails its checks, or when its private-key file is missing; replacing it also reissues the server certificate. Browsers must trust the replacement CA. Schedule a restart before expiry on long-running deployments.

If a client reports a certificate warning, check the hostname, SANs, trust store and expiry. Use trusted HTTPS for remote browser access, including [microphone access](mobile.md#secure-context).

## Save a remote server {#saved-servers}

Paired clients can use and manage the same saved servers as local clients. Use the destination server's HTTPS pairing link for a direct network connection, or forward to its loopback HTTP listener with a saved SSH server.

If CodeNomad says **Not a pairing link for this server.**, copy the complete pairing link for the server you selected.

In **Settings → Servers**, paste an address or pairing link into **Server address or link**, or type it and press Enter. This saves the server without opening a project. **Edit server** changes its **URL** or optional **Name**; renaming with the same URL and TLS policy works offline. After confirmation, **Remove** closes that server's tabs in this window and removes its recent shortcuts. For temporary projects, choose **Keep** or **Discard**; discarding deletes their files and conversations. Other projects and conversations remain on the server.

The CodeNomad host needs OpenSSH, and CodeNomad must already be running at the destination. In **Settings → Servers**, choose **Add SSH server**. For **URL**, use the destination's printed **Local Connection URL** (`http://127.0.0.1:<port>`). Enter the SSH host or alias in **SSH host (optional)** and choose **Save**. OpenSSH requires key authentication and a verified host key in `known_hosts`.

Open the saved server in **Browse** and enter its CodeNomad username and password when prompted. The SSH forward reaches the destination's loopback HTTP listener, where password sign-in is available.

The server editor has a **Skip TLS verification** checkbox. The inline **Server address or link** field offers **Skip TLS verification** only after a certificate failure for that address; changing the address clears that choice. Pairing always verifies TLS.

## Open a remote project in a tab {#remote-project-tabs}

In the tab bar, a server icon marks a remote project and an app window marks a SideCar.

On a paired phone or browser, **Recent tabs** starts with the tabs opened from it. To see the host computer’s tabs or another device’s, select it in **Browse**. To list several devices together, check their boxes. Each device remembers its own choice.

In **Browse**, the selected device’s name and icon use the theme’s accent color. The server address and search fields stay above their lists as you scroll. **SideCars** stays at the bottom, below the divider.

In an empty tab, **Browse** keeps **This computer** and your saved servers visible. Paste a pairing link into **Server address or link** to pair with a new remote server. Select a saved server to switch **Recent tabs** to it; if sign-in or device approval is needed, those controls appear inline in **Recent tabs**. Once connected, click the active server again, choose its **Browse for a folder** button, or press `Ctrl+O` to open **Go to a folder**, then navigate and choose **Open**.

Paired phones stay visible while you browse a server. Select the server icon in the Recent tabs header to see its name and address. Phones paired only with a saved server appear in its **Recent tabs**.

The remote folder picker opens next to the server row. Click outside it or press `Esc` to close it. On Windows, macOS and Linux, the desktop app uses the system folder picker for local folders. If the system picker fails to open, the app's own folder picker opens instead.

**Recent tabs** groups folders and SideCars by the device that opened them. A remote folder opened from this computer stays in this computer’s history. Select a paired phone to see its recent and last synced open tabs. Opening one here leaves it open on the phone. [Restore remote tabs](projects.md#restore-remote-tabs).

On Android and iOS, each pairing has its own history, whether you use the native app, a browser or the installed web app.

In **Settings → Servers**, **Open** selects the server in **Browse**, reusing an empty tab if one is open.

### Connect to a saved server {#connect-server}

If a paired connection has expired, use a fresh link for that same address. Paste it into the inline connection form in **Recent tabs** or on the project row.
