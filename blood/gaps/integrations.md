# OpenCode integrations: what is missing

- No route is served. Validators, recognition, the catalog view, the install spec and the attachment rules are ported; the integration catalog, the plugin inventory (`plugin_controls`) and the OpenCode connection they read are not.
- With them: the RPC calls and their deadlines, the Location and daemon re-checks around each call, the per-session attach/detach queue and reading `/proc/version` for WSL.
