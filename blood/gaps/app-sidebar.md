# Session list

Compared with the Rust application and `docs/screenshots/newSession.png`, which is older: the worktree, agent, model and reasoning pickers moved to the composer, and a session's buttons to its menu.

- A state (finished, interrupted) is cleared from the menu, not by pressing it, and no button clears them all.
- A favorite is added from the menu only, not with a star on the row.
- The search reads the sessions already listed by the application, titles and IDs: it does not ask the server for older ones.
- Two checkouts whose folders have the same name read the same in the worktree filter.
- No drag of a session, and no reload in its menu.
