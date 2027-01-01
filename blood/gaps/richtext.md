# Gaps: richtext

Missing from `ui`:

- No read-only selectable text over several blocks (anomalyco/blood issue 11715) and no growing input of several lines (issue 13404): `Doc` and `Input` do both, and measure text themselves because `View.measure_text` keeps 1,024 entries only.
- `paint_text` adds nothing for screen readers: each block describes the text in view, without saying that it is a heading, a list or a table.
- No italic face: `cn.app.rich.load` gives each window the system's. Strong italic has no weight of its own, and on Linux the name is untested.
- An input method underlines all the text being composed: the clause it is working on is not told apart.

Not ported:

- A picture shows when it is alone in its paragraph and is a file of the project. The Rust application also finds it among the pictures a tool returned.
- `<details>` is always open. HTML tables with merged cells, or rows of different lengths, stay as written.
- A search marks its words in the text of messages, not in tool cards.
- Selected lines of a diff go to the message as their place; the diff inside a tool card does not unfold, as the patch is all there is of the file.
- Languages `syntax` does not know (Go, Java, C#, Ruby, PHP, HTML, CSS, Lua...) are not coloured. `tree_sitter` would bring them with a C library.
- Letters of formulas are drawn with the system's fonts, and `\cancel` draws no line.
- Editing a file: `Input` takes `Role.Code`, without line numbers or colours.
- A Mermaid drawing appears when its block is complete, not line by line, and its boxes are measured without the window's fonts.
- A wide formula on its own line does not scroll sideways.

Run on Windows only.
