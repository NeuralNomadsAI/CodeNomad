# Text display bounds

Rune renders bounded windows of text and message parts. Keep the underlying
content available to copy, search and navigation within their own read budgets.

## Bounds

`packages/rune-app/src/chat/document.rs` owns the UTF-16 text windows:

| Block | Initial bound |
| --- | ---: |
| Prose Markdown | 50,000 units |
| Tool text and reasoning | 10,000 units |
| Subagent prompt and report panes | 20,000 units |

A clipped window ends at a line break in its last tenth when possible and
always cuts on a UTF-8 character boundary. A reveal adds a 250,000-unit budget;
the control gives the actual added count or **Show all** for the last step. A
single source is borrowed; a multipart source joins only the visible prefix.
The status may also count content beyond the retained source.

Oversized structured tool output shows **Content too large to display.**
Structured input uses byte-bounded pretty JSON formatting and shows the
same message when it exceeds the ordinary pane's 10,000-byte budget. Search
can match against a larger bounded prefix
(`packages/rune-app/src/chat/tools/render/output_section.rs`,
`packages/rune-app/src/chat/tools/render/body.rs`,
`packages/rune-app/src/chat/tools/format.rs`).

Code highlighting uses the entire visible Markdown window's UTF-16 length:
up to 100,000 units when settled and 10,000 while streaming. Beyond that
limit, even short code blocks render without highlighting. Larger streaming
Markdown and reasoning renders use the 200 ms render clock in
`packages/rune-app/src/chat/actions.rs`; completion renders
with the settled budget. Diff panes use the bounded text fallback when the
patch is over 10,000 units; multi-file patch panes share a 10,000-unit initial
budget (`packages/rune-app/src/chat/tool_diff/view.rs`,
`packages/rune-app/src/chat/tools/apply_patch.rs`).

## Reveal state and rendering

- `packages/rune-app/src/chat/transcript.rs` initially shows at most 1,000
  parts per message, using the first and last 500 around the omission. Each
  reveal adds up to 1,000 parts at the gap, scrolling to the revealed parts
  and focusing them for keyboard activation. The gap splits technical groups
  (`packages/rune-app/src/chat/tool_groups.rs`). This initial shape matches
  the plugin's structural outline.
- Text reveals stay with the display key. The reveal keeps the content on
  screen; the final keyboard reveal moves focus to the content. Search landing
  can reveal the target part and grant its text an extra reveal step.
- The nested subagent steps pane starts with the latest 30 steps and reveals
  100 at a time within its 200-step bound. The visible/focused step can hold
  the window open while steps arrive (`packages/rune-app/src/chat/tools/task/steps.rs`).

## Copying a clipped tool error

In the [tool error fixture](../packages/rune-app/src/chat/content_tests.rs),
`END-ERROR` is absent from the accessibility tree. Click the error section's
copy button before revealing more. The clipboard includes `END-ERROR`.

Trace the two consumers of [`error(tool)`](../packages/rune-app/src/chat/tools/format.rs):

- [`render_error`](../packages/rune-app/src/chat/tools/render/chrome.rs)
  passes only the visible prefix to the text widget. Start with search
  inactive and a fresh card to see the initial 10,000-unit limit.
- [Copy](../packages/rune-app/src/chat/tools/clipboard.rs) looks up the tool
  by message and call ID and copies the retained error. If a child tool was
  truncated, the [child reader](../packages/rune-app/src/chat/tools/children/copy/fetch.rs)
  requests history around the row, checks ownership again and looks for the
  same call in that row.

If the reveal button disappears while the hidden count stays positive,
compare the retained length with the reported total. The
[keyboard fixture](../packages/rune-app/src/chat/document/tests.rs) supplies
20,000 retained units out of 100,000. Enter reveals the remaining 10,000
available units and moves focus to the content. The
[text window](../packages/rune-app/src/chat/document/text_window.rs) still
counts 80,000 hidden units, but has exhausted its source.

## Native-content readers

Retained inline image sources share a 256 KiB encoded budget per message
(`crates/codenomad-client/src/content/media.rs`). Passive transcript raster
previews admit up to 5 MiB, 8,192 pixels per side and
8 Mi pixels total. Admission checks dimensions before handing bytes to the
decoder, including native AVIF still headers and Web AVIF sequence dimensions
(`crates/codenomad-client/src/files/images/admission.rs`). Live output buffers
for expanded root running shell/bash cards retain up to 256 KiB from the tail
per card across at most 8 cards, trimming on UTF-8 and ANSI escape boundaries. While
the command runs, the card shows the newest part that fits the tool limit
(`crates/codenomad-client/src/background_shells.rs`,
`packages/rune-app/src/chat/tools/live_shell.rs`).

Tool output scrolls inside its card above 15 lines (30 for file edits). Shell output
shows up to 30 lines within 45% of the window height, never less than 15, and follows
the newest line while the command runs (`shell_output_pane` in
`crates/rune-theme-codenomad/src/tool_card.rs`).

## Agent conventions

- Apply the budget at the display boundary. Preserve part identity across
  reveals so search and timeline jumps can land on the rendered block.
- Keep projection and viewport bounds separate from native content and
  mutation authority.
