# The structure of the application

One way to do each thing in `app/`, `theme/` and the fork's `ui`. To do otherwise, change this page first.

## Layers

| Layer | Holds | Never |
|---|---|---|
| fork `ui`, `ui.kit` (`FORK.md`) | mechanisms any application could use: layout, scrolling, text and selection, fields, a box beside a node, focus, cursor, how a control behaves | a CodeNomad name, colour or size |
| `theme/` | the look: colours by role, sizes, fonts, messages, and **every control**, one function each, over `ui` and `ui.kit` | application state |
| `app/` | state, behaviour, and which control stands where | a control, colour or control size of its own |

A control's spacing, colour or shape changes in one place in `theme`. What `ui` cannot do is built in the fork or left out (`gaps/`), never imitated.

## Areas

An area is a folder of `app/`: `State` (all fields with a default), `Msg`, `Job` and five functions. `sidebar/` is the example for a list, a popup and commands, `agent/` for requests.

| Function | Runs | Does |
|---|---|---|
| `update(mut s, cx, p, msg, mut fx)` | window thread | handles its messages |
| `event(mut s, cx, p, e, mut fx)` | window thread | reacts to `Event`: connection, session, preferences, server |
| `draw(s, cx, p, mut v)` | window thread, often | sends its own `Msg` |
| `popup(s, cx, p, name, mut v)` | window thread | draws a popup it opened |
| `work(job, backend, tell)` | another thread | waits, reads files, calls the server; `tell(msg)` as often as needed |

`p` is the project tab; `link`, `launcher`, `settings` and `status` exist once and have none.

- **State changes only in `update` and `event`.** `draw` and `popup` read `State`, `Cx` and `Project`, and never ask where the mouse is: styles do (`hover_opacity`).
- **What changes anywhere else raises a counter** (`still.blood`): `app.seen`, `tab.seen.touch(area)` or the area's own. The frame repeats the last picture of a part until its counter moves. The suites draw every picture twice and name one that is old; a test that writes state by hand raises the counter too (`Rig.prefer`).
- **Each message costs a picture, a timer's included**: one timer at a time, not one for each letter, word or step of a scroll.
- `arrange` also runs between the layout of a picture and its presentation (`Runner.fitting`), only because `cn.richtext` measures with the window's fonts (`r.lay()` in a test). What follows the width of a node is `v.sized`. `App.anchor` and `catch_up`, after a picture, stand in for what `ui` lacks: add nothing there.
- An area never reads or draws another's state. A value two areas show goes in `Project` or `Cx`; a request to the application is an `Act`; another area of the tab gets `.Tell { msg: .Composer { msg: ... } }`.
- `fx.run(job)` uses one of eight workers; a job that lasts is `fx.follow("key", job)`, looping on `!std.tasks.scope_cancelled()` until replaced, `fx.leave` or the tab closes.
- Number each read (`serial` in `agent`) and drop a late answer.

## The application

| File (`cn.app`) | Holds |
|---|---|
| `app.blood` | state, messages, `update` |
| `acts.blood` | a message reaching its area, and what the area asks for (`Act`) |
| `events.blood` | which tabs hear an event |
| `popups.blood` | closing and anchoring popups |
| `arrange.blood` | measuring for a picture, catching up, leaving |
| `areas.blood` | the list of areas |
| `frame.blood` | the window |

## Controls

- Call `theme` with a `Look`. Do not wrap a control in a function of your own or build one with `v.row` and `on_click`: add the control or the variant to `theme`.
- In `app/`, `ui.Style` and `ui.Box` only arrange: direction, `SPACE_*` gaps and padding, the width of content. Colours are `cx.theme.c.<role>`. Heights, radii, borders, shadows, icon and touch sizes are theme's.
- Text is `label`, or `cut_label` (no cutting by hand). A string cut to a length is `clipped`, a past time `ago`. Rows are `list_row`, rules `divider`, boxes `card`, folds `disclosure`.
- Fields are `text_field`, `search_field`, `password_field`, and `text_area` for several lines over a `ui.TextArea`, which holds text, caret and undo. The app lays out and types no field; what Enter and the like do is a `v.on_key` right after.
- A read shows `loading`, `note` with tone `.Danger`, or `empty_state`; news is `Act.Notify`.

## Popups, focus, keys

- `fx.popup("name", .At { id } | .Dialog | .Alert | .Float)`, drawn by `popup`; pass the id from `v.scope_id().child("key")`. The frame places, dims and closes it. No overlay of your own. A new overlay root takes `v.cursor(.Pointer)`: nothing is inherited past it.
- Inside: a menu or choice list is `menu_lines` (arrows, Home, End, Enter); a dialog is theme's `dialog` frame with `dialog_width`; a question before acting is `confirm`.
- Up, Down, Home and End move between the controls of an anchored popup.
- Closing gives the focus back. A dialog with a field focuses it (`Act.FocusPopup`).
- Every action works without a mouse: a right-click menu also has a button; every control has a name.
- `v.key` in `draw` for shortcuts (Ctrl is `cmd` off macOS; a popup silences those beneath), `commands` for those a user may change, `v.on_key` for the focused node only.
- A node id that another file needs comes from a function of the area that draws it. Production code never calls `cn.app.testing`.

## Lists and drags

- A short list is `v.scroll` of keyed rows, a long one `v.list` over `ui.VList`; a document (conversation, file, patch, output) is `richtext.Doc`.
- Scrolling, glide and drag-scroll belong to `ui`: no spacer window, scroller or autoscroll timer of an area's own.
- Resizing is `splitter`, tabs are `tab_strip`, the rest `v.on_drag`.

## Files

One job per file: `<area>.blood` (state, messages, `update`, `event`), `view.blood` (drawing), `work.blood` (requests); past about 500 lines, split by subject. `contract.blood` holds what areas and application share.

## Live events

`.Server { topic, workspace, data }` is each event of the area's project, and those naming none. OpenCode's own have topic `instance.event`: `cn.client.stream.route_of(data)` gives name and session. `.Online` and `.Gap` mean events were missed: read again. `.Shown { area }`: the right panel now shows `area`. A `work` that must listen itself takes the `live` of `run` (`areas.blood`).

## Shared values and `p.data`

- `Cx`: `theme` (with `tr`), `link`, `prefs`. `Project`: tab, window, workspace, path, `session`, `backend`, `server`. A tab's areas get its server's `backend`, link and events; the shell's areas hear the window's server alone, and notifications saved servers too.
- A SideCar tab (`Project.sidecar`) has no folder: only the preview is drawn.
- `p.data` is kept by `app/state/` from events, before areas hear them; read only. `sessions` (up to 20,000, unordered: walk `kids_of`, `under`, `above`, `telling()`; `rev`), `talk` (draw `shown()` rows; `revs[i]` per row, `shape` for the set), `pending` (`asks(id)`). Ask with `fx.act(cn.app.state.ask(.Older))` and its siblings.

## Saving

- The composer owns drafts; others send it a message. `app/state` owns what shows a conversation at once. `part_tab` is where an area saves what it holds.
- A write to the profile is a job listed in `AreaJob.in_order`, through `Store.merge`, carrying `Cx.generation` (`Act.Admit` after a clear). `Project.key` names a tab across launches.

## Windows

`panels.blood` places side panels. An area never asks which window it is in (`Project.win`). What must come back is a field of `SavedWin` or `SavedTab`. Until the server opens its folder a tab is `Project.away`, with no `backend`, and `Project.workspace` may change later.

## Tests and pictures

- `cn.app.testing.Rig` is the application without window or server: `tell`, `click`, `key`, `input`, `shows`, `r.app.work`. Test `work` with the `http` stub (`client/README.md`).
- A node with `on_drag` gets no click: treat an `.End` that did not move as one (send `Move`, `Down`, `Up` in a test).
- `tools\shot.ps1 OUT.png [W H]` draws `sample` of `shot.blood`: look before landing. `tools\try.ps1` runs the real application on an invisible desktop with its own server (`drive.ps1`, `journey.ps1`, `panels.ps1`).

## Sharing files

Edit your folder freely. `contract.blood`, `shot.blood` and the files of `cn.app` above are shared: small changes, landed soon. Before moving a file, ask who holds it.
