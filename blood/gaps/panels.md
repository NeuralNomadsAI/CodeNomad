# Gaps: panels

- `links.open` of an address: on Linux and macOS, a failure of the opener later than 0.2 s is answered `opened`.
- Not drawn, and used by no panel of the catalogue: `scrollX`, `fadeOut`, `help`, `cursor`, and the styles of the runs of `ui.rich` (one style for all; `cn.richtext` could do better).
- A tree deeper than about 60 elements is refused: `std.json` stops at 128 levels and `decode` takes no other limit. The catalogue's panels stay far under it.
- The preview tool draws once: it does not reload a saved file, nor read `images`.
- Run on Windows only.
- Any second window, Settings too, costs 1 to 4 % of a core at rest (about 0.5 % for one window), and a detached panel about 60 MB. The cause is in Blood: `ui.app.compute_wait_ms` shortens the wait to `ACTIVE_WAIT_MS` as soon as two windows are open.
