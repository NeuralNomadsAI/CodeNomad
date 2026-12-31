# Gaps: panels

- TypeScript that is not erasable (`enum`, `namespace`) runs instead of being refused: sucrase compiles it. Harmless, more lenient than Rust.
- A tree deeper than about 60 elements is refused: `std.json` stops at 128 levels and `decode` takes no other limit.