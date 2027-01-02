# Looks

What differs to the eye between CodeNomad in Rust and in Blood: same server, data, window size (1280x800) and palette (Mist). Judged by use, not by resemblance. "-": `ui.kit` has nothing for it. The pairs of pictures: `R:\cn-blood\compare\2027-01-01\index.html`.

## Faults

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| Scroll bar of the conversation | Thin bar on the right | None | No scroll bar | Fix | No idea of the length nor of the place |
| "To the end" button | Round arrows, up and down | A heavy triangle over the text, down only | - | Fix | Hides words and weighs more than the text |
| Selected tab of the right panel | Joins its panel, no line under it | The line runs under it, same colour as the others | 2 px accent line under it | Fix | Hard to see which one is open |
| Rows of Missions | Arrow and flag at the left | 34 px empty at the left | - | Fix | An empty column where something seems missing |
| Missing entries | Edit menu, worktree in the composer, Fonts | None of them | - | Fix | Actions lost, not a matter of taste |

## Choices

`*`: worth asking Pascal.

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| * Buttons of a message | Shown under the mouse | Always shown | - | Blood's default | Found at once, and usable by touch |
| * Sections of Status | Open at first | Folded at first | - | Match Rust | A status is there to be seen, not opened |
| * State of a mission | Colour of a flag | "Completed - just now" in words | - | Blood's default | Nothing to learn by heart |
| Author line | Icon, "Build - trial" | "Build trial/trial" | - | Match Rust | The provider's name is noise here |
| Drawing of text | Grey edges | Coloured edges (ClearType) | Same: it is what `ui` draws | Blood's default | Sharper on an ordinary screen |
