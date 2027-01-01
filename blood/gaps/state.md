# State: what is missing

- Windows, tab order, the active tab and the open panels are not saved. `app/state` reopens each project on its last conversation; the rest belongs to the frame (Rust: `workspace/save_snapshot.rs`, `state/tabs`).
- Timeline outlines are not kept with a conversation: `client/timeline/saved.blood` reads and writes them, no area calls it yet.
- `Cx.memory` counts conversations only, not files, Git, Missions or drawings (Rust: `memory_budget.rs`, `Pool`).
- Background shells, temporary workspaces and the import of the Tauri application's state are not ported here.
- No area sends `Event.Server` yet, so `app/state` only knows what it reads on `Online`. Once `Event.Gap` exists, `cn.app.state.event` must treat it as `Online`: without it, lost events leave the conversation out of date.
- Nothing here has run against a real server: the reads are tested on canned answers.
- The settings page that forgets what was seen must send `cn.app.state.ask(.Forget)`: nothing calls it yet.
- If the process is killed between a prompt leaving and the next save (0.3 s), its text comes back as a draft although the server has it.
- A draft whose attachment file is lost comes back without it and can be sent: nothing says so (Rust: `attachments_missing`).
