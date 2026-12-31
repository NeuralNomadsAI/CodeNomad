# Theme

- Tooltips are cut by the scroll area their control is in. `ui` clips an overlay to its scroll ancestor, and a tooltip follows the pointer without a new draw, so it cannot move to the window's root. Until `ui` lets an overlay escape, choose `Tip.BelowStart`, `BelowEnd`, `Above`... near an edge.
- A menu opened by a screen reader appears in the middle of the window: `Activate` carries no place.
- A search field shows its caret when it has the keyboard, but not a focus border: a container cannot take the look of a focused child.
- Project tabs share the width and shrink; they do not scroll or change order by dragging. `ui` only scrolls vertically. Reordering needs the places of the other tabs, which a drag event does not carry.
- A resize handle keeps the ordinary pointer: no call sets `ui.PointerCursor` from a view.
- Tool cards, the timeline rail, mission cards, the status panel, the composer bar and the launcher rows are drawn by their own areas of `app/`, not here.
