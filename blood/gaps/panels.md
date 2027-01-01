# Gaps: panels

- `app/panels` runs the installed and bundled panels. Missing there: catalogue, ZIP import and permission review; pictures (`images.read`) and viewport frames; the worktree confirmation; `links.open` of a file or SideCar; floating panels; `.Server` change signals.
- `ui.field` is one line whatever its `rows`: the theme has no text area yet.
- `ui.virtualList` draws its first 1,000 rows and ignores `onVisibleRows` and `scrollToIndex`: the visible range has to come back from the scene.
- `ui.rich` draws its runs in one style; `cn.richtext` could do better.
- `ui.viewport` hears the left button only, without modifier keys: `ui.DragEvent` carries neither.
- Not drawn: percentages (they fill), `wrap`, `aspect` outside a viewport, `outline`, `scrollX`, `stickBottom`, `maxLines`, `fadeOut`, `onHover`, `onScroll`, `role`, `help`, `cursor`.
- TypeScript that is not erasable (`enum`, `namespace`) runs instead of being refused: sucrase compiles it.
- A tree deeper than about 60 elements is refused: `std.json` stops at 128 levels and `decode` takes no other limit.
- The preview tool draws once: it does not reload a saved file, nor read `images`.
- Run on Windows only.