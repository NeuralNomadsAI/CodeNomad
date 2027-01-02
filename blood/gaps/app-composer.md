# Composer: what is missing

- Live voice: the call stands over the field instead of in a window of its own, its transcript can't be scrolled back, the assistant isn't told the branch, and Direct's talk doesn't end it. It has never run against a real provider.
- Conversation mode with the Classic engine has been tried without sound only. Answers that end while their tab is not on screen are not read.
- The worktree rule written before each send names the project's default worktree folder only once the Git area has read it, as in the Rust application.
- Dictation: the system's own is not offered. Words show while it listens only when they are written down on this computer. The window losing focus drops it on Windows only. On Linux a held shortcut ends when Ctrl, Shift or Alt is let go: `ui` tells of no other key there (anomalyco/blood#9459), so one without them ends at its next press. Words that come after the draft was edited go to the caret, without the Rust application's offer to insert or discard them.
- The `/btw` window stays at the top end: it can't be dragged. Escape closes it without cancelling the question, whose answer is there when it opens again.
- Files from this computer can't be dropped on the composer: `ui` tells nothing of a drop. Copied files are pasted on Windows only, a copied picture on Windows and Linux. The dialogs of macOS (`osascript`) and Linux (`zenity`) and the Linux clipboard have never run.
- A line range that can't be read (OpenCode in WSL names the folder its own way) goes as a path.
- The model list does not list a current model that is no longer available.
- Prompt history: changing a recalled prompt makes it the draft, so Up no longer replaces it. In the Rust application it does, and the change is lost.
- Nothing calls `.Mention` yet: the Files and Git areas can.
- `Clear prompt text` can't be taken back with Ctrl+Z: the field is reloaded.
- Editing a queued message adds its text after the draft; the Rust application replaces the draft.
- Shell mode's field edge is warning-coloured; the Rust application's is the success ring (`theme.AreaLook`).
- `Next User Message` and `Previous User Message` stay enabled when there is none to go to; the Rust application greys them (needs the timeline to say so).
