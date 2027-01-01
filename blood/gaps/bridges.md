# Telegram, Slack and Discord bridges

- Not plugged in: routes and workers need a `cn.server.direct.Direct` and a `direct.Host` in `App`, which only tests provide. To plug: send `/api/<name>/*` to `bridge.handle` with the bridge's `Messages` and `Setup` layers (JSON content type, `Cache-Control: no-store`), push each `run` with the server's stop flag as a background task (it revokes permissions when the flag is set), answer `caller_live` with `bridge.caller_live` (an unpair mid-delivery then stops before the prompt), and have `Host.mirror` call `bridge.mirror` for each bridge (Rust queued up to 256).
- The bridges' vault in production is `cn.server.direct.SystemVault(data)`.
- A Slack or Discord connection attempt under way ends (15 s at most) before a new configuration or a stop is seen.
- A route's request under way is not cancelled when the caller's session ends.
