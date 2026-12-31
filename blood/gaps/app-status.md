# Status, notifications and session tools: not ported

- Server events: nothing sends `Event.Server` to the application yet, so sections refresh on reconnect and session change only, and OpenCode toasts don't show.
- Notifications: no system notification or app-icon badge (`cn.host` has no call wired), no "needs input" or "session done" notices (they need the conversation observer), no update or direct-message notices, no pause on hover.
- Cleanup: nothing sends `status.cleanup` `.Open` (command palette) or `.Auto` (session creation), and the composer doesn't fill `Project.unsent`.
- Session actions: no favorite, reload, restore or bulk delete (`sidebar`); drafts of a deleted conversation aren't erased.
- Status: no section reordering or hiding; no integrations; no MCP sign-in; no plugin sources or updates; no token or context-step chart; no usage console or budgets; shell output is polled.
- Context usage: the header's meter doesn't open it; it is a Status section.
- Temporary workspaces: not ported.
