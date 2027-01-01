# Composer: what is missing

- `/btw` and its window, dictation, live voice, the microphone button and the More menu.
- Files from this computer: no file dialog, drop or pasted image. `Part.Device` and its limits are ready in `draft.blood`.
- A line range (`@file#3-7`) goes as a path; the Rust application sends the lines themselves (`line_snapshot.rs`).
- The model list has no favourites, recents or sections by provider, and a new conversation does not remember the last model of its agent.
- Shortcuts are the default ones: `settings.hotkeyOverrides` is not read.
- Prompt history: changing a recalled prompt makes it the draft, so Up no longer replaces it. In the Rust application it does, and the change is lost.
- Nothing calls `.Insert` or `.Mention` yet: the Files, Git and conversation areas can.
