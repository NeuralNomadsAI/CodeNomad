# Native browser (server side)

Holds, window channels, diagnostics, tab actions, the attachment task and `codenomad.preview` are ported.

- The application windows' channel (automation area) is not ported, so no window is asked: a tab no window holds is not listed, and it cannot be opened through `codenomad.preview`.
- `codenomad.preview` (`definition`, `call_preview`) is not listed or called by the `codenomad` tool server.
- A command refused for want of an owning project is not logged with its reason.
- Waits for a window poll every 10 ms: std has no condition variable that releases a lock.
