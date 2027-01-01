# OpenCode integrations: what is missing

- The routes are type-checked but have no end-to-end test: the catalog fetch and host attachment are tested against stand-ins, the status read and install are not.
- `plugin-sources` still receives no catalog: `plugin_controls/served.blood` passes `[]` where `cn.server.integrations.published(app, false).entries` now exists.
- A write checks the OpenCode in use and the Location, not a principal revoked during the request.
