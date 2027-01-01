# The Blood server against the Rust one

Measured with `client/live` (254 ok against the Rust server) and `tools/compare-servers.ps1`, on `feat/blood` plus the
server commits then waiting to land (open a project and proxy, Git history, project files, HTTPS relays, push,
plugin activation). Those answer here only once landed. Opening a project, listing sessions, messages, agents,
models and the OpenCode proxy reads are identical to Rust's.

## The application against Blood (`tools/journey.ps1 -Server`)

Sign-in, opening the repository, prompting, a tool call, stopping, switching and Settings pass on the same build.
Four steps fail, all passing against Rust:

- Reopening a conversation shows the prompts but no answer or tool card, and "Could not load permission decisions" · server-sessions · `session-history/window|outline` and `permission-receipts` are not routed
- Files and Git · server-git, not landed
- Missions · server-missions, not landed

Wired on `feat/blood` since, not re-measured: plugin controls, web search and image settings, and `publish` to the
event stream.

Not in the list below:

- `GET|POST api/filesystem` (the folder picker) · written in `server/files/browse.blood`, lands after server-opencode's `Launch.unrestricted`
- `tool_link/places.blood` · server-opencode (not landed) · `now - p.worked` underflows and traps the server when the stamp is newer than `now`; write `now < p.worked + RECENT_NS`

## Speed

Default Blood build against a debug Rust build (no release one here), 50 rounds, other builds running (CPU 69 %):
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

- `GET api/meta` · server-core and each area · `capabilities` lists 6 entries, Rust 34. The Blood application reads it to offer cloning (`workspace-clone`, absent) and temporary folders.

## Calls that fail (86)

- `settings.config_files.list` · GET api/config-files · server-settings (logic ported, no route) · status 501
- `settings.images.save` · PUT api/workspaces/{id}/image-settings · server-settings (logic ported, no route) · status 501
- `settings.read_subagent_depth` · GET api/workspaces/{id}/subagent-depth · server-settings (logic ported, no route) · status 501
- `settings.stats.owner` · GET api/workspaces/{id}/service-usage/owner · server-usage (logic ported, no route) · status 501
- `settings.stats.cached` · GET api/workspaces/{id}/service-usage/cache · server-usage (logic ported, no route) · status 501
- `settings.stats.fresh` · GET api/workspaces/{id}/service-usage · server-usage (logic ported, no route) · status 501
- `settings.integrations.load` · GET api/workspaces/{id}/integrations · server-settings (logic ported, no route) · status 501
- `settings.websearch.save_default` · PUT api/workspaces/{id}/websearch-settings · server-settings (logic ported, no route) · status 501
- `settings.server_admin.check_update` · GET api/server/update · server-core (not ported by decision (gaps/server-core.md)) · status 501
- `settings.opencode_actions.login_start` · GET api/opencode/login-start · server-opencode (written in its worktree, not landed (does not compile yet)) · status 501
- `settings.servers.probe_with_pin` · POST api/remote-servers/probe · server-previews (not written) · status 501
- `settings.servers.forget` · POST api/remote-servers/trial-none/forget · server-previews (not written) · status 501
- `agent_api.saved_permissions` · GET api/workspaces/{id}/permission/saved · server-sessions (not routed yet in its worktree) · status 501
- `missions.playbooks` · GET api/missions/playbooks · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.create` · POST api/workspaces/{id}/missions · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.calendars` · GET api/workspaces/{id}/missions/calendars · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.save_calendar` · PUT api/workspaces/{id}/missions/calendars/trial-calendar · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.control_calendar` · POST api/workspaces/{id}/missions/calendars/trial-calendar/pause · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.delete_calendar` · DELETE api/workspaces/{id}/missions/calendars/trial-calendar · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.calendar_for unknown` · GET api/workspaces/{id}/missions/calendars · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.control_calendar_at_revision unknown` · POST api/workspaces/{id}/missions/calendars/trial-none/pause · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `missions.summaries` · GET api/workspaces/{id}/missions/v3/summaries · server-missions (written in its worktree, not landed (mounted there)) · status 501
- `files.list` · GET api/workspaces/{id}/files · server-git (written in its worktree, not landed) · status 501
- `files.preview_of` · GET api/workspaces/{id}/files/preview · server-git (written in its worktree, not landed) · status 501
- `files.preview_path` · GET api/workspaces/{id}/files/preview · server-git (written in its worktree, not landed) · status 501
- `files.preview_host_file` · GET api/filesystem/files/content · unassigned (server/files) (not written) · status 501
- `files.write` · GET api/workspaces/{id}/files/preview · server-git (written in its worktree, not landed) · status 501
- `files.write stale` · PUT api/workspaces/{id}/files/content · server-git (written in its worktree, not landed) · follows the missing read above
- `files.search_contents` · GET api/workspaces/{id}/files/content-search · server-git (not written) · status 501
- `files.open_media` · GET api/workspaces/{id}/files/media · server-git (not written) · status 501
- `files.download_url` · GET api/workspaces/{id}/files/media · server-git (not written) · status 501
- `folders.list home` · GET api/filesystem · unassigned (server/files) (not written) · status 501
- `folders.list` · GET api/filesystem · unassigned (server/files) (not written) · status 501
- `folders.create` · POST api/filesystem/folders · unassigned (server/files) (not written) · status 501
- `git.status_of` · GET api/workspaces/{id}/worktrees/root/git-status · server-git (written in its worktree, not landed) · status 501
- `git.local_diff_of` · GET api/workspaces/{id}/worktrees/root/git-diff · server-git (written in its worktree, not landed) · status 501
- `git.move_paths stage` · POST api/workspaces/{id}/worktrees/root/git-stage · server-git (written in its worktree, not landed) · status 501
- `git.move_paths unstage` · POST api/workspaces/{id}/worktrees/root/git-unstage · server-git (written in its worktree, not landed) · status 501
- `git.commit` · POST api/workspaces/{id}/worktrees/root/git-commit · server-git (written in its worktree, not landed) · status 501
- `git.history_of` · GET api/workspaces/{id}/worktrees/root/git-history · server-git (written in its worktree, not landed) · status 501
- `worktrees.discard` · POST api/workspaces/{id}/worktrees/{slug}/git-discard/confirmed · server-git (written in its worktree, not landed) · status 501
- `worktrees.amend` · GET api/workspaces/{id}/worktrees/{slug}/git-history · server-git (written in its worktree, not landed) · status 501
- `git.init` · POST api/workspaces/{id}/git-init · server-git (not written) · status 501
- `workspaces_clone.clone_repository` · POST api/workspaces/clone · server-worktrees (written in its worktree, not landed) · status 405
- `provider_usage.fetch` · GET api/usage/none · server-usage (logic ported, no route) · status 501
- `native_developer.answer unknown` · POST api/native-developer/channel/{id}/reply · unassigned (server/automation) (logic ported, no route) · status 501
- `native_developer.report_download unknown` · POST api/native-developer/channel/{id}/reply · unassigned (server/automation) (logic ported, no route) · status 501
- `native_developer.detach` · DELETE api/native-developer/channel · unassigned (server/automation) (logic ported, no route) · status 501
- `sidecars.create` · POST api/sidecars · server-previews + settings (edit logic ported, no route (gaps/sidecars.md)) · status 405
- `panel_scripts.integrations` · GET api/panel-scripts/integrations · server-settings (logic ported, no route) · status 405
- `live_voice.run unconfigured` · WS api/speech/conversation/live · server-speech (written in its worktree, not landed) · no live voice socket
- `direct.list_threads` · GET api/direct/threads · server-speech (written in its worktree, not landed) · status 501
- `direct.get_thread unknown` · GET api/direct/threads/dth_trialnone · server-speech (written in its worktree, not landed) · status 501
- `direct.send_reply unknown` · POST api/direct/threads/dth_trialnone/replies · server-speech (written in its worktree, not landed) · status 501
- `direct.settle_form unknown` · DELETE api/direct/threads/dth_trialnone/forms/frm_trialnone · server-speech (written in its worktree, not landed) · status 501
- `direct.mark_read unknown` · POST api/direct/threads/dth_trialnone/read · server-speech (written in its worktree, not landed) · status 501
- `telegram.status` · GET api/telegram/status · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.update_config` · PUT api/telegram/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.create_pairing without token` · POST api/telegram/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.cancel_pairing` · DELETE api/telegram/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.unpair_chat unknown` · DELETE api/telegram/chats/1 · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.remove_binding unknown` · DELETE api/telegram/bindings/dth_trialnone · server-bridges (logic ported, being wired in its worktree) · status 501
- `telegram.delete_config` · DELETE api/telegram/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.status` · GET api/slack/status · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.update_config` · PUT api/slack/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.create_pairing without token` · POST api/slack/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.cancel_pairing` · DELETE api/slack/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.unpair_channel unknown` · DELETE api/slack/channels/D0TRIAL · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.remove_binding unknown` · DELETE api/slack/bindings/dth_trialnone · server-bridges (logic ported, being wired in its worktree) · status 501
- `slack.delete_config` · DELETE api/slack/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.status` · GET api/discord/status · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.update_config` · PUT api/discord/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.create_pairing without token` · POST api/discord/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.cancel_pairing` · DELETE api/discord/pairing · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.unpair_channel unknown` · DELETE api/discord/channels/1 · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.remove_binding unknown` · DELETE api/discord/bindings/dth_trialnone · server-bridges (logic ported, being wired in its worktree) · status 501
- `discord.delete_config` · DELETE api/discord/config · server-bridges (logic ported, being wired in its worktree) · status 501
- `settings.stats.fresh_filtered` · GET api/workspaces/{id}/service-usage · server-usage (logic ported, no route) · status 501
- `native_developer.next_request` · GET api/native-developer/channel · unassigned (server/automation) (logic ported, no route) · status 501
- `settings.watch.follow change` · GET api/events · server-core (staged: `publish` → feed) · a saved setting is never sent to open windows
- `automations.list` · GET api/workspaces/{id}/sessions/{session}/automations · server-sessions (written in its worktree, not landed) · status 501
- `automations.mutate unknown` · POST api/workspaces/{id}/sessions/{session}/automations/aut_trialnone/pause · server-sessions (written in its worktree, not landed) · status 501
- `automations.delete_done` · DELETE api/workspaces/{id}/sessions/{session}/automations/done · server-sessions (written in its worktree, not landed) · status 501
- `plugins.add_source` · POST api/workspaces/{id}/plugin-sources · server-settings (written and committed, not mounted in areas.blood) · status 501
- `plugins.remove_source` · GET api/workspaces/{id}/plugin-controls · server-settings (written and committed, not mounted in areas.blood) · status 501
- `plugins.set_activation unknown` · PATCH api/workspaces/{id}/plugin-controls · server-settings (written and committed, not mounted in areas.blood) · status 501

## Routes the program does not call, also missing

- `GET api/workspaces/{id}/files/search`, `files/media` (project media), `GET api/filesystem/files/media` · server-git folder (not written)
- `GET api/workspaces/{id}/git-branches`, `repository-source` · server-git (branches written in its worktree, not landed; source not written)
- `GET api/workspaces/{id}/sessions/{session}/goal|context/usage|jobs|export`, `permission-mode`, `permission-receipts` · server-sessions
- `GET api/workspaces/{id}/session-media/…`, `session-attachment/…`, `POST …/sessions/import`, `session-pruning/…`, `session-history/…` · server-sessions
- `GET|PUT api/workspaces/{id}/provider-accounts/{x}`, `DELETE api/quota-waits/{x}` · server-usage (logic ported, no route)
- `POST api/workspaces/{id}/missions/…`, `PATCH|DELETE …/missions/v3/{x}` · server-missions (written in its worktree, not landed)
- `GET|POST api/desktop/update`, `POST api/server/update` · server-core (not ported by decision)
- `PUT|DELETE api/sidecars/{id}` · server-previews + settings (logic ported, no route)
- `GET api/remote-servers/ssh-hosts`, `POST api/remote-servers/{id}/connect|browse` · server-previews (not written)
