# Looks

What differs to the eye between CodeNomad in Rust and in Blood: same server, data, window size (1280x800) and palette (Mist). Judged by use, not by resemblance. "-": `ui.kit` has nothing for it. The pairs of pictures: `R:\cn-blood\compare\2027-01-01\index.html`.

## Faults

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| Stop button | Deep red, bright red while running | Salmon, pale then bright | Danger colour of the theme | Fix | Its red is a choice already made |
| Title of the conversation | Always in the header | Only when the window is narrow | - | Fix | With the sidebar closed nothing says where you are |
| Diff in a tool card, frame | One border | Two borders one inside the other, "DIFF" then "Diff" on two rows | One thin border | Fix | Doubled lines and a doubled title |
| Diff in a tool card, split button | Icon of two columns | The same fork icon as "Fork" just above | - | Fix | Two actions, one icon |
| Scroll bar of the conversation | Thin bar on the right | None | No scroll bar | Fix | No idea of the length nor of the place |
| "To the end" button | Round arrows, up and down | A heavy triangle over the text, down only | - | Fix | Hides words and weighs more than the text |
| Selected tab of the right panel | Joins its panel, no line under it | The line runs under it, same colour as the others | 2 px accent line under it | Fix | Hard to see which one is open |
| Rows of Missions | Arrow and flag at the left | 34 px empty at the left | - | Fix | An empty column where something seems missing |
| Tool times | Use the free width | A gap after "1s", for buttons not shown | - | Fix | Space lost for nothing visible |
| Header above a Git diff | One row: path, four icons | Two rows of worded buttons, out of line | Icon buttons of 26 px | Fix | Takes the height of two lines of code |
| Missing entries | Edit menu, worktree in the composer, Fonts | None of them | - | Fix | Actions lost, not a matter of taste |

## Choices

`*`: worth asking Pascal.

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| * Buttons of a message | Shown under the mouse | Always shown | - | Blood's default | Found at once, and usable by touch |
| * Height of the composer | 58 px | 105 px, empty | - | Match Rust | Two lines of conversation lost while nothing is typed |
| * Place of Git | Inside Files: Workspace, Changes, Commits | Its own tab | - | Blood's default | One click less |
| * Sections of Status | Open at first | Folded at first | - | Match Rust | A status is there to be seen, not opened |
| * State of a mission | Colour of a flag | "Completed - just now" in words | - | Blood's default | Nothing to learn by heart |
| * Tools of the conversation | Behind "..." when space is short | Four icons in view | - | Blood's default | One click less; the title needs its place back |
| Diff in a narrow column | Two columns | One column under 640 px | - | Blood's default | Two columns break the lines at this width |
| Title colour in a Markdown diff | Coloured | Plain | - | Match Rust | Same file, same colours as elsewhere |
| Author line | Icon, "Build - trial" | "Build trial/trial" | - | Match Rust | The provider's name is noise here |
| Lines between selectors | Yes | No | - | Blood's default | The arrows separate them already |
| Commit button | Inside the field | Under it | - | Blood's default | Leaves the whole width to the message |
| Buttons of a changed file | Under the mouse; the eye opens the diff | Always shown; a click opens the diff | - | Blood's default | Faster |
| Rows of Files | 30 px, with the project's name first | 24 px, without it | Rows of 28 px | Blood's default | More files in view; the tab already names the project |
| Drawing of text | Grey edges | Coloured edges (ClearType) | Same: it is what `ui` draws | Blood's default | Sharper on an ordinary screen |
