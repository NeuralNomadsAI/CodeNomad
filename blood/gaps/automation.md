# Desktop automation: what is missing

- `inspect`, `act` and `screenshot` are not served. Command validation, window pins and selections, result formatting and tool definitions are ported; the native host channel (`developer/channel*.rs`, `windows.rs`, `restart.rs`), the session ownership checks and the bridge requests that join them are not.
- The server does not register itself in `automation-bridges/` (`publish` is ported) until it serves the bridge path, and `alone`/`older_runs` have no caller yet.
