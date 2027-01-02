# Desktop automation: what is missing

- `act` cannot restart the application (`developer/restart.rs`): neither the server nor the window has it.
- `/api/opencode-plugin/automation` is not served, so the server does not register itself in `automation-bridges/` (`publish` is ported). The tools reach windows through this server's own channel only.
- The desktop updater's request over the channel (`desktop.update`) is not sent (gaps/server-core.md).
