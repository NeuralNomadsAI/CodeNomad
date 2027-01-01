# State: what is missing

- Timeline outlines are not kept with a conversation: `client/timeline/saved.blood` reads and writes them, no area calls it yet.
- `Cx.memory` counts conversations only, not files, Git, Missions or drawings (Rust: `memory_budget.rs`, `Pool`).
- Background shells, temporary workspaces and the import of the Tauri application's state are not ported here.
- Nothing here has run against a real server: the reads are tested on canned answers.
- The settings page that forgets what was seen must send `cn.app.state.ask(.Forget)`: nothing calls it yet.
- If the process is killed between a prompt leaving and the next save (0.3 s), its text comes back as a draft although the server has it.
- A draft whose attachment file is lost comes back without it and can be sent: nothing says so (Rust: `attachments_missing`).
- The place of a window comes back on Windows; the macOS code (`webview/native/place_mac.m`) was never compiled. On Linux only the size comes back. The Direct and Settings windows and the floating previews open at their usual place.
- The tabs of a server that gives no identity are not remembered as its own: what it has open opens again.
