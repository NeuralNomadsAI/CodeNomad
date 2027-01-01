# Gaps: panels

- `links.open` of a file or a SideCar answers `unavailable`: the application has no action for either yet.
- `links.open` and `clipboard.writeText` answer `opened` and `copied` before the system has done it: `Act.OpenUrl` and `Act.CopyText` report no failure.
- `ui.rich` draws its runs in one style; `cn.richtext` could do better.
- Not drawn: `scrollX`, `fadeOut`, `help`, `cursor`.
- A tree deeper than about 60 elements is refused: `std.json` stops at 128 levels and `decode` takes no other limit.
- The preview tool draws once: it does not reload a saved file, nor read `images`.
- Run on Windows only.