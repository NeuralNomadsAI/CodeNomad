# How an area plugs into the application

An area (chat, composer, files...) is a folder of `app/` with its own state, messages and drawing. All of them exist and are wired: fill in `app/<area>/`, set `READY` to true, and it appears. `sidebar/` is the example to copy for a list, a popup, commands and tests, `agent/` for requests.

## The five functions

Every area has `State` (all fields with a default), `Msg`, `Job` and:

| Function | Runs | Does |
|---|---|---|
| `update(mut s, cx, p, msg, mut fx)` | window thread | the only place its state changes |
| `event(mut s, cx, p, e, mut fx)` | window thread | reacts to `Event`: connection, session, preferences, server |
| `draw(s, cx, p, mut v)` | window thread, often | reads only, sends its own `Msg` |
| `popup(s, cx, p, name, mut v)` | window thread | draws the content of a popup it opened |
| `work(job, backend, tell)` | another thread | requests; calls `tell(msg)` as often as needed |

`p` is the project tab. The areas that exist once (`link`, `launcher`, `settings`, `status`) have no `p`. Never wait, read a file or call the server outside `work`.

## Asking for something: `Fx`

- `fx.run(job)`: work on another thread. A late answer to an older question is yours to drop: number your reads, as `serial` does in `agent`. An answer for a closed tab is dropped for you. Eight workers serve everyone: a job that lasts goes through `follow`.
- `fx.follow("key", job)`: a job that lasts, on a thread of its own. It is cancelled when you follow something else under the same key, call `fx.leave("key")`, or when the tab closes. Loop on `!std.tasks.scope_cancelled()`. `link.listen` is the example.
- `fx.send`, `fx.after(ms, msg)`, `fx.focus(id)`: commands to the window.
- `fx.act(...)`: a request to the application, listed in `Act` (`contract.blood`): open a session, show a panel, notify, copy. `.Tell { msg: .Composer { msg: ... } }` sends another area of the tab one of its messages. Need a new request? Add a variant and its arm in `app.blood`.

## Measured text

`cn.richtext` lays text out with the window's fonts, which `update` and `draw` cannot reach. An area that uses it has a sixth function, `arrange(mut s, cx, p, host, room, rect)`, that `App.arrange` calls between two pictures with the room its last picture had; `rect(id)` finds a node of that picture. The message it answers asks for another picture. In a test, `r.lay()` inside `provide { ui.WindowHost }` does it.

## Live events

`event` receives `.Server { topic, workspace, data }` for each event of the area's project, and for those that name none. `topic` is the `type` of `data`, the whole event: `storage.configChanged`, `workspace.filesChanged`… The events of OpenCode itself all have the topic `instance.event`: `cn.client.stream.route_of(data)` gives their native name, their session and whether they are a piece of streamed text, and `event.data` in `data` holds the rest (`cn.client.str_at(data, "event.data.title")`). Return at once for those that don't concern you. `.Online` and `.Gap` mean events were missed: read again. The link is `.Online` only once events arrive, so nothing read after `.Online` can be out of date unnoticed.

`.Shown { area }` says that the right panel now shows `area`: read there what nobody looked at until now.

A conversation that must check what it reads against the events keeps a listener of its own: give its `work` the `live` that `run` receives in `areas.blood`, as `link` does.

## Shared values

- `Cx`: `theme` (colours, sizes, fonts, `tr` for messages, right-to-left), `link`, `prefs` with `pref_bool`.
- `Project`: tab, window, workspace, path, open `session`, `backend` for its requests, `server`.
- A tab belongs to one server (`Project.server`, empty for the window's own; a saved one is reached through it). Its areas get that server's `backend`, `cx.link` and events. The areas of the shell hear, and list in `cx.open`, the window's server alone; the notifications also hear saved servers' sessions and list their tabs (`OpenTab.server`, `OpenTab.via`).
- A SideCar's tab (`Project.sidecar`) has no folder or workspace: the window draws the preview area alone, and no area hears events or catches up for it.
- What two areas both show belongs in `Project` or `Cx`, not in one area's state. Add the field there.

## Sessions, messages, activity, requests: `p.data`

`app/state/` keeps it current from the server's events, before any area hears of them. Read it, never write it.

- `p.data.sessions`: `rows` (in no order, children and archived ones included; a project can hold 20,000: walk `kids_of(id)`, `under(id)`, `above(id)` or `telling()` instead), `find(id)`, `doing(id)`, `is_busy(id)`, `is_unseen(id)`, `folders`, `loading`, `failed`; `rev` changes with any of these.
- `p.data.talk`, the open conversation: `phase`, `rows` (`cn.client.Message`, the reply being written included), `running`, `usage`, `queue`, `older`, `newer`. Draw only the first `shown()` rows: a staged undo hides the rest. `revs[i]` changes when row `i` does, `shape` when rows come, go or are replaced: a token changes one entry of `revs`, so lay out only that row.
- `p.data.pending`: the permissions and forms waiting, of every session; `asks(id)` for one.
- To ask: `fx.act(cn.app.state.ask(.Older))`, or `.Newer`, `.Around { message }`, `.Oldest`, `.Latest`, `.Retry`, `.Back`, `.Forward` (`visits.can_go` says whether they lead anywhere).
- Chat says where the reader is with `ask(.At { place })`, `.None` at the end; `talk.place` is where to open.
- `Cx.store` is the profile's folder: hand it to a job, and write with `Store.merge`, since several tabs share a file.

## Drafts, and what is saved

- The composer owns a draft, on screen and on disk (`composer/saved`, one file each through `Store.save_draft`). It saves it 0.3 s after a change and when its tab closes. Another area that wants to write a prompt sends the composer a message. `Project.unsent` lists the conversations with something not sent.
- `app/state` owns what makes a conversation show at once (`state/saved`) and when the application closes: `part_tab` is the one place where an area saves what it holds, whether the tab, its window or the application goes.
- A job that writes to the profile's folder belongs in `AreaJob.in_order`: one thread does those in the order asked, and the application waits for them before it stops.
- Writes carry `Cx.generation`. After `Store.clear` or `set_restore_enabled`, send `Act.Admit` with the new one.
- `Project.key` names a tab from one launch to the next, `Cx.keys` lists those that are open.

## Popups, menus, dialogs, keys

- `fx.popup("name", .At { id })` attaches one to a node; pass the node's id in the message, from `v.scope_id().child("key")` while drawing. `.Dialog` centres it over a scrim. The frame places it, closes it on Escape or a click outside, and returns the focus. Never draw your own overlay.
- Shortcuts: `v.key(...)` in `draw`. On Windows and Linux Ctrl is `cmd`. A popup silences those beneath it.

## Windows

`panels.blood` decides which side panels stand beside the conversation, and which one lies over it in a narrow window. `v.width()` is the window's width: an area that changes with its own room measures it in `arrange`.

`App.wins` lists them; a tab belongs to one through `Project.win`. An area never needs to know which one it is in.

`layout.blood` keeps what they show for the next launch. Something of a window or a tab that must come back is a field of `SavedWin` or `SavedTab`. A tab that comes back, or whose server restarted, is `Project.away` until the server has a workspace for its folder: its `backend` is `.None`, and it hears `.Online` once it has one. `Project.workspace` can therefore change while a tab is open.

## Tests and pictures

- `cn.app.testing.Rig` is the whole application without a window or a server: `tell`, `click`, `key`, `input`, `shows`, and `r.app.work` for the jobs asked for. `testing.at(.Sidebar)` gives the id your nodes are under. Test `work` with the `http` stub, as `client/README.md` shows.
- A node with `on_drag` never gets its pointer click, even without movement: treat an `.End` that did not move as the click. `Rig.click` does not show this; send `ui.Input.Move`, `Down` and `Up`.
- `pwsh -NoProfile -File blood\tools\shot.ps1 OUT.png [WIDTH HEIGHT]` draws the sample application to a picture, without a window. Put your sample state in `sample` of `shot.blood`. Look at it before landing, and compare it with `docs/screenshots`.
- `pwsh -NoProfile -File blood\tools\try.ps1` runs the real application on an invisible desktop, against a server and an OpenCode of its own. `tools\drive.ps1 cn-try shot:FILE.png` takes its picture. Never use the server the user works with.
- `tools\journey.ps1` and `tools\panels.ps1` use that window step by step, with a picture of each. `panels.ps1 -Server <exe>` tries the panel extensions against another server and ends with the panel calls it answers; `-CallsOnly` skips the window.

## Sharing files

Edit your folder freely. `contract.blood`, `areas.blood`, `app.blood`, `frame.blood` and `shot.blood` are shared: keep additions small and land them soon.
