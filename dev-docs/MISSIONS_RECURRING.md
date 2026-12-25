# Mission schedules

The rules of a Mission's calendar live in the server's record. The [engine](MISSIONS_ENGINE.md#the-calendar) says when they launch and what a launch does.

## Rules
- Kinds: `mission` launches with the opening of the Mission; `prompt` adds its own text to say what that launch is about.
- Triggers: `cron` (five fields, or six with a fixed second), `every` (`"5 minutes"`) and `at` (an instant with its offset, a wall-clock time, or `"in 10 minutes"`), each with an optional `tz`, UTC by default. A single launch already past is refused.
- Conditions (`git/signals.rs`) launch only after a change: `files-changed` (relative paths, 4 MiB), `branch-commits`, `remote-branch-commits`, `repository-activity` and `github-*`, read through the forge APIs (four pages at most).

## Editing from the application
- The shared Mission form reads the full title, parent and editable launch policy from the detail revision. A single conditional update saves the playbook, profiles, text, parent and scheduling.
- An omitted launch keeps the rules; an explicit `null` converts the Mission to manual operation. Between passes `scheduleEnabled` selects `idle` or `paused`.
- Deleting a paused calendar between passes sends `schedules: []` with `scheduleEnabled: false`, which keeps the Mission suspended until Stop at the returned revision.
