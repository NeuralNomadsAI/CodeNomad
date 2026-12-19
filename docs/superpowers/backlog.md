# Deferred minors backlog

One line per item with its source and date; items stay here until fixed or
explicitly dropped.

- Missions reader link gestures: `packages/rune-app/src/missions/reader/sections.rs` render_page dispatches every rendered-page link as `open_external`, with no Ctrl/middle/Shift semantics, unlike the files reader (`packages/rune-app/src/files/links.rs`) and the transcript (`packages/rune-app/src/chat/links.rs`); for consistent behavior, follow the `files/links.rs` dispatch pattern. Source: fix-markdown-viewer-links routine review observation 3, 2026-12-20.
