# Gaps: preview

- Agents can probe, open, navigate and screenshot a preview. Missing: semantic page actions (snapshot, click, type, upload, evaluate), console and network diagnostics, popups; they need Rune's page engine over `cn.webview` `page_op`.
- The bridge and the native view are tested against the fake engine only: never tried in a real window or with a real server.
- The floating preview's window has no remembered size or place.
- The right panel's tab order and hidden tabs do not cover extension tabs, and those saved by the Solid application are not imported.
