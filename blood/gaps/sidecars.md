# SideCars: what is missing

- `POST`, `PATCH`, `DELETE /api/sidecars` are not routed (`edit_list` is ported): needs a fenced commit of the `server` section from the settings area.
- Status is probed on each list read; no periodic probe or `sidecar.updated` event is published.
- HTTPS SideCars and WebSocket upgrades answer 502, for the reasons in `previews.md`.
- The relay excludes only the loopback port until the HTTPS listeners exist.
