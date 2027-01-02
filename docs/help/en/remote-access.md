# Direct remote access

Open CodeNomad from another device over your own network or VPN, without the relay. To reach it from anywhere without opening a port, use [Remote Control](remote-control.md) instead.

A device connecting directly uses HTTPS and must be paired. Read [Security](security.md) before exposing the server.

## Enable direct access {#enable-direct-access}

1. On the computer running CodeNomad, open **Settings → Remote Access** and expand **Direct access (local network, advanced)**.
2. Under **Listening mode**, turn on **Allow connections from other IPs** and choose **Confirm**.
3. Choose **Restart server** just below.
4. [Pair your device](remote-control.md#direct-https) with one of the **Reachable addresses**.

A paired browser reconnects by opening the same HTTPS address. **Show QR** displays that address, without a pairing code.

### Details and limits {#direct-access-details}

- To stop, turn the switch off and choose **Restart server**: until then the server keeps listening. If you use a reverse proxy, also remove its route.
- To change the HTTPS port, enter it in **Port** (1024 to 65535, empty for 9898), choose **Save**, then **Restart server**. Devices paired over direct HTTPS must be paired again.
- If the port is busy at launch, CodeNomad uses a free one and shows it in **Reachable addresses**.
- CodeNomad does not set up your firewall, port forwarding, DNS or VPN. Let only the devices you intend reach the port.

## Choose an access path {#access-paths}

| You want to | Do this |
| --- | --- |
| Use a browser on the same computer | Nothing to change: open the local address. |
| Connect over your network or VPN | [Enable direct access](#enable-direct-access). |
| Put CodeNomad behind your own domain | Set up a [reverse proxy](#upgrading). |
| Connect from anywhere, with no open port | Use [Remote Control](remote-control.md). |
| Reach a server you can access by SSH | [Save it as an SSH server](#saved-servers). |

### Headless server on a local network {#headless-local-network}

1. [Start the server on your network](server.md#local-network).
2. In a terminal on the server, run `codenomad-rs pair` as the same user, with the same `--config` or `CLI_CONFIG` as the server. Started in a terminal, the server prints this command for you.
3. Open the link or scan the QR code on the other device.

With several addresses, `pair` picks one and lists the others. Choose one with `--address`, for example `codenomad-rs pair --address https://192.0.2.10:9898`. This also gives a direct link while [Remote Control](remote-control.md) is running.

### Listening addresses {#binding-matrix}

- `--host` sets where HTTPS listens. It defaults to `127.0.0.1` (this computer only); `localhost` means the same.
- Plain HTTP only ever listens on `127.0.0.1`, in the desktop app too.
- `--host` accepts this computer, a private IPv4 address or a unique local IPv6 address. You cannot name a public address, but `0.0.0.0` and `::` also listen on any public address the machine has: there, name a private address or use a firewall.
- `0.0.0.0` listens on every IPv4 interface. `::` listens on every IPv6 interface, and on IPv4 when the system allows it. IPv6 zone identifiers are not accepted.

For ports, see [Addresses and ports](server.md#addresses).

## Administrator policy {#administrator-policy}

To fix the listening address, set `CODENOMAD_LOCKED_HOST` for the whole machine and restart CodeNomad (on desktop, choose **Settings → Info → Troubleshooting → Stop server**, quit, then reopen). It overrides `--host`, `CLI_HOST` and **Allow connections from other IPs**. Use an intranet address, or `127.0.0.1` to allow this computer only.

To forbid Remote Control and pairing, see [Remote Control policy](remote-control.md#administrator-policy).

## Accepted HTTPS addresses {#upgrading}

To use your own domain name or a reverse proxy, list the addresses devices will open in `CODENOMAD_ALLOWED_ORIGINS`:

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. [Set a password](security.md#bootstrap) on the server first.
2. Give the proxy a certificate your devices trust for that name.
3. Point the proxy at the server's HTTPS address, not its HTTP one, keeping the `Host` and `Origin` headers. The proxy must trust the server's certificate.
4. [Pair over direct HTTPS](remote-control.md#direct-https) with that address: select it in **HTTPS address**, or run `codenomad-rs pair --address https://code.example.test`.

After you update the server, reload open tabs and windows. If you host the web interface separately, update and reload it before the server.

### Details and limits {#origin-details}

- Separate several addresses with commas. Give the scheme, host and any non-default port, without paths, credentials or wildcards. An invalid entry stops the server from starting.
- Only HTTPS addresses work for direct access.
- With a generated certificate, add the name or IP the proxy uses to `CLI_TLS_SANS` if needed.
- A proxy that sends no ALPN protocol, such as nginx, receives the same certificate as the CodeNomad apps: the first one, which expires. To have it verify the server, [supply your own certificate](#custom-certificates).

## Configure trusted TLS {#tls}

On a direct IP address, the CodeNomad apps check a generated certificate with the pairing link, so there is nothing to install. Browsers, and your own domain names, need a certificate the device trusts: supply one, or install CodeNomad's certificate authority. Do not turn off certificate checks.

If a warning remains, check the name or IP address, the certificate's expiry and the device's trusted certificates.

### Supply your own certificate {#custom-certificates}

1. Use a certificate that covers the exact name or IP address the browser opens.
2. Start the server with `--tls-key <path>` and `--tls-cert <path>` (PEM files), and `--tls-ca <path>` if a chain is needed.
3. Restart, then pair with the matching **HTTPS address**.

You renew these files yourself and restart to load them; CodeNomad never rewrites them. `--tlsSANs` cannot add names to your certificate. Keep the private key secret.

### Use the generated local CA {#generated-certificates}

Without your own certificate, CodeNomad creates one in the `tls/` folder of its [configuration](server.md#storage).

1. Add the names or IP addresses devices will use: `CLI_TLS_SANS`, or `--tlsSANs "host.example.test,192.0.2.10"`. With `0.0.0.0`, include your network IP.
2. Restart CodeNomad.
3. Copy `tls/ca-cert.pem` to each device over a channel you trust, and add it to the trusted certificates.

Never share `tls/ca-key.pem` or `tls/server-key.pem`.

The server certificate lasts 820 days and is renewed, with the same key, at a startup when three days or fewer remain. CodeNomad apps paired over direct HTTPS stay paired, and browsers that trust the authority need nothing. The authority lasts ten years. CodeNomad issues a new one, with the same key, before it expires: copy the new `tls/ca-cert.pem` to each browser before the one it holds expires.

If a key may have leaked, delete `tls/server-key.pem` and `tls/ca-key.pem` and restart. Then [pair the apps again](remote-control.md#re-pair) and replace the old authority on each browser.

## Save a remote server {#saved-servers}

Keep other CodeNomad servers at hand and open their projects. In **Settings → Servers**, paste an address or a pairing link into **Server address or link**. Paired devices share this list with the computer.

To manage a saved server's remote access or chat apps, choose it under **Server** in **Settings → Remote Access** or **Settings → Chat**.

**Edit server** changes its **URL** or **Name**. **Remove** closes its tabs in this window after you confirm; for temporary projects, **Discard** deletes their files and conversations, while **Keep** leaves them.

For a server reached by SSH:

1. Start CodeNomad on it, and check that this computer has OpenSSH, key authentication and the server's key in `known_hosts`.
2. Choose **Add SSH server**. In **URL**, enter the server's local address (`http://127.0.0.1:<port>`), and in **SSH host (optional)** the host or alias. Choose **Save**.
3. Open it under **Browse** and sign in with its CodeNomad user name and password.

### Details and limits {#saved-servers-details}

- **Not a pairing link for this server.** means the link belongs to another address: copy the full link of the server you selected.
- **Skip TLS verification** removes the check that you reach the right server: avoid it. Pairing always checks the certificate.

## Open a remote project in a tab {#remote-project-tabs}

1. In an empty tab, open **Browse** and choose a saved server, or paste a new pairing link into **Server address or link**.
2. Sign in if asked, under **Recent tabs**.
3. Open a recent project there. For another folder, choose the server's **Browse for a folder** button, go to the folder and choose **Open**.

In the tab bar, a server icon marks a remote project.

### Details and limits {#remote-tabs-details}

- In a remote browser, **Host computer** under **Browse** shows the tabs opened directly on the computer running CodeNomad, separate from each browser or paired device.
- On a paired device or remote browser, **Browse** lists the device in use first (selected by default even when empty), followed by the host computer and other devices ordered by most recent activity. **Recent tabs** shows the selected device's recent and open tabs; opening one here leaves it open on that device.
- Local folders use your system's folder picker on computers.
- To get tabs back after a restart, see [Restore remote tabs](projects.md#restore-remote-tabs).

### Connect to a saved server {#connect-server}

If the pairing has expired, create a fresh link for the same address and paste it in the server's form under **Recent tabs**.
