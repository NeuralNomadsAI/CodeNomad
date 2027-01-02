# cn.theme

CodeNomad's look. The application builds one `Theme` and lends it to every draw; every control takes `(mut v, t, key, ...)`.

## Theme

| Need | Write |
|---|---|
| A theme | `Theme.built_in(id, dark, high_contrast, touch, locale)`, or `Theme.new(id, dark, high_contrast, touch, inputs, locale)` for a custom palette |
| A colour | `t.c.surface_canvas`, `t.c.text_muted`... Choose by role: the list is `Colors` in `palettes.blood` |
| A translucent colour | `glass(under, colour, alpha)`, never `with_alpha`: `ui` mixes in linear light and the fill would come out too light |
| A translucent colour already laid on a surface | `over(t.c.surface_canvas, t.c.surface_hover_overlay)` |
| A fill behind text | A `chip`, or a box with the fill holding the text: `ui` draws no fill on a text node |
| The icon of a tool | `tool_icon(name)` |
| A size | `SPACE_SM`, `CONTROL_H`, `t.target(CONTROL_H)` for the finger size on touch |
| A font | `font(.Label)`: the list is `Role` in `theme.blood` |
| A message | `t.tr("settings.title")` |
| With arguments | `t.fill("filesPanel.fold.line", [("line", "12")])` |
| A count | `t.count("settings.servers.remove.tabs", n)`: `key.one` or `key.other`, with `{count}` |
| The languages | `strings.LOCALES`, `strings.Locale.find(tag)`, `.tag()`, `.name()`, `.rtl()` |
| Palettes | `PALETTES`, `built_in(id, dark)`, `default_palette(dark)`, `FIELDS`, `Inputs.from_json`, `Inputs.to_json`, `parse_hex` |

Messages come from the Rust catalogues: `node blood/theme/strings/generate.mjs` rewrites `strings/*.blood`.

## Controls

Each call starts with `(mut v, t, key, ...)` unless written otherwise; `look` is a struct of defaults (`ButtonLook {}`), and `msg` is sent when it is pressed. A `name` is what a screen reader says. `Msg` must be `std.Storable`, and `std.Clone` for popups and windows.

| Need | Call |
|---|---|
| Text on one line, or wrapped by its box | `label(mut v, key, text, role, ink)` |
| Text cut with an ellipsis | `cut_label(mut v, key, text, role, ink)` |
| An icon, a spinner | `icon(mut v, key, .Search, ICON, ink)`, `spinner(mut v, key, size, ink)` |
| A button | `button(label, look, msg)`: `kind` `.Primary` for the main action, `.Secondary`, `.Ghost`, `.Danger`, `.Link` in a sentence |
| A button with only an icon | `icon_button(name, .Copy, look, msg)`: `name` is also its tooltip; `on` for a toggle, `kind: .Danger` to remove |
| The X of a window or a panel | `close_button(name, msg)` |
| Text input | `text_field(name, hint, value, look, { move s => ... })` |
| A password | `password_field(name, hint, value, look, submit, { move s => ... })`: `submit` is what Enter sends |
| Search or filter | `search_field(hint, value, status, look, { move s => ... })`; `band: true` at the top of a list |
| On or off, applied at once | `switch(name, on, look, msg)`; `switch_track(on, look)` alone in a row that switches as a whole |
| Any number of choices | `checkbox(name, on, look, msg)` |
| One of a few, all visible | `segmented(name, labels, chosen, { i => ... })`, or `radio(name, on, look, msg)` with explanations |
| One of many | `select(name, value, hint, look, state, { e => ... })` and `select_list(name, items, state, { e => ... })`; `picker(name, value, hint, look, open, msg)` when the application's frame opens the list |
| Actions behind a button | `menu_button(name, .MoreHorizontal, look, state, { e => ... })` and `menu(name, items, state, { e => ... })`; `menu_item(item, lit, msg)` for one line with its own message |
| Any other popup | `trigger(mut v, key, box, name, open, { anchor => ... }) { mut v => }` and `popup(name, anchor, width, close) { mut v => }` |
| A bordered box, a line | `card(look) { mut v => }`, `divider()` |
| A section title | `section_header(title, detail, look) { mut v => trailing }` |
| A row to choose | `list_row(name, look, msg) { mut v => }` with `row_text(mut v, t, title, detail)` and `row_actions(mut v, t, always) { mut v => }` |
| Something that folds | `disclosure(title, open, msg) { mut v => trailing }`, `chevron(open)` |
| A tag, a status, a count | `chip(text, tone, icon)`, `status_dot(mut v, key, ink)` |
| A message, an error | `note(text, tone, kind) { mut v => trailing }`: `.Inline`, `.Box` or `.Banner` |
| Nothing to show, waiting, a share used | `empty_state(title, detail, icon)`, `loading(text)`, `progress(name, ratio, ink)` |
| A window's content, in a popup the frame opens | `dialog(title, look, close, { mut v => body }, { mut v => footer })`; `dialog_width(mut v, wanted)` for one drawn by hand; `window_header(title, close) { mut v => actions }` for a panel |
| A question before acting | `confirm(title, text, action, danger, cancel, act)` |
| A setting, a fact | `setting_row(name, stacked, { mut v => help }, { mut v => control })`, `value_row(name, value, mono)` |
| An explanation | `info_button(name, help, open, { anchor => ... })` and `info_popup(name, help, anchor, close)` |
| Tabs | `tab_strip(tabs, chosen, look, state, { e => ... })`: they scroll sideways and change order by dragging; `panel: true` for those of a panel, which stay. Give each event to the `TabsState`'s `apply`, act on `Pick`, `Close`, `New`, `Menu`, `Rename` and `Move`, and call `follow` after each frame |
| The mark of CodeNomad | `logo(name, size)` |
| What a project is doing | `activity_mark(activity)` and `t.activity(activity)` |
| A file joined to a message | `attachment(name, icon, picture, remove_name, removable, open, remove)` |
| A line that resizes two panes | `splitter(name, size, min, max, tall, after, state, { e => ... })`, with a `SplitState` whose `apply` changes the size |
| A sound level | `level_meter(level)` |
| Where the view is, in what scrolls itself (a `richtext.Doc`) | `scroll_bar(scrolled, held, { move ev => ... })`: `Scrolled.drag` says where the pointer wants the view |

In an area of the application, open popups through its frame and draw only their content here: `menu_lines` for a menu or a list. Elsewhere, what floats is drawn last in the window's root stack: `ui` puts it beside its button, on the side with room, and no scroll area cuts it. The state of a menu or a select is one `ListState` the caller keeps:

```
.Menu { e } => { if s.menu.apply(e, mut cmds) is .Some(i) { ... } }
```

Icon buttons show their name as a tooltip; `tip(mut v, t, text)`, called inside any other control, gives it one. The window draws it with `hint_box`, and shows the hand over what can be clicked with `v.cursor(.Pointer)` at its root and at each overlay's. Its root style takes `ring: .Some(t.ring())`, the ring around what the keyboard is on, so a control needs nothing to show it. The application's frame does all three.

After a change here, test `app` too: its tests find controls by their ids.

`theme/gallery` draws every control: `pwsh -File theme\gallery\gallery.ps1 mist dark forms out.png -Build`; `rtl-forms` draws the page right to left and `touch-forms` at the finger size. Icons come from the Rust ones: `node blood/theme/icons.generate.mjs`.