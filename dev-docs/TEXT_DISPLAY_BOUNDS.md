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
limit, even short code blocks render without highlighting. For a long reply,
check [when the render clock advances](STREAMING.md#a-long-reply-appears-in-bursts)
and whether the visible prefix changed. Long streaming reasoning can use
the same 100 ms clock. In the [reasoning tests](../packages/rune-app/src/chat/reasoning/tests/live_streaming.rs),
opening a collapsed block exposes `Body latest fragment`. In an expanded
block, reveal the clipped text, then append `WAITING-TAIL`. It appears
after the clock advances. The end event supplies `Settled final reasoning`.

Diff panes use the bounded text fallback when the
patch is over 10,000 units; multi-file patch panes share a 10,000-unit initial
budget (`packages/rune-app/src/chat/tool_diff/view.rs`,
`packages/rune-app/src/chat/tools/apply_patch.rs`).

## Reveal state and rendering

- `packages/rune-app/src/chat/transcript.rs` initially shows at most 1,000
  parts per message, using the first and last 500 around the omission. Each
  reveal adds up to 1,000 parts at the gap, scrolling to the revealed parts
  and focusing them for keyboard activation. The gap splits technical groups
  (`packages/rune-app/src/chat/tool_groups.rs`). This initial shape matches
  the server's structural outline.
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
(`crates/codenomad-client/src/files/images/admission.rs`).

## The Shell card shows only the command

If the command itself is missing, [trace the input and call events](STREAMING.md#the-tool-card-or-command-appears-late).
For missing output, start with an expanded `bash` or `shell` call in the main transcript.
The [renderer](../packages/rune-app/src/chat/tools/render/body.rs) uses
live text for the agent's top-level cards. Nested calls and
[composer `!` commands](PROMPT_DELIVERY.md#did-the-shell-command-run)
use their own output.

In the [live output tests](../packages/rune-app/src/chat/tools/live_shell/tests.rs),
the `$ cargo test` card receives `metadata.shellID = sh_42`. Its first
live line is visible while the tool's `output` is empty and `metadata.output`
is absent. The display keeps the text separately.

1. **Check the cursor.** [`LiveShells::poll`](../packages/rune-app/src/chat/tools/live_shell.rs)
   reads `sh_42` in `/repo` from cursor `0`. If the first read is missing,
   check `can_poll`: the [conversation must be shown](../packages/rune-app/src/timeline/lifecycle.rs),
   with live history attached, the stream online and the phase Ready or
   Streaming. Check the session directory and shell ID on the running call.
   The first reply supplies `LIVE_STEP_ONE` and cursor `14`. The next
   request uses `14`. Both lines appear after `LIVE_STEP_TWO` arrives.
2. **Check the handoff.** `session.tool.success` stops reads. In this
   test the final text is still pending, so both live lines remain.
   Check the [history decoder](../crates/codenomad-client/src/content/decode.rs):
   it joins text items in `state.content` into `Tool.output`. When that
   field includes `FINAL_DONE` along with both lines, [`output_with_live`](../packages/rune-app/src/chat/tools/shell.rs)
   prefers the native output. Expect the count of `LIVE_STEP_ONE` to stay
   unchanged and `reconcile_authoritative` to release the live buffer.
3. **If requests stop early**, compare `$ sleep 30`. Collapsing the card
   stops reads. Reopening it resumes at cursor `11`. A `404` then marks
   that entry unavailable. The command and retained `FIRST_LINE` remain
   available to the renderer. Compare the
   [retry policy](CACHE_REFRESH_CONVENTIONS.md#implementations-and-limits)
   for transient failures.

### Which part of a long command is visible?

In `output_over_the_display_limit_keeps_the_newest_line_visible`, the
[fixture](../packages/rune-app/src/chat/tools/live_shell/tests.rs) inserts
460 lines followed by `LATE_MARK` into the live buffer. Check the
accessibility tree for both `$ cargo test` and `LATE_MARK`.

- **Retention.** The display keeps up to 256 KiB from the tail per card
  across at most eight cards. The [client](../crates/codenomad-client/src/background_shells.rs)
  trims on UTF-8 and ANSI escape boundaries. [Copy](../packages/rune-app/src/chat/tools/clipboard.rs)
  uses the retained live text when native output is empty.
- **Text.** [`LiveShells::tail`](../packages/rune-app/src/chat/tools/live_shell.rs)
  reserves room for the command and separator in the [tool budget](#bounds).
  It uses the remainder as a byte cap on the newest live text. After a
  cut, it skips through the first newline if nonblank text follows.
  [Search](../packages/rune-app/src/chat/document.rs) can raise the budget.
  Final native output goes through the ordinary [text window](../packages/rune-app/src/chat/document/text_window.rs).
- **Scrolling.** The [output section](../packages/rune-app/src/chat/tools/render/output_section.rs)
  asks the pane to follow the bottom of the rendered text while the
  command runs unless the card is the active search hit. Scrolling up lets
  the reader stay put. [`shell_output_pane`](../crates/rune-theme-codenomad/src/tool_card.rs)
  clamps 45% of the window height between the ordinary tool and file edit
  limits (`tool_lines(15)` and `tool_lines(30)`). The number of visible
  lines depends on the text style.

## Agent conventions

- Apply the budget at the display boundary. Preserve part identity across
  reveals so search and timeline jumps can land on the rendered block.
- Keep projection and viewport bounds separate from native content and
  mutation authority.
