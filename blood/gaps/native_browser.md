# Native browser (server side)

Holds, window channels, diagnostics, tab actions, the attachment task and `codenomad.preview` are ported.

- A command refused for want of an owning project is not logged with its reason.
- Waits for a window poll every 10 ms: std has no condition variable that releases a lock.
