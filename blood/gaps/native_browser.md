# Native browser (server side)

Holds, window channels, diagnostics, tab actions, the attachment task and `codenomad.preview` are ported.

- No window is admitted until the auth gate fills `ex.caller`: every holds route answers 403.
- Nothing provides `cn.server.native_browser.Host` (OpenCode connection, workspace ownership, last tab, window questions), so `areas.blood` does not run `native_browser.serve` and `Holds.control` receives no events.
- `codenomad.preview` (`definition`, `call_preview`) is not listed or called by the `codenomad` tool server.
- A command refused for want of an owning project is not logged with its reason.
- Waits for a window poll every 10 ms: std has no condition variable that releases a lock.
