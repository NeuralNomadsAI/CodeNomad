# Looks

What differs to the eye between CodeNomad in Rust and in Blood: same server, data, window size (1280x800) and palette (Mist). Judged by use, not by resemblance. "-": `ui.kit` has nothing for it. The pairs of pictures: `R:\cn-blood\compare\2027-01-01\index.html`.

## Faults

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| Settings window | One bar in the application's colours, with its own buttons | The black Windows bar "Settings", then a second bar "Settings" | No window bar | Fix | The title twice; the black bar ignores the theme |
| Direct window | Windows bar, then the filters and the call button on one row | Windows bar "Direct", a second bar "Direct" with a second X, then the filters | No window bar | Fix | Title and close button doubled, 50 px lost in a small window |
| Edges between the three panels | One line of 1 px | A line with a dark band of 2 px on each side, 5 px in all | Divider of 1 px | Fix | Reads as a doubled line; the handle can stay wide and unseen |
| "Customize right panel" | One button, left of the tabs | One in the panel header, the same icon again 50 px lower in Status | - | Fix | Same icon, two different lists |
| Permissions in Status | The chosen mode is filled | The chosen mode is greyed like a button that cannot be used | Plate under the chosen segment | Fix | The current choice looks unavailable |
| Rename dialog, keyboard | The name is selected, typing replaces it | Nothing has the keyboard: letters typed on opening are lost | - | Fix | One more click at each rename |
| Shortcut names on a French keyboard | Ctrl+^ and Ctrl+$ | Ctrl+[ and Ctrl+], also in the palette | - | Fix | Names keys that are not there |
| Language before sign-in | The language of Windows | English always | - | Fix | First screen in a foreign language for most people |
| Stop button | Deep red, bright red while running | Salmon, pale then bright | Danger colour of the theme | Fix | Its red is a choice already made |
| Request from another conversation | Coloured strip, name of the conversation, state | "Permission required - Other conversation" in a plain button | - | Fix | Does not say which conversation waits |
| Title of a permission request | Strip with a shield and the conversation's name | A bordered button beside nothing | - | Fix | A title that looks like an action to press |
| Title of the conversation | Always in the header | Only when the window is narrow | - | Fix | With the sidebar closed nothing says where you are |
| Model menu | Above its button | At the far left of the bar, above the agent | - | Fix | The eye and the mouse have to travel |
| "/" menu | Whole rows | The last row is cut in two | - | Fix | Looks broken; stop at a whole row |
| Diff in a tool card, frame | One border | Two borders one inside the other, "DIFF" then "Diff" on two rows | One thin border | Fix | Doubled lines and a doubled title |
| Diff in a tool card, split button | Icon of two columns | The same fork icon as "Fork" just above | - | Fix | Two actions, one icon |
| Hidden lines in a diff | "7 lines" with a button that shows them | "... 7", nothing to press | - | Fix | A bare number explains nothing |
| Scroll bar of the conversation | Thin bar on the right | None | No scroll bar | Fix | No idea of the length nor of the place |
| "To the end" button | Round arrows, up and down | A heavy triangle over the text, down only | - | Fix | Hides words and weighs more than the text |
| Files with changes | docs/guide.md, src/cache.rs | guide.md, cache.rs | - | Fix | Two files of the same name cannot be told apart |
| "Stage file" | Names the file | Does not | - | Fix | You do not know what it will stage |
| Selected tab of the right panel | Joins its panel, no line under it | The line runs under it, same colour as the others | 2 px accent line under it | Fix | Hard to see which one is open |
| Rows of Browse | Aligned | "Browse for a folder" and "SideCars" 4 px left of "This computer", and smaller | - | Fix | Misaligned |
| Rows of Missions | Arrow and flag at the left | 34 px empty at the left | - | Fix | An empty column where something seems missing |
| Memory in Settings | One row with its switch | Title "Memory", a sentence, then "Memory" again | - | Fix | Name doubled |
| Active account, when there is none | Empty selector and a + | A lone dash at the far right | - | Fix | Reads as a stray mark |
| Folding groups in Settings | Same look on every page | Boxes on Chat, lines on Providers | - | Fix | One thing, two looks in the same window |
| Long session titles and tool times | Use the free width | Cut early, and a gap after "1s", for buttons not shown | - | Fix | Space lost for nothing visible |
| Header above a Git diff | One row: path, four icons | Two rows of worded buttons, out of line | Icon buttons of 26 px | Fix | Takes the height of two lines of code |
| Missing entries | Reload session, Edit menu, worktree in the composer, Fonts | None of them | - | Fix | Actions lost, not a matter of taste |

## Choices

`*`: worth asking Pascal.

| Where | Rust | Blood | `ui.kit` alone | Advice | Why |
| --- | --- | --- | --- | --- | --- |
| * Top of the window: the "two bars" Pascal noticed | The menu and the project tabs on two bars, 82 px | The menu and the project tabs share one bar of 43 px | - | Blood's default | Two more lines of conversation; his answer decides |
| * List of sessions | A line under each, border on the selected one | No lines, fill on the selected one, 36 px | - | Blood's default | Calmer, and the selection is enough |
| * Buttons of a message | Shown under the mouse | Always shown | - | Blood's default | Found at once, and usable by touch |
| * Height of the composer | 58 px | 105 px, empty | - | Match Rust | Two lines of conversation lost while nothing is typed |
| * Place of Git | Inside Files: Workspace, Changes, Commits | Its own tab | - | Blood's default | One click less |
| * Sections of Status | Open at first | Folded at first | - | Match Rust | A status is there to be seen, not opened |
| * State of a mission | Colour of a flag | "Completed - just now" in words | - | Blood's default | Nothing to learn by heart |
| * Tools of the conversation | Behind "..." when space is short | Four icons in view | - | Blood's default | One click less; the title needs its place back |
| * Chosen segment (Auto, Changes) | Slightly lighter | Filled with the accent | Neutral sliding plate | Match Rust | The accent should mean "do this", not "you are here" |
| * Corners | Square | Square | 6 px, 8 px for dialogs | Blood's default | Softer and everywhere at once, but a change of character |
| Main button of a dialog | Accent | Like Cancel | Accent | Match Rust | Shows what Enter does; kit does it too |
| Dialog header | Title bar, X and a sentence | Title only | Title of 16 pt | Blood's default | Cancel and Escape are enough |
| Start screen, rows | Icons, and a dot on open projects | Text only | - | Match Rust | The dot is useful, icons help to scan |
| Start screen, links and version | Under the logo; version at the bottom | Links at the bottom, no version | - | Blood's default | The projects come first; the version is in Info |
| Add a server | Field in Browse | Absent | - | Match Rust | Otherwise it takes a trip to Settings |
| New tab | A tab named "New tab" | The + lights up | - | Blood's default | Short and clear |
| State labels | "IDLE", dot and border | "Idle", tinted | Tint without border | Blood's default | Easier to read |
| Colour of "Needs permission" | Red with a shield | Yellow | - | Match Rust | It blocks the work, and the tab's shield is already red |
| Connection | Dot and "Connected" | Dot alone | - | Blood's default | A word is only needed when it fails |
| Diff in a narrow column | Two columns | One column under 640 px | - | Blood's default | Two columns break the lines at this width |
| Title colour in a Markdown diff | Coloured | Plain | - | Match Rust | Same file, same colours as elsewhere |
| Author line | Icon, "Build - trial" | "Build trial/trial" | - | Match Rust | The provider's name is noise here |
| Lines between selectors | Yes | No | - | Blood's default | The arrows separate them already |
| Commit button | Inside the field | Under it | - | Blood's default | Leaves the whole width to the message |
| Buttons of a changed file | Under the mouse; the eye opens the diff | Always shown; a click opens the diff | - | Blood's default | Faster |
| Rows of Files | 30 px, with the project's name first | 24 px, without it | Rows of 28 px | Blood's default | More files in view; the tab already names the project |
| Spacing in Settings | Airy, lines everywhere | Tight, lines between groups | - | Blood's default | More options in view, groups easier to see |
| Explanations in Settings | Behind an i | Sometimes in words, sometimes behind an i | - | Match Rust | One rule; the i keeps the page short |
| Command palette | 52 px rows | 28 to 44 px rows | Rows of 28 px | Blood's default | Twice as many commands in view |
| Drawing of text | Grey edges | Coloured edges (ClearType) | Same: it is what `ui` draws | Blood's default | Sharper on an ordinary screen |
