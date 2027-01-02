# The data a CodeNomad user already has

What the Rust server and the Rust application keep, and what the Blood versions do with it. Read it before changing a
file both may open.

- `<data>` is the folder of the settings file: `~/.config/codenomad` for the Rust server. `<app>` is the Rust application's folder for one
  profile, `CodeNomad/rune/<scope>` under `%LOCALAPPDATA%`, `~/Library/Application Support` or `$XDG_DATA_HOME`.
- **Same** means read and written in the Rust form, so either version can follow the other.
- *Both at once* says what happens when a Rust and a Blood server (or application) use the place together.
- **The Blood application has its own places** (`CodeNomad-Blood`, `~/.config/codenomad-blood`). By itself it
  writes none of the Rust application's files.
- **The Blood server opens `<data>` only when `--config` or `CLI_CONFIG` names it.** Without them it uses `~/.config/codenomad-blood` and, unless
  other ports are asked for, 9798 (HTTPS) and 9799 (HTTP) instead of 9898 and 9899. `pair` follows the same default.
- A server of either version holds `server.lock` only when a desktop application started it (`--desktop-daemon`). Two
  servers started by hand on one `<data>` are not refused by either version.

`tools/compat.ps1` proves it on throwaway data: a Rust server fills a folder, the Blood server reads and changes it, the Rust
one reads it again, both run together, and the Blood one is killed while it writes. Run it after changing a file both open.

## Beside another CodeNomad on the same OpenCode

Two servers with folders of their own still share OpenCode, and some work there is for one only. A companion leaves it to the other server. The
application's own server becomes one by itself while `~/.config/codenomad/runtime.json` names a running server, even one that starts later. Once that one
has been gone for a minute, which an update or a restart does not take, it does the whole work itself, in place: same process, same address, nothing cut. `serve --companion` (or
`CLI_COMPANION=1`) asks for a companion that stays one. `tools/companion.ps1` proves both (`-Alone` for the second).

| Left to the other server | What two would do |
| --- | --- |
| Stopping and updating OpenCode, and starting it again once lost; its start at login. One that nobody had started yet is started with the other server's variables | Start it in the middle of an update or a restart |
| The agents' `codenomad` and `missions` tools | OpenCode uses the newest: the agents would lose those of the other server |
| The memory titles in conversations | Overwrite or remove the other server's |
| The variables of a conversation, at each message sent | Replace the other server's; a conversation made here has those OpenCode started with |
| Turns stopped on a quota | Restart a conversation that a Mission of the other server drives |
| Running Missions | Work twice on the same conversations |
| Agents and skills of extensions beside OpenCode's configuration | Rewrite the shared ledger |

The system's notifications are left to the other application too: the Blood window sends none while the other server runs.

Missions are seen and used from both: a companion passes each request on to the server `runtime.json` names, signed in with the token written there, and
gives its own windows the events that come back (`server/missions/beside.blood`). It opens nothing there: a project not open in the other application says so.
While that one is closed, its Missions are shown from a copy of its record and cannot be changed (`server/missions/closed.blood`).
With `CODENOMAD_MISSIONS_ALONE=1`, off by default, this server instead runs them in place: it writes that folder's `missions.sqlite` and nothing else there, obeys its
`missions.off`, and lets go as soon as a server holds its `server.lock`, which the Rust one takes before it opens its Missions.

Alone, Blood also restarts the conversations that one left waiting for a quota. What it then saves stays in its own folder: the memory and the Direct messages
of that time are not in the Rust application when it comes back.

## The first start

The Blood application's usual profile copies once what the Rust one has, and nothing is asked. It never writes in the Rust folders, what Blood's already hold
stays, and `taken-over`, in each folder, says what is done: what could not be read is tried again at the next start, and `server.log` names it.

- **Server** (`server/host/take_over.blood`): `config.yaml` and `state.yaml` (theme, shortcuts, preferences, palettes, recent folders, models, saved servers,
  speech, variables, SideCars), `instances/`, `memory/` with its history, `voice/`, panel scripts with their notes, HTML panels, permission decisions.
- **Application** (`app/take_over.blood`): windows, their place and zoom, tabs, unsent texts with their files, unsaved file edits,
  the Mission results already seen, widths of the panels, whether windows come back, the speech choice of the device.
- **Not copied, for one server only:** the server's identity and its network listener, paired devices, certificates, push subscriptions, messenger bridges,
  Missions, Direct threads, Remote Control. Quota waits are taken only once that one is gone.
- **Not copied, for lack of a place or a key that fits:** unread marks of conversations (Rust does not save them), new marks of the memory, preview addresses
  and sign-ins, sign-ins to saved servers, temporary folders, downloaded speech models.

Afterwards the two go their own ways: a change in one is not seen by the other.

## Server: settings

| Where | Form, written by | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `<data>/config.yaml` | YAML mapping of owners (`ui`, `server`, `app`), no version; both servers | Same; unknown keys are kept | Comments and key order are rewritten, as by Rust | Lock on the file `config.yaml.lock`, merged under it |
| `<data>/state.yaml` | YAML mapping: recent folders, models, favorites, permission choices, saved servers; both servers | Same; unknown keys are kept | Nothing | Lock on `state.yaml.lock`, merged under it |
| `<data>/config.json` | JSON before YAML; older CodeNomad | Read once to make the YAML files, never changed | Nothing | Lock on `settings-layout.lock` |
| `<data>/settings-layout.lock` | Empty lock file | Same | Nothing | Shared lock |
| `<data>/instances/v2+<sha>.json` | JSON per folder (layout, message history, agent and model choices); both servers | Same | Nothing | Last writer wins, as between two Rust servers |
| `<data>/instances/v2+owners` | Text, former names of folders; both servers | Same, completed at start | Nothing | Lock on `v2+owners.lock` |
| `<data>/session-favorites.json` | JSON; older CodeNomad | Same: moved into `state.yaml` | Nothing | Lock of `state.yaml` |

## Server: access

| Where | Form, written by | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `<data>/auth.json` | JSON version 1, scrypt record; the server when a password is set | Same | Nothing | Read at start: a password changed by one is unknown to the other until it restarts, as between two Rust servers |
| `<data>/tls/ca-key.pem`, `server-key.pem` | PEM keys; made once | Same, reused | Nothing: paired devices keep trusting the same key | Written only when missing |
| `<data>/tls/ca-cert.pem`, `server-cert.pem`, `server-cert-first.pem` | PEM certificates; remade when near expiry or when names change | Same | Nothing: the pin is the first certificate's | Last writer wins; either certificate is valid for the key |
| `<data>/remote-control-devices.json` (older copy in `devices/`) | JSON version 1: paired devices, hashed secrets; both servers | Same | Nothing | Lock on `remote-control-devices.json.lock` |
| `<data>/remote-control.owner` and `.lock` | JSON, the server that holds Remote Control | Same | Nothing | Shared lock: the second server does not open the tunnel |
| `<data>/remote-control-cli.json`, `remote-control-direct.json` | JSON, short-lived requests of the `pair` command | Same | Nothing | Lock on `remote-control-direct.lock` |
| `<data>/remote-server-credentials.json` | JSON, sign-in to other servers used by previews; Rust server | Ignored | Blood asks for the sign-in again | Untouched |
| `opentunnel/default/` in `$XDG_DATA_HOME` or `~/.local/share` | `tunnel.json`, `token`, key and certificates of the public address; the tunnel client | Same | Nothing: same public address | The relay keeps one connection per address |
| `<data>/web-push.json` | JSON version 1: keys and subscriptions; both servers | Same | Nothing | Kept in memory by each: last writer wins, and each rings the phones, as two Rust servers would |

## Server: running

| Where | Form, written by | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `<data>/server.lock` | Empty lock file, one desktop server per folder | Same | Nothing | The second desktop server refuses to start |
| `<data>/runtime.json` | JSON version 1: port and local sign-in secret, removed at the end; desktop server | Same | Nothing | Protected by `server.lock` |
| `.<scope>.server.lock.lock` beside the window's files | Empty lock file, held by the windows that keep this folder's own server | Blood only | Nothing | The server ends when nobody holds it; a window connected to another server does not count |
| `<data>/stop-request` | Text, a start's ID; desktop application | Same | Nothing | Obeyed by the named start only |
| `<data>/restart-ports.json` | JSON, ports for the next five minutes; a restarting server | Same | Nothing | Read and deleted by the next start |
| `<data>/logs/server.log`, `server.previous.log` | Text lines, 5 MiB; both servers | Same | Nothing | Lock on `server.log.lock` |
| `<data>/server-errors.log` | Text, 1 MiB; the error output of the server the window starts, with the reason of a fault | Blood only | Nothing | Independent |
| `<data>/git-empty-hooks/`, `git-commit-message-*` | Empty folder and temporary messages; Git commands | Blood uses its own temporary files | Nothing | Independent |
| `<data>/automation-bridges/`, `%LOCALAPPDATA%` twin | JSON, windows open to native automation | Not started by the Blood server | Automation does not find Blood windows | Untouched |
| Login start: task `CodeNomad-Server-Login`, LaunchAgent, `systemd/user` unit | System entries; both servers | An entry of its own, named after its folder, which passes `CLI_CONFIG`. Opened on `<data>`, it uses the Rust name | The task keeps starting the Rust server | Separate entries, one per folder |

## Server: content

| Where | Form, written by | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `<data>/direct-threads.json` | JSON version 1: Direct threads and messages; both servers | Same | Nothing | Kept in memory by each: last writer wins, as between two Rust servers |
| `<data>/direct-form-drafts.json` | JSON: answers being typed; both servers | Same | Nothing | As above |
| `<data>/memory/` | Git repository: one Markdown file per entry, journal `.transaction.json`; both servers | Same | Nothing | Lock folder `memory.lock/`, which names its owner |
| `<data>/temporary-workspaces.json` and `.identities` | JSON: folders and their file system IDs; both servers | Same; a folder replaced since is dropped from the list, never deleted | Nothing | Kept in memory by each: last writer wins, as between two Rust servers |
| `<data>/temporary-workspaces/` | The folders themselves | Same | Nothing | Independent folders |
| `<data>/voice/<scope>/engine.yaml`, `consent-*.yaml` | YAML: voice engine and accepted notices, desktop servers only; both servers | Same | Nothing | Last writer wins |
| `<data>/permission-receipts/<scope>/<session>` | JSON, one file per request: who answered a permission; both servers | Same | Nothing | Last writer wins, as between two Rust servers |
| `<data>/missions.sqlite` | SQLite, migrated by both servers | Same | Nothing | **Both work on them**, as two Rust servers would |
| `<data>/missions-live.json`, `missions.off`, `missions-1x.done` | Takeover of Missions of CodeNomad 1.x | Same, only with `CODENOMAD_MISSIONS_ENGINE=server` | Nothing | One server at a time moves them, by a lock beside `opencode.db` |
| `<data>/telegram-bridge.json`, `slack-bridge.json`, `discord-bridge.json` | JSON; tokens protected by DPAPI, or Keychain `ai.neuralnomads.codenomad.*` | Same | Nothing | **Both answer**: each server connects with the same bot, as two Rust servers would. `server.lock` prevents it between desktop servers only |
| `<data>/quota-waits.json` | JSON: conversations waiting for a quota; both servers | Same | Nothing | Kept in memory by each; OpenCode takes the message that restarts a conversation once |
| `<data>/integrations-catalog.json` | JSON cache of the integrations list; both servers | Same | Nothing | Last writer wins |
| `<data>/plugin-provision.json` | JSON: removal of the 1.x plugin; both | Not opened: not mounted | Nothing | Untouched |

## Server: extensions

| Where | Form, written by | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `<data>/panel-scripts.json` | JSON version 1: packages, grants, preferences; both servers | Same; records it cannot run are kept | Nothing | Lock on `panel-scripts.lock`, 2 s |
| `<data>/panel-script-notes/<package>/<project>.json` | JSON version 1: a note per conversation; both servers | Same | Nothing | Lock on `panel-scripts.lock` |
| `<data>/panel-extensions.json` | JSON version 1: HTML panels; both servers. One unknown field makes Rust refuse the whole file | Same | Nothing | Lock on `panel-extensions.lock`, 2 s |
| `.codenomad/<sha>/extension-files.json` beside OpenCode's configuration folder | JSON: agents and skills written for OpenCode, by owner; both servers | Same | Nothing | Lock on `extension-files.lock`, both wishes kept |
| OpenCode's `agents/*.md`, `skills/*/SKILL.md` | Markdown written for enabled extensions; both servers | Same; a file the user changed is left alone | Nothing | Protected by the lock above |
| A plugin's own data for its panels | None: in memory until the server stops | Same | Nothing | Each has its own |

Statistics have no file: both servers compute them from OpenCode's conversations.

## OpenCode's own places

| Where | What we do | Blood | Lost or changed | Both at once |
| --- | --- | --- | --- | --- |
| `opencode.db`, `opencode-<channel>.db` | Read only, for history search; deleting conversations goes through OpenCode except the Rust cleanup of their leftovers | Read only | Nothing | SQLite's own locks |
| `opencode.json`, `auth.json` of OpenCode | Changed through OpenCode's API only | Same | Nothing | OpenCode decides |
| OpenCode's program folder, `.codenomad-opencode-install.lock`, user `PATH` | The OpenCode install asked from the settings | Same | Nothing | Shared lock |

## Application

The Blood application writes none of these. What it copies at its first start is said above.

| Where | Form, written by | Blood keeps its own in `CodeNomad-Blood` | What a user does not find in Blood |
| --- | --- | --- | --- |
| `<data>/right-panel-customization.json` (or `RUNE_STATE_DIR`) | JSON: tab and section order, hidden ones | Read until the first change, then its own copy in `~/.config/codenomad-blood` | Nothing |
| `<app>/windows-v1.json` and `.lock` | JSON: windows, tabs, active one | `windows.json` | Nothing |
| `<app>/state.json` and `state.lock` | JSON: drafts, expanded items, filters | `state.json`, `composer-drafts/` | Nothing |
| `<app>/composer-draft-blobs/` | Files named by SHA-256: images of drafts | Same name | Nothing |
| `<app>/outlines-v1.json` | JSON: reading places and conversation outlines | Same name | Reading places |
| `<app>/workspace-file-drafts.json` | JSON: unsaved file edits | Same name | Nothing |
| `<app>/preview-history.json` | JSON: addresses opened in previews | Same name | Preview history |
| `<app>/recent-transcripts-v1.json` | JSON cache of conversations | Same name | Nothing: read again |
| `<app>/restore-enabled.json`, `window-policy.json` | JSON: whether windows come back | `restore-enabled.json` | Nothing |
| `<app>/window-frame.json` | JSON: size and place | In `windows.json` and `zoom` | A zoom beyond 80 to 160 % |
| `<app>/panel-layout.json` | JSON: widths of side panels | Same name | Nothing |
| `<app>/preferences.json`, `memory-seen.json`, `mission-task-seen.json` | JSON: Preferences window, new marks | Mission results in `mission-seen*`; the others: none | New marks of the memory |
| `<app>/paired-device.json` | JSON: secret of a remote server this computer paired with | Same name | The pairing: pair again |
| `<app>/.rune-host.json` and `.lock` | JSON: the server the application started | None: read from `runtime.json` | Nothing |
| `profile-selection/choices.json` in the roaming folder | JSON: profile of the next start | Same name | The chosen profile |
| `device-speech/choice.json`, `choices.lock`, `read-with-system`, `ready.json` and models | JSON and files: speech on this device | Same names; the Rust application's Parakeet model is read where it is, never written | The downloaded model |
| `voice-conversation-engines.json` | JSON: conversation engine by server | Same name | The choice |
| `client-state.json` of older applications | JSON: tabs and drafts of 1.x | Not read | Nothing the Rust application has not imported |
| WebView profiles in `EBWebView` | Chromium folders: cookies of previews | Own folders | Sign-ins made in previews |

Shortcuts, palettes, saved servers, recent folders and preferences are in `<data>` and come from the server: they follow
the user to any application connected to it.

## Registry (Windows)

| Where | What | Blood |
| --- | --- | --- |
| `HKCU\Software\Classes\AppUserModelId\ai.neuralnomads.codenomad.rune` | Name and icon of notifications; application | Same key and name, its own icon |
| `HKCU\...\Uninstall\ai.neuralnomads.codenomad.rune`, Start menu and desktop shortcuts, `%LOCALAPPDATA%\Programs\CodeNomad` | The installed application; setup | **Same identity**: a Blood setup replaces the Rust application. A copy that is not installed writes none of them |
| `HKCU\Environment` | `PATH`, only when OpenCode is installed from the settings | Same |

## What the Blood application changes on a Rust server

Everything goes through the routes a Rust window uses. Preferences are merge patches: a key Blood does not know is never
sent, so it stays. Recent folders and saved servers are lists sent whole: Blood keeps their unknown fields, and the server
refuses the save when another window changed the list meanwhile.
