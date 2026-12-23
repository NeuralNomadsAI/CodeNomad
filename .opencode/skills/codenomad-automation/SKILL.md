---
name: CodeNomad Automation
description: Inspect, modify, rebuild, relaunch, and verify CodeNomad desktop builds through persistent native automation.
---

# CodeNomad Automation

`tools.codenomad.inspect`, `tools.codenomad.act`, and `tools.codenomad.screenshot` are Code Mode tools invoked inside `execute` (look up their signatures with `search({ namespace: "codenomad" })`).

1. Call `tools.codenomad.inspect` before editing. It selects a CodeNomad window, names its computer when that is not the server's own, and returns an indented accessibility outline with refs, plus runtime diagnostics. Large parts collapse with `(+N hidden)`/`(+N more)`: pass `ref` to expand one, or `query` to find elements by text or role.
2. Use refs from the latest inspections with `tools.codenomad.act`: `click` (a real pointer click, refused when the element is covered), `type` (replaces the field's text; `clear: false` appends), `select` (native `<select>` options by label or value), `hover`, `drag` onto another ref, `scroll`, `press` a key or chord such as `Enter`, `Escape`, `Shift+Tab` or `Mod+K`, and `wait` for text to appear or disappear. Results return the field value, chosen options or focused element to check. Inspect again after navigation, reload or failed actions.
3. Make the smallest source change and run the relevant typecheck, native test, or build. The shared OpenCode daemon and this session stay alive while CodeNomad closes or relaunches.
4. After updated artifacts are ready, call `tools.codenomad.act` with `action: "restart"`. It relaunches the inspected profile, configuration and build, returning a fresh inspection of that same window if restored. If the tool reports that the window was not restored, explicitly inspect the intended window before acting again.
5. Call `tools.codenomad.screenshot` for final visual evidence and report the checks that ran.

An inspection keeps its window when focus changes. Use `tools.codenomad.inspect({targets:true})` to list eligible windows (`remote: true` and `computer` mark one on another computer connected to this server), then `tools.codenomad.inspect({target})` with a returned identifier to choose another. If no target is found, open this session's project in a CodeNomad desktop window. CodeNomad prepares automation at normal startup (`dev-docs/BROWSER_AUTOMATION.md`). Never install a build-specific global OpenCode plugin shim.
