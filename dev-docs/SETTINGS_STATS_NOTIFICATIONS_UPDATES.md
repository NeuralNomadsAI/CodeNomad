# Settings stats, notifications and updates

Part of [SETTINGS.md](SETTINGS.md).

## Returning to the same Stats period

Open **Stats** with **Entire service**, **Tools → None** and a seven-day
period. Once the figures appear, choose **Previous period** and then
**Next period**. Even if a minute passes between clicks, the end time
matches the original snapshot. Choose **Latest** to bring it up to date.

1. **Previous period** captures the displayed snapshot's `range.to` as
   `window_anchor_to`. Without a snapshot or an existing anchor,
   [`effective_anchor`](../packages/rune-app/src/settings/stats/controls.rs)
   uses the current time. For an end time `T`, the
   [window calculation](../packages/rune-app/src/settings/stats/state.rs)
   moves from `[T − 7 days, T)` to `[T − 14 days, T − 7 days)`.
   The shared boundary belongs to the newer period. Each day spans
   86,400,000 milliseconds.
2. **Next period** returns `window_offset` to zero and keeps the anchor.
   The [dashboard](../packages/rune-app/src/settings/stats.rs) still calls
   `fresh_filtered`, so the saved service period stays untouched. In the
   [navigation fixture](../packages/rune-app/src/settings/stats/tests.rs),
   even a clock 500 seconds past `T` yields the original range. The same
   round trip covers 7, 30, 90 and 365 days.
3. **Latest** clears the anchor. With the original settings this restores
   the default `owner`/`cached`/`fresh` path. If **Current project** is
   selected or **Tools** is set to **Summary** or **Detail**, the next
   read uses a rolling range and keeps the filters. Choosing a period
   length also resets the anchor.

For keyboard navigation, follow the [focus handlers](../packages/rune-app/src/settings/stats/view.rs).
In the [keyboard fixture](../packages/rune-app/src/settings/stats/view_tests.rs),
pressing **Enter** on **Next period** at offset one disables that button
and moves focus to **Latest**. Pressing **Enter** again returns focus to
**Previous period**.

## Reading project Stats without changing the saved period

The [server fixture](../packages/server-rs/src/usage/tests.rs) requests
seven days of tool detail for a folder outside Git. It gets three calls:
two successful reads and one failed edit. The project's totals come back
with `projectId: "dir_non_vcs_hash_123"` and the fixture's `ui.serviceUsage`
stays empty.

1. **Choose the read.** For `GET /api/workspaces/{id}/service-usage`,
   [`fresh_filtered`](../crates/codenomad-client/src/settings/stats.rs)
   sends a half-open interval `[from, to)` in epoch milliseconds, a time
   zone, `scope` and `tools`. The [query parser](../packages/server-rs/src/usage/query.rs)
   treats either explicit filter as a filtered read, even `scope=service`
   or `tools=none`. Combining a filter with `restorePeriod=true` returns
   `400`. Compare the [Stats panel](../packages/rune-app/src/settings/stats.rs)
   calls to `cached` and `fresh` during [period restoration](CACHE_REFRESH_CONVENTIONS.md#stats-restoration-and-native-cost).
2. **Check the project.** With `scope=project&tools=detail`,
   [`resolve_root_project`](../packages/server-rs/src/usage/project.rs)
   verifies the workspace root and reads its OpenCode Location. The
   [handler](../packages/server-rs/src/usage/mod.rs) sends the resulting
   `project.id` as `project` to `/api/experimental/session/stats`.
   Count requests in the fixture: one Location lookup and one Stats read.
   A caller-supplied `projectID` fails before either call. A Location
   returning the literal ID `global` stops after the lookup with
   `403 global_scope_not_allowed`. Never substitute service totals.
3. **Interpret the result.** The [validator](../packages/server-rs/src/usage/validate.rs)
   checks the exact range and requested tool mode. The server rechecks
   workspace and directory ownership before publishing. `Tools::None`
   has no totals. In the [client fixture](../crates/codenomad-client/src/settings/stats_tests.rs),
   `Summary` reports zero calls. Only `Detail` supplies per-tool rows.
   The failed edit counts even though its median duration is absent.
   The server fixture returns `413 too_large` for 2,001 tool rows.

Check the request scope, tool mode, exact range and owner proof before
publishing a reply. In `filtered_replies_are_fenced_to_active_scope_tools_range_and_owner`,
a late owner response identifying `root-b` clears the figures already
accepted for `root-a`. Responses with `401`, `403` or `413` also clear the
display. The route sets `Cache-Control: no-store` and limits the interval
to 366 days and the native Stats response to 8 MiB, 2,000 models and
2,000 tool rows.

## When a notification waits for settings

In the [delivery fixture](../packages/rune-app/src/shell/notifications/tests.rs),
the window is unfocused and `Config` is refreshing. The same `NeedsInput`
notice (`1:question`) arrives twice. [`system_notification`](../packages/rune-app/src/settings/delivery.rs)
returns `WaitingForSettings`. [`deliver`](../packages/rune-app/src/shell/notifications.rs)
keeps one entry in `deferred` per category, event ID and **full target**,
including the tab, workspace and occurrence. The fixture restores the
confirmed settings, retries that entry and records one System notification.

If the count stays at zero, check two things:

- **Is the question still open?** After [the initial check](ARCHITECTURE_BOUNDARIES.md#checking-a-question-or-completion-before-notifying),
  [`collect`](../packages/rune-app/src/shell/notifications/attention.rs)
  removes deferred requests that disappear from the updated list.
  On retry, [`observes_notification`](../packages/rune-app/src/workspace/state/notification.rs)
  checks ownership and an online observer for the conversation. A
  completion also requires that work has stopped.
- **Which destinations are enabled?** Delivery uses the
  [confirmed configuration](../packages/rune-app/src/settings/preferences/document/mod.rs).
  [`claim_routes`](../packages/rune-app/src/shell/notifications/messages.rs)
  tracks Screen and History together, separately from System. On desktop,
  focus in the main window or Preferences suppresses System unless
  `osNotificationsAllowWhenVisible` is true. In the [focus test](../packages/rune-app/src/shell/notifications/in_app/tests.rs),
  the first copy claims History while the window has focus. After the
  window loses focus, a second copy claims only System.

For a missing or unexpected default, trace
[the first route change](CACHE_REFRESH_CONVENTIONS.md#saving-the-first-notification-route).

[Direct alerts](DIRECT_CHANNEL.md#system-alerts) wait for the same confirmed
settings and are retried on a later poll. Their `directMessages` route is this
device's, also while a saved server is shown.

## Why do two tabs produce one System notification?

In the [two-window test](../packages/rune-app/src/shell/notifications/tests.rs),
deliver `NeedsInput` event `1:form-1` for `ses_root` in an unfocused window.
Close the first tab and deliver the same event from another workspace in
that window. The count stays at one. A second unfocused window records
its own copy.

- [Closing the tab](../packages/rune-app/src/workspace/state/tabs/close.rs)
  calls `forget_tab`. It drops that tab's deferred notices and click routes
  but keeps the window's recent delivery claims.
- For the same category and event ID, [`same_event_scope`](../packages/rune-app/src/settings/delivery.rs)
  compares session IDs and server IDs across tabs. If both server IDs are
  absent, it compares backend URLs. A target with a server ID matches only
  another target with that ID.
- [`deliver`](../packages/rune-app/src/shell/notifications.rs) stops at
  `already_delivered` while the System claim is retained. If the OS stays
  quiet, trace `Host::show_system`: `claim_routes` records the attempt
  before the call to the platform.

## Why does a Web notification have `aria-live="off"`?

Follow `checkNotifications` in the
[Chromium fixture](../packages/rune-app/fixtures/providers-web/checks-settings-sections.mjs).
The `tui.toast.show` event creates a **Fixture toast** card. Inspect two
nodes in the accessibility tree:

| Node | Informational message | Error |
|---|---|---|
| [Visible card](../crates/rune-theme-codenomad/src/shell/notices.rs) | `role="status"`, `aria-live="off"` | `role="alert"`, `aria-live="off"` |
| Announcement with `aria-atomic="true"` | `aria-live="polite"` | `aria-live="assertive"` |

The card exposes the title as its name and the message as its description.
On Web, [`Inbox::announce_pending`](../packages/rune-app/src/shell/notifications/in_app.rs)
sends the title and body through `Tx::announce` once per toast record.
A blank title yields just the body. The [urgency mapping](../crates/rune-theme-codenomad/src/shell/notices/history.rs)
also assigns `polite` to warnings and successes.

Compare the [inbox test](../packages/rune-app/src/shell/notifications/in_app/tests.rs)
with the Chromium fixture:

- With history open, `First` and `Second` wait. On resume both are
  announced once. The history-only entry brings the unread count to three.
- Two separate `Same error` records produce two assertive announcements.
  Checking the same records again produces zero.
- In the 390 px Chromium fixture, the two-second **Fixture toast** expires
  while **More actions** still reports `1 unread`. The next error brings
  the count to `2 unread`.

For a failed save, trace `settings.preferenceSaveFailed` from the
[settings poll](../packages/rune-app/src/settings/poll.rs) through
[`variant_for`](../packages/rune-app/src/shell/notifications/messages.rs).

## Counting conversations on the app icon

In the [workspace fixture](../packages/rune-app/src/shell/workspace_hooks.rs),
`ses-wait` needs permission and `ses-work` is working. With **Show conversation
status** enabled, the count is one. Windows shows Paused because waiting
takes priority over Busy. With just the working conversation, the count
is zero and the progress indicator can still show Busy.

After Settings polling, [`publish_icon_status`](../packages/rune-app/src/shell/notifications.rs)
uses the window's open tabs. [`icon_status_by_scope`](../packages/rune-app/src/workspace/state/idle_markers/hydration.rs)
groups observations by session ID and [attested server](../packages/rune-app/src/workspace/state/idle_markers/authority.rs).
Tabs without an attested server count separately.

- A pending permission or Form in any contributing tab counts the conversation
  once as waiting.
- A finished conversation counts only if every contributing tab reports it
  as an unseen top-level completion. A child can keep a
  [sidebar badge](UI_SHELL.md#marking-a-session-tree-as-read) without adding
  to this count.

In the [two-server fixture](../packages/rune-app/src/workspace/state/idle_markers/tests/owner_move_reconnect.rs),
viewing `ses_same` on `srv-a` leaves one unseen completion on `srv-b`.
Compare the [notification tests](../packages/rune-app/src/shell/notifications/tests.rs)
for the sum: two waiting and one finished produce a count of three.

## Which update feed did Info actually check?

Start with the [server preference tests](../packages/rune-app/src/settings/preferences/tests/info.rs).
Two requests can fail with very different consequences:

- **Lost write response.** Choose Preview, then try Stable while Preview is
  pending. [Preferences](../packages/rune-app/src/settings/preferences/server.rs)
  accepts the first choice. The `PATCH /api/storage/config/server` response
  drops. A `GET` with `authoritative=1` returns `preview` and settles the write.
- **Failed read before writing.** Choose Preview during a server settings
  read that returns 503. The choice fails. Once it settles,
  [Info](../packages/rune-app/src/settings/info.rs) rereads `/api/meta` and
  finds `stable` with `serverVersion: "after-failure"`.

The [offer tests](../packages/rune-app/src/settings/info/update_tests.rs)
follow the next decision. After changing feeds, `feed_unconfirmed` hides
the previous Alpha offer until metadata names a recognized feed. Missing
metadata, `{}` and `nightly` all leave confirmation pending. Once Stable is
confirmed, a late Alpha check cannot supply the Stable result.

The [installer](../packages/rune-app/src/platform/updater/install.rs)
checks the feed again before downloading. If it reports `OfferChanged`
after an empty poll, [Info](../packages/rune-app/src/settings/info/updater.rs)
discards the offer and requests new metadata and a new check. See also
[the launcher's feed check](TAURI_UPDATER.md#the-feed-changes-before-a-download).

### Which computer does Info update?

The **Server** selector in Info follows the tab that opened Settings. The
[server controls](../packages/rune-app/src/settings/info/server_admin.rs)
show **Update CodeNomad** for a selected desktop advertising `desktop-update`,
including the host of a paired browser or phone. The computer's name and version
identify the destination. Its own native Updates card handles local installation.
An independent server advertises `serverSelfUpdate.supported` for **Update server**.

The [client](../crates/codenomad-client/src/settings/server_admin.rs) checks
`GET /api/desktop/update` and sends the displayed feed and version back to the
same connection. A changed offer starts another check. On restart, a missing
or partial receipt, or a relay timeout, Info reads the selected computer's
version without repeating the installation. `update_failed` from the target
reports the failure immediately.
See [desktop handoff](TAURI_UPDATER.md#updating-the-computer-selected-in-info).

### Did the server restart?

[Server controls](../packages/rune-app/src/settings/info/server_admin.rs)
use the selected server. Its [metadata](../packages/server-rs/src/meta.rs)
reports `serverSelfUpdate.supported` and `server-restart` separately, and a `startId` that is new at each start.
`server-shutdown` announces `POST /api/host/shutdown` to every signed-in client;
Info shows Troubleshooting, with **Restart server** and **Stop server**, only for what the selected server reports.
Any signed-in client (local caller, paired browser or paired server) can call
`POST /api/server/restart` and `GET`/`POST /api/server/update`
([path rules and their test](../packages/server-rs/src/auth_types/paths.rs)). When the
server cannot update itself (for example a desktop server, or an executable folder it cannot
write to), the `GET` answers `supported: false` with a `reason` and the `POST`
answers `409` with that reason as `code`.

Follow the [requests](../crates/codenomad-client/src/settings/server_admin.rs)
to the [server](../packages/server-rs/src/host/upgrade/api.rs):

1. `GET /api/server/update` checks availability. In the
   [loopback test](../packages/server-rs/src/host/upgrade/tests.rs),
   the check finds `1.3.0` and leaves the `1.2.1` installation intact.
2. `POST /api/server/update` runs the upgrade in a separate task that holds
   the update lock through a client disconnect. A successful upgrade replaces
   the binary and web files, then schedules a restart.
   `POST /api/server/restart` requests a restart on its own. Both return
   `409 update_in_progress` if the update lock is busy. A quick second restart
   request is harmless; a shutdown request (`POST /api/host/shutdown` or a
   termination signal) overrides a pending restart. The first signal finishes a
   clean stop; a second exits at once.
3. `restarting: true` acknowledges the request (if a shutdown won during
   `POST /api/server/update`, the response reports `restarting: false`).
   `POST /api/server/restart` answers `409 exe_unavailable` and keeps serving
   when the startup executable file is missing. Once accepted, the server
   schedules shutdown after 250 ms, drains listeners, and
   releases `runtime.json` and `server.lock` immediately before the replacement
   starts. Only a Windows desktop daemon under
   `server-login-launcher.exe --supervise` [exits with code 75](../packages/server-rs/src/main.rs):
   that launcher restarts it at once, outside its crash count, and a requested
   stop leaves it with code 0 even when a drain times out. Every other `serve`
   server [relaunches itself](../packages/server-rs/src/host/relaunch.rs):
   `exec` of the startup executable path on Unix, which keeps the PID for a
   shell, service manager or container, and a no-window spawn on Windows that
   waits for its predecessor. A self-update installs the new version at that
   same path. The exiting server writes its requested and bound ports to
   `restart-ports.json` in the data folder and deletes it if the relaunch fails.
   The next server reads and deletes that file at startup (a desktop daemon once
   it holds `server.lock`), ignores it after five minutes, and keeps a bound
   port when the requested one is unchanged.
   Servers with `CODENOMAD_NATIVE_PARENT=1` omit `server-restart`. Info waits
   three seconds after acknowledgement before requesting fresh metadata. After
   **Restart server**, `wait_for_restart` in
   [server_admin.rs](../crates/codenomad-client/src/settings/server_admin.rs)
   then polls `/api/meta` every two seconds until its `startId` changes, for at
   most two minutes. After an installation, or when the old server reported no
   `startId`, the [read](../packages/rune-app/src/settings/info.rs) retries after
   2, 4, 8 and then every 16 seconds while the computer is unavailable and Info
   stays open. On Web, a 401 during either wait means the password session ended
   with the old server: `metadata_across_restart` reloads the page once to reach
   sign-in.
   After an installation the requested version ends the wait. While the host
   holds the update lock, `updateInProgress` in `/api/meta` resets the retry
   timer. If the idle host keeps answering with the old version for three
   minutes, Info offers a manual retry,
   since a window can cancel closing. Check
   the returned server version to confirm the upgrade, especially if the
   original response was lost.

### Which files survived a failed portable server update?

For `502 update_failed` from `POST /api/server/update`, check the server's
`upgrade` log for `Server update failed` and the paths following
`rollback incomplete`. The [handler](../packages/server-rs/src/host/upgrade/api.rs)
schedules a restart only on `Upgraded`. Inspect the executable and `public/`
separately before retrying.

The [portable installer](../packages/server-rs/src/host/upgrade/mod.rs)
records each successful rename and installs the executable last. Compare
three cases in the [rollback tests](../packages/server-rs/src/host/upgrade/tests.rs):

| Failure | Expected state |
|---|---|
| Incomplete archive | Validation precedes the swap. The current executable and any existing `.old` copy remain intact. |
| A broken `public/` link blocks installation of the new web files | Undo runs in reverse order. The original executable returns and the link stays. |
| A restore destination is occupied | The saved copy and the occupant both survive. Rollback still attempts the remaining paths and reports each failed move. Preserve those backups. |

For a [managed user service](../packages/server-rs/install/README.md#release-serial-and-key-rotation),
use its release rollback procedure. Never replace files in a managed release
directory in place.
