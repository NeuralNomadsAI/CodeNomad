# Looks

What differs to the eye between CodeNomad in Rust and in Blood: same server, data, window size (1280x800) and palette (Mist). Judged by use, not by resemblance. "-": `ui.kit` has nothing for it. The pairs of pictures: `R:\cn-blood\compare\2027-01-01\index.html`.

## Faults

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| Tokens and permission mode of Status | Chips, with a line of totals; two wide buttons | One line per count, no totals; two small buttons | - | Match Rust | The totals are missing |
| Missing entries | Edit menu, worktree in the composer, Fonts | None of them | - | Fix | Actions lost, not a matter of taste |

## Choices

`*`: worth asking Pascal.

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| Drawing of text | Grey edges | Coloured edges (ClearType) | Same: it is what `ui` draws | Blood's default | Sharper on an ordinary screen |
