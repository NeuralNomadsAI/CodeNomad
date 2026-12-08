# Direct remote access

Direct access over your LAN or VPN uses CodeNomad's HTTPS listener and a pairing link for that listener. [Remote Control](remote-control.md) pairs devices through a tunnel without an inbound port.

## Choose an access path {#access-paths}

| Path | What you administer |
| --- | --- |
| Same-machine browser | Use the printed loopback HTTP URL and the server's local authentication. |
| LAN or VPN | Bind HTTPS to a reachable interface, restrict the firewall to intended clients, establish certificate trust, and pair each device. |
| SSH forwarding | Keep the backend loopback-bound and forward its printed loopback HTTP port through SSH. Use the server's local authentication. |
| Remote Control | Pair the device from the host; see [Remote Control](remote-control.md) for its narrower surface and lifetime. |

Binding does not create firewall rules, port forwarding, DNS or a VPN. Do not publish an unauthenticated HTTP listener to the Internet. A workspace root is not a security sandbox; read [Security](security.md) before exposing the server.

## Enable direct access {#enable-direct-access}

1. On the host, open **Settings → Remote Access** and expand **Direct access (local network, advanced)**.
2. Turn on **Allow connections from other IPs** under **Listening mode**, choose **Confirm**, then quit all windows of that profile.
3. Before relaunching CodeNomad, set `CLI_TLS_SANS` to the actual LAN IP addresses browsers will use, separated by commas. For example, use `$env:CLI_TLS_SANS = "192.168.1.10"` in PowerShell or `export CLI_TLS_SANS="192.168.1.10"` in a POSIX shell. Run the CodeNomad desktop executable from that terminal, check **Reachable addresses**, and [set up certificate trust](#tls) in the browser.
4. On the host, choose **Create HTTPS pairing link** under **Remote Control → Direct HTTPS pairing** and open the link on that device. See [Pair over direct HTTPS](remote-control.md#direct-https).

The switch applies to the desktop backend. For a standalone server, set `--host` at launch. To return to loopback binding, turn the switch off and restart the app, or relaunch the standalone server with `--host 127.0.0.1`. Manage tunnel access and paired devices separately in [Remote Control](remote-control.md).

### Listener binding matrix {#binding-matrix}

`--host` defaults to `127.0.0.1`; `localhost` normalizes to that address. The following rules apply to the enabled listeners:

| Launch/mode | HTTP binds to | HTTPS binds to |
| --- | --- | --- |
| Standalone, HTTPS only (default) | Private loopback listener only | `--host` |
| Standalone, HTTP only | `127.0.0.1` (the default and only allowed bind address) | — |
| Standalone, both listeners | `127.0.0.1` regardless of `--host` | `--host` |
| Native desktop backend | Its HTTP listener stays on `127.0.0.1`, including its host-internal listener | `--host` when HTTPS is enabled |

The HTTPS listener accepts loopback, private IPv4, unique-local IPv6 and wildcard bindings. `0.0.0.0` listens on all IPv4 interfaces; `::` listens on IPv6 and also IPv4 when the OS permits dual stack. Use a reachable advertised address in the browser. Pass an IP address (or `localhost`) to `--host`.

For a standalone HTTPS deployment, first configure local administration through the [bootstrap procedure](security.md#bootstrap). In this example, replace `192.168.1.10` with the server's actual LAN IP:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

For loopback-only HTTP, use a configured password. On a fresh setup, add `--generate-token` and follow the [bootstrap procedure](security.md#bootstrap).

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Do not assume port 9898 or 9899: omitted ports can fall back when busy. An explicit nonzero `--https-port`, or `--http-port` with HTTP enabled, pins the port and fails if it cannot bind; `0` asks the OS to assign one. The printed **Local Connection URL** and **Remote Connection URL**, and refreshed **Reachable addresses**, are authoritative for that run. See the complete [server CLI reference](server.md).

## Administrator policy {#administrator-policy}

An administrator can fix the listening address: set `CODENOMAD_LOCKED_HOST` machine-wide to the address the server must use, then restart CodeNomad. It takes precedence over `--host`, `CLI_HOST` and **Allow connections from other IPs**. Use an intranet address for direct HTTPS pairing on that network, or `127.0.0.1` for local access. `CODENOMAD_REMOTE_CONTROL=disabled` turns off the tunnel and disables both new pairings and existing device credentials, including those for direct HTTPS. See [Remote Control policy](remote-control.md#administrator-policy).

## Accepted HTTPS addresses {#upgrading}

Direct pairing uses the advertised HTTPS IP address and port, exactly as shown in the link. The server derives accepted origins from the bound IP or, for a wildcard listener, its interface IPs. Certificate SANs identify hosts for TLS validation; browser writes must come from the matching origin.

Use the loopback HTTP listener for password administration, token bootstrap, Remote Control management and direct [SideCar](browser-sidecars.md#register-sidecar) content. See [paired-device access](remote-control.md#remote-surface) for what a paired client can use.

## Configure trusted TLS {#tls}

### Supply your own certificate {#custom-certificates}

1. Use a certificate whose Subject Alternative Names (SANs) include the advertised IP address. For a private LAN IP, use the [generated local CA](#generated-certificates) or another CA that your browser trusts; publicly trusted CAs cannot issue certificates for private IPs.
2. Supply both `--tls-key <path>` and `--tls-cert <path>` as PEM files. Add `--tls-ca <path>` if your deployment needs a CA chain/bundle.
3. Restart CodeNomad, then open the direct pairing link using that IP in a browser that trusts the certificate.

Custom certificate files are read at startup and are never rewritten by CodeNomad. You own renewal and the restart needed to load renewed files. `--tlsSANs` configures generated certificates; it cannot add names to a supplied certificate. Protect private keys and trust only certificates whose host identity you have verified.

### Use the generated local CA {#generated-certificates}

With HTTPS enabled and no supplied key/certificate pair, CodeNomad creates a local CA and server certificate under the configuration base:

| File | Purpose |
| --- | --- |
| `tls/ca-cert.pem` | Public CA certificate to distribute securely to clients you administer. |
| `tls/ca-key.pem` | CA private key; never distribute. |
| `tls/server-cert.pem` | Server certificate. |
| `tls/server-key.pem` | Server private key; never distribute. |

1. A wildcard listener advertises interface IPs, but its generated certificate needs those IPs supplied explicitly. Before starting CodeNomad, set `CLI_TLS_SANS` for the desktop app or pass `--tlsSANs "192.168.1.10,192.168.1.11"` to `codenomad-rs serve`, using the actual LAN addresses browsers will use.
2. Restart the backend to generate/recheck the certificate.
3. Verify the host and CA through a trusted channel, then import **only the CA certificate** into the trust store used by each intended browser.

For browser pairing on a private LAN, trust the generated CA and use the advertised IP address. Native apps use bundled WebPKI roots and ignore device CAs. Pair native apps through the [Remote Control tunnel](remote-control.md#start-and-pair).

The generated server certificate lasts 30 days. Startup renews it within three days of expiry, when required SANs are missing, when the certificate fails its checks, or when its private-key file is missing. The generated CA lasts 365 days and is replaced when expired, when its certificate fails its checks, or when its private-key file is missing; replacing it also reissues the server certificate. Browsers must trust the replacement CA. Schedule a restart before expiry on long-running deployments.

If a client reports a certificate warning, check the hostname, SANs, trust store and expiry. Use trusted HTTPS for remote browser access, including [microphone access](mobile.md#secure-context).

## Save a remote server {#saved-servers}

Use **Servers** in local Settings or in a paired browser when the host permits saved-server access.

In **Settings → Servers**, paste an address or pairing link into **Server address or link**, or type it and press Enter. This saves the server without opening a project. **Edit server** changes its **URL** or optional **Name**; renaming with the same URL and TLS policy works offline. After confirmation, **Remove** closes that server's tabs in this window and removes its recent shortcuts. For temporary projects, choose **Keep** or **Discard**; discarding deletes their files and conversations. Other projects and conversations remain on the server.

The CodeNomad host needs OpenSSH, and CodeNomad must already be running at the destination. In **Settings → Servers**, choose **Add SSH server**. Enter the CodeNomad **URL** as seen from the SSH host, then the **SSH host (optional)** or alias, and choose **Save**. The profile saves offline. OpenSSH requires key authentication and a verified host key in `known_hosts`. Sign in to CodeNomad on that server; HTTPS certificate checks still apply.

The server editor has a **Skip TLS verification** checkbox. The inline **Server address or link** field offers **Skip TLS verification** only after a certificate failure for that address; changing the address clears that choice. Pairing always verifies TLS.

## Open a remote project in a tab {#remote-project-tabs}

In an empty tab, choose **Browse**, then a server. Paste an address or pairing link into **Server address or link** to save a server. Sign in if asked. Click a folder to enter it; press Enter in the path field or choose **Open** (the arrow) to open it. **Back to Browse** returns to the server list.

Local and remote projects share the same window. **Recent tabs** shows the selected server’s shortcuts while you browse; mixed recents show the server icon and name for projects opened here. [Restore remote tabs](projects.md#restore-remote-tabs).

In **Settings → Servers**, **Open** selects the server in **Browse**, reusing an empty tab if one is open.

### Connect to a saved server {#connect-server}

If a paired connection has expired, use a fresh link for that same address. Paste it into the connection form on the server or project row.
