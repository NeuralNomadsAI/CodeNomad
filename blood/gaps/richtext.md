# Gaps: richtext

Missing from `ui`:

- No read-only selectable text over several blocks (anomalyco/blood issue 11715) and no growing input of several lines (issue 13404): `Doc` and `Input` do both, and measure text themselves because `View.measure_text` keeps 1,024 entries only.
- `paint_text` adds nothing for screen readers: each block describes the text in view, without saying that it is a heading, a list or a table.
- No italic face: `Faces.em` takes whichever the caller chooses.
- An input method underlines all the text being composed: the clause it is working on is not told apart.

Not ported:

- Pictures inside Markdown show their description as a link. `Block` would need the size and the `ui.ImageId` from the caller.
- `<details>` and HTML tables stay as written.
- Bare file paths and addresses inside code are not turned into links (`markdown/bare_paths`): `Block.links` takes them, the search for them and the check that the file exists are not here.
- Highlighting what a search found (`markdown/search`).
- Languages `syntax` does not know (Go, Java, C#, Ruby, PHP, HTML, CSS, Lua...) are not coloured. `tree_sitter` would bring them with a C library.
- Formulas are drawn with the system's fonts: tall roots and brackets do not stretch, and `\cancel` draws no line.
- Unfolding the unchanged lines of a diff, and commenting on its lines.
- Editing a file: `Input` takes `Role.Code`, without line numbers or colours.
- A Mermaid drawing appears when its block is complete, not line by line, and its boxes are measured without the window's fonts.
- A wide formula on its own line does not scroll sideways.

Run on Windows only.

Seen in the application (`tools/journey.ps1`, picture `answered`):

- A fenced code block's first line is hidden under its language header: a four-line ```rust``` block shows three, with
  `fn main() {` behind the header, and the panel is one line short.
