# Gaps: OpenCode connection and events

- Browser control does not observe OpenCode's events yet: it takes a line in `heard` of `server/areas.blood`.
- The event stream is read uncompressed: OpenCode offers gzip, which costs both sides more than it saves on loopback.
- Starting at login from an AppImage (`appimage_stage.rs`, `appimage_units.rs`) is not ported: the program must first be copied out of the image, whose mount changes at each start. Login start answers `unavailable` there.
- The positional OpenCode command of Rust's command line is not ported: `--opencode` replaces it.
- A refused request carries this server's error body, not Fastify's `statusCode`/`code` shape, and a 415 does not drain the body first.
- Relay: deleting a conversation does not wait for a cleanup under way (`sessions/cleanup.rs`), media are passed on whole (`x-codenomad-media: deferred` is ignored), and Forms without a conversation are not listed across folders.
- Relay: the running conversations are read once and checked again, without the watcher that pushes their changes.
- `tool_link.shown` waits for the history reads, which open a conversation.
