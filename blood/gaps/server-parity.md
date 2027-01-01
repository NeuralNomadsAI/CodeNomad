# The Blood server against the Rust one

Measured with `client/live` (254 ok against Rust; 240 ok, 13 failed against Blood) and `tools/compare-servers.ps1`, on
`feat/blood` at `0cf3dbd233`. The reads the comparison makes and that are not named below answer as Rust's: among them
opening a project, sessions, messages, agents, models, files, Git and the OpenCode proxy.

## The application against Blood (`tools/journey.ps1 -Server`)

On the same head, 14 of 17 steps pass. Three fail, all passing against Rust:

- A prompt that calls a tool: `Allow Once` shows "Control failed", and the conversation stays blocked · server-opencode · the relay answers 501 to `once` and `always`, only `reject` works (gaps/opencode.md)
- A saved server in a tab of its own: "Server unreachable" · server-previews · `POST api/remote-servers/probe` is not written
- Reopening on the last conversation: the application comes back on New tab · cause not looked for; the step follows the two above

Refused on purpose until ported, and not met by the journey: a new conversation while the settings say Supervised, and a
message relayed to a conversation whose rules CodeNomad wrote · server-opencode · status 503.

## Speed

Measured on an earlier head: every 501 of this table answers since, not timed again. Default Blood build against a debug Rust build (no release one here), 50 rounds, other builds running (CPU 69 %):
only large differences mean something. The twenty reads a journey makes most, median/worst in ms.

| Read (`…` = `workspaces/{id}/instance/api`, `w` = `api/workspaces/{id}`) | Rust | Blood |
|---|---|---|
| …/session/{s} | 16/32 | 18/40 |
| …/session/{s}/permission | 18/160 | 15/210 |
| …/session/{s}/form | 16/61 | 15/43 |
| …/model/default | 14/24 | 14/33 |
| …/agent | 19/41 | 15/39 |
| api/storage/state/ui | 5/9 | 4/6 |
| w/sessions/{s}/permission-receipts?messageId | 28/101 | 501 |
| w/worktrees | 4/7 | 3/7 |
| w/pending-requests | 375/531 | 501 |
| …/session/{s}/inbox | 20/46 | 17/50 |
| …/session/{s}/message | 25/76 | 20/47 |
| api/meta | 5/8 | 4/7 |
| w/sessions/{s}/automations | 145/458 | 501 |
| …/mcp | 10/30 | 9/32 |
| w/sessions/{s}/goal | 213/243 | 501 |
| w/background-shells | 12/19 | 16/28 |
| w/plugin-controls | 28/52 | 501 |
| w/integrations | 25/45 | 501 |
| w/sessions/{s}/permission-receipts?unanchored | 25/34 | 501 |
| api/workspaces | 3/4 | 2/3 |

At rest for 60 s, signed in, repository open, no window: Rust 62 ms CPU, 64 MB working set, 10 MB private, 9 threads;
Blood 250 ms CPU, 19 MB working set, 63 MB private, 31 threads.

## Differences in answers that succeed

- `GET api/meta` · each area · `capabilities` leaves out `workspace-files`, `history-prefetch`, `service-usage`, `provider-usage`, `saved-profile-open`, `opencode-admin`, `conversation-permissions`, `server-self-update`, `desktop-update`. Each area adds its name to `capabilities` in `server/areas.blood` once its routes answer.

The comparison also shows 503 for the reads of Missions: only one server may run the Missions of an OpenCode, and there the
Rust one does. Alone, Blood answers them.

## Calls that fail (13)

- `settings.read_subagent_depth` · GET api/workspaces/{id}/subagent-depth · server-settings (logic ported, no route) · status 501
- `settings.stats.owner` · GET api/workspaces/{id}/service-usage/owner · server-usage (logic ported, no route) · status 501
- `settings.stats.cached` · GET api/workspaces/{id}/service-usage/cache · server-usage (logic ported, no route) · status 501
- `settings.stats.fresh` · GET api/workspaces/{id}/service-usage · server-usage (logic ported, no route) · status 501
- `settings.server_admin.check_update` · GET api/server/update · server-core (not ported by decision (gaps/server-core.md)) · status 501
- `settings.servers.probe_with_pin` · POST api/remote-servers/probe · server-previews (not written) · status 501
- `settings.servers.forget` · POST api/remote-servers/trial-none/forget · server-previews (not written) · status 501
- `provider_usage.fetch` · GET api/usage/none · server-usage (logic ported, no route) · status 501
- `native_developer.answer unknown` · POST api/native-developer/channel/{id}/reply · unassigned (server/automation) (logic ported, no route) · status 501
- `native_developer.report_download unknown` · POST api/native-developer/channel/{id}/reply · unassigned (server/automation) (logic ported, no route) · status 501
- `native_developer.detach` · DELETE api/native-developer/channel · unassigned (server/automation) (logic ported, no route) · status 501
- `settings.stats.fresh_filtered` · GET api/workspaces/{id}/service-usage · server-usage (logic ported, no route) · status 501
- `native_developer.next_request` · GET api/native-developer/channel · unassigned (server/automation) (logic ported, no route) · status 501

## Routes the program does not call, also missing

- `GET|PUT api/workspaces/{id}/provider-accounts/{x}`, `DELETE api/quota-waits/{x}` · server-usage (logic ported, no route)
- `GET|POST api/desktop/update`, `POST api/server/update` · server-core (not ported by decision)
- `GET api/remote-servers/ssh-hosts`, `POST api/remote-servers/{id}/connect|browse` · server-previews (not written)
