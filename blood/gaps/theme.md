# Theme

- **Hebrew cannot be read on Windows.** `ui` draws the letters of every line from left to right: its DirectWrite layer (`text_win.c`) drops the direction of each run (`sink_set_bidi` is empty, `bidiLevel` is always 0), while its caret (`bidi_offsets`) follows the right direction, so the two disagree. Rows and panels are mirrored correctly. Given the letters in the order of the eye, `ui` draws them right. From our side that is possible where we place the text ourselves, `cn.richtext` (its lines, caret and selection are ours) and labels of one line with the logical text as accessible name; not in `ui`'s own fields, nor in text it wraps or cuts.
- `ui` has no row that wraps, and a view does not know the width it is given: buttons that do not fit end in an ellipsis, where Rust moves them to a second line.
- A menu opened by a screen reader appears in the middle of the window: `Activate` carries no place.
- A search field shows its caret when it has the keyboard, but not a focus border: a container cannot take the look of a focused child.
- Tabs: by touch, a drag scrolls tabs that do not fit and nothing changes their order there nor opens their menu: `ui` has no long press. The thin bar over them shows where they are and cannot be dragged.
- `ui` has five pointer shapes: a tab being dragged keeps the hand, and what cannot be used keeps the arrow.
- The lines of a menu opened through the application's frame are reached with Tab, not with the arrows: each has its own message, and `menu_lines` needs one `ListState`.
- Tool cards, the timeline rail, mission cards, the status panel, the composer bar and the launcher rows are drawn by their own areas of `app/`, not here.