# Telegram, Slack and Discord bridges

- Not plugged in: routes and workers need a `cn.server.direct.Direct` and a `direct.Host` in `App`, which nobody provides yet. To plug: send `/api/<name>/*` to `bridge.handle` with the bridge's `Messages` and `Setup` layers (JSON content type, `Cache-Control: no-store`), push each `run` as a background task, call `bridge.stop` when the server starts stopping (so a delivery under way is revoked), answer `caller_live`, and have `Host.mirror` call `bridge.mirror` for each bridge (Rust queued up to 256).
- The bridges' vault in production is `cn.server.direct.SystemVault(data)`.
- The Slack and Discord socket loops have no test against a server (Discord's protocol and Slack's envelopes are tested without one).
- Slack and Discord handle events on the socket's task: a slow delivery delays reading (Rust queued them).
- A configuration change is seen by Telegram when the current long poll ends (up to 25 s), and a request under way is not cancelled when the caller's session ends.
