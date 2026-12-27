# AGENT NOTES

These rules apply everywhere. Read the rest only when you need it:

- **Before changing code:** find its area in `dev-docs/AREAS.md` and read that area's document. Its rules bind like this file.
- **Before changing a user or agent action:** compare the outcome on Windows, macOS, Linux, Android, iOS and Web (`dev-docs/QUALITY.md#platform-parity`).
- **Before changing what users see:** `dev-docs/UI_RULES.md`.
- **Before changing documentation, or this file:** `dev-docs/QUALITY.md#what-belongs-in-a-guide`.
- **Before committing, opening a pull request or cleaning up after a merge:** `CONTRIBUTING.md`, steps 3 to 5.

## Never

- Never add or tighten a security limit (refusal, closed route or list, local-only feature, confirmation, throttle) before Pascal has approved it. Ask him first with the concrete abuse: who, how, and what they would gain that they cannot already do. A device paired over HTTPS has the rights of the host's own application.
- Never block an OpenCode version or feature because it is untested. A restriction needs a failing test or a breaking change in a contract CodeNomad consumes (`dev-docs/OPENCODE_COMPATIBILITY.md`).
- Never stop a process tree with `taskkill /T` or a walk over parent process IDs alone: an orphan keeps its dead parent's ID, which Windows reuses. Use a Job Object or process group created with the process (`crates/codenomad-host-process`), or in Node fixtures `stopFixtureChild`/`processTreeRows` (`scripts/native-fixture-guards.mjs`), which admit a child only when it started no earlier than its parent.
- Never configure a fixed CDP port or a manual WebView2 profile: native automation starts by itself.
- Never delete a branch created by others or by automation without asking.

## Always

- Write the shortest code that does the whole job. Reuse what exists, keep modules narrow, and keep platform integrations (HTTP/SSE, IPC, native APIs) in thin adapters. For a long file, see `dev-docs/QUALITY.md#file-length`.
- Modify existing files with the `edit` tool; use `write` only to create new files.
- Keep user-visible text terse and add it to every app locale. A change users can see updates `docs/help/` in the same pull request.
- Documentation describes the current state only, without history.
- Check a change with the tools that do not compile (`dev-docs/QUALITY.md#check-a-change-without-compiling`). Subagents do not compile, and nobody runs the Rust tests locally to validate a pull request: CI does it on `dev`. The person who merges compiles the ready pull requests once, together, when a change could fail to compile. Any other build needs a reason: reproduce a bug, measure a cost or try the application.
- Commit messages: a concise conventional subject, then why the change exists, what users see, the approach, edge cases and how it was verified.
