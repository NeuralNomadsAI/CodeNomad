# Settings: providers, integrations, OpenCode, config files, missions, memory, stats, info

## Pages not drawn yet

- Providers (accounts, sign-in, models, web search, images), Integrations, Missions, Stats: not ported.
  Providers model visibility is ported as logic only. Providers, Integrations and Stats call the server per
  workspace, and a Settings page is not told which project is open.
- Memory shows the global entries only, with Forget: no project scope, editing or tidying.
- OpenCode has no executable path picker, environment variables or saved-server picker.
- Config Files: state and calls are ported, nothing draws them. An area needs a multi-line input it can own:
  `ui`'s editor wants a document mounted in a window, `cn.richtext.Input` wants fonts and `ui.WindowHost` in `update`.

## Info

- No way to open a link: "Report a problem", "Support" and "Download" copy it.
- The bug link is built without reading the published issue form.
- No diagnostics file download (no save dialog), no desktop self-update, no saved-server picker.
- Runtime platform reads "desktop": the architecture is not asked of the machine.
