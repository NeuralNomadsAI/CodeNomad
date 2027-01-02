# Client bridges: what is missing

- A pinned preview's bridge (`bridge.blood`) tells which program calls on Windows only; elsewhere its secret path guards it, as in Rust. On Windows it admits the WebView2 browser this process started: one left by a previous instance and reused after a quick restart is refused, until `cn.webview` names a view's browser process.
- `live_voice`'s browser WebSocket (`connect` on wasm32) is not ported: `run` dials a TCP socket, which a web build has not. Needs a WebSocket service over the browser's.
