# State: what is missing

- Windows, tab order, the active tab and the open panels are not saved. `app/state` reopens each project on its last conversation; the rest belongs to the frame (Rust: `workspace/save_snapshot.rs`, `state/tabs`).
- Drafts are not saved. `Cx.store` and `Store.save_with_blobs` are there for the composer (Rust: `workspace/state/drafts`, `dev-docs/SESSION_DRAFTS_RECOVERY.md`).
- Timeline outlines are not kept with a conversation: `client/timeline/saved.blood` reads and writes them, no area calls it yet.
- What was moved in the last two seconds before closing is not saved: nothing tells the areas that the application closes.
- `Cx.memory` counts conversations only, not files, Git, Missions or drawings (Rust: `memory_budget.rs`, `Pool`).
- Background shells, temporary workspaces and the import of the Tauri application's state are not ported here.
- No area sends `Event.Server` yet, so `app/state` only knows what it reads on `Online`. Once `Event.Gap` exists, `cn.app.state.event` must treat it as `Online`: without it, lost events leave the conversation out of date.
- Nothing here has run against a real server: the reads are tested on canned answers.
- The settings page that forgets what was seen must send `cn.app.state.ask(.Forget)`: nothing calls it yet.
