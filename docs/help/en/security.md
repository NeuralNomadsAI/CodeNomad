# Authentication and security

Anyone with access to CodeNomad can run commands on the computer that hosts it, through OpenCode. Protect passwords, pairing links and paired devices like the keys to that computer.

## What a paired device can do {#paired-device-access}

A paired device has the same rights as the app on the computer: it can run your agents, read files, change settings and the server password, and pair or revoke devices. Pair only devices and people you trust with the whole computer. See [what is available](remote-control.md#remote-surface).

To cut a device off, open **Settings → Remote Access → Remote Control → Paired devices** and choose **Revoke**.

## Choose how the server authenticates {#authentication}

Other devices are [paired](remote-control.md). On the computer itself, the desktop app signs in by itself; a browser uses a password.

| Method | What it does |
| --- | --- |
| Password set in Settings | Kept as a hash in `auth.json` and used at every start. |
| `CODENOMAD_SERVER_PASSWORD` or `--password` | Applies to one run and overrides the saved password. |
| `--generate-token` | Prints a token to sign in once, from the computer itself, within 60 seconds. |

The default user name is `codenomad`. Prefer the environment variable, from a protected service setting, to a password typed in a command, which stays in your shell history.

A standalone server needs one of these, or `--remote-control`, to start. With `--remote-control` alone, add `--generate-token` if you also want to sign in from a browser on that computer.

## Bootstrap a persistent password {#bootstrap}

1. On the server, start without a password variable or option:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. In a browser on the same computer, open `<Local Connection URL>/auth/token#<token>`, with the printed address and the value after `CODENOMAD_BOOTSTRAP_TOKEN:`. Do not share that output.
3. Open **Settings → Remote Access → Direct access (local network, advanced) → Server password**.
4. Choose **Set password**, or **Change password** if there is one. Enter it twice, at least eight characters, and choose **Save password**.

The token works once, for 60 seconds, and not from another device. If it expired, restart the server to get a new one.

Do not edit or publish `auth.json`. If it cannot be read or written, fix its permissions rather than turning authentication off. Settings cannot replace a password given at startup: restart without it first.

## Browser sign-ins and revocation {#sessions}

A browser sign-in lasts until 24 hours without use, seven days in total, or a server restart. Signing out ends it. Changing the password signs out every browser of that user. Paired devices are separate: revoke them one by one.

After signing in again, check whether your last action happened before you repeat it.

If you think someone got in:

1. Cut network access and set a new password.
2. Restart the server (on desktop, **Settings → Info → Troubleshooting → Restart server**) to sign every browser out.
3. **Revoke** unknown devices under **Paired devices**.
4. Remove what a revoked device may have left behind: unknown chats and bots in [your chat apps](direct.md#chat-apps), and unused [invitations](remote-control.md#invite-someone). Choose **Stop Remote Control** if you want to close the tunnel too.
5. Check your files, provider accounts and OpenCode activity: work started before the cut may still have run.

## Protect transport and listener exposure {#transport}

Other devices connect over HTTPS only. Do not get around certificate warnings by turning checks off: [set up trusted TLS](remote-access.md#tls).

`--dangerously-skip-auth` or `CODENOMAD_SKIP_AUTH` removes the password on local HTTP: anyone who can reach it, including through a reverse proxy, gets in. Leave it off.

[Point a reverse proxy at the HTTPS address](remote-access.md#upgrading). A proxy that uses the local HTTP address gets the same rights as the computer itself and needs its own access control.

## Understand the host boundary {#host-boundary}

CodeNomad is not a sandbox, and not a way to separate several users. `--workspace-root` and `--unrestricted-root` only change which folders you can open. Agents, commands, plugins and MCP tools act with the rights of the user running the server, and with their own credentials. Server settings and the shared OpenCode service also affect your other projects. For real isolation, use separate system accounts, containers or virtual machines, and [permissions](permissions.md).

A [SideCar](browser-sidecars.md) page runs as part of CodeNomad and can act with your signed-in session: add only services you trust as much as CodeNomad. **Open SideCars over HTTPS** in **Settings → SideCars** also lets paired browsers use them. The desktop app opens some tools of its own computer [without that access](browser-sidecars.md#register-sidecar).

Check [extensions](extensions.md) before you install them.

## Keep credentials and diagnostics private {#privacy}

OpenCode stores your provider connections and conversations. CodeNomad does not send provider keys to the browser. See [Providers](providers.md) and [Voice](voice.md#privacy) for who receives your data.

- Never paste passwords, tokens, pairing links or cookies into issues, screenshots or shared logs.
- Do not upload your configuration folder: `auth.json`, `runtime.json`, private keys and the tunnel identity are secrets. Encrypt its backups.
- Before sharing logs, network captures or conversations, remove keys, paths, addresses and names.

[Report a bug](support.md#report-a-bug) does not put addresses, paths, credentials or conversations in the form. Review what you add yourself.
