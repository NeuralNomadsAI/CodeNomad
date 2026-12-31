# Theme

- Tooltips are cut by the scroll area their control is in. `ui` clips an overlay to its scroll ancestor, and a tooltip follows the pointer without a new draw, so it cannot move to the window's root. Until `ui` lets an overlay escape, choose `Tip.BelowStart`, `BelowEnd`, `Above`... near an edge.
- A menu opened by a screen reader appears in the middle of the window: `Activate` carries no place.
- A search field shows its caret when it has the keyboard, but not a focus border: a container cannot take the look of a focused child.
