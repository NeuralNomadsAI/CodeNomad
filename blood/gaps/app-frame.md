# Window frame

Compared with `docs/screenshots/newSession.png`.

- Project tabs show only a name: no folder icon, activity mark or close button, and tabs that do not fit are not reachable. `cn.theme.tab_strip` has all of it, with scrolling and reordering; the frame needs a `TabsState` per window.
- The `+` and Settings buttons are characters: `cn.theme.icon_button` with `.Plus` and `.Settings`.
- The Remote Access button is missing from the title bar.
- The right panel's tabs have no mark under the chosen one and the panel has no pin. The width of both side panels is fixed: `cn.theme.splitter` with a `SplitState` resizes them.
- Nothing shows on a narrow window in place of the side panels.
