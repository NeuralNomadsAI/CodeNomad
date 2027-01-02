# Gaps: preview

- Tried in a real window on Windows only; macOS and Linux (WebKit) page actions are untested.
- `cn.app.panels.tabs` is no longer drawn: the right panel draws the extension tabs itself to order and hide them (`app/right_tabs.blood`).
- Extension tabs are reordered from Customize only, not dragged.
- At 1280×800 a link opened from the conversation shows the preview twice (over the conversation and in the right panel), and closing both leaves an empty pane with an X in the right panel.
