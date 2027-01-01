# Composer: what is missing

- Live voice: the call stands over the field instead of in a window of its own, its transcript can't be scrolled back, the assistant isn't told the branch, and Direct's talk doesn't end it. It has never run against a real provider.
- Conversation mode with the Classic engine (answers read aloud) needs the transcript to read aloud: its button opens the Voice page.
- The worktree rule written before each send doesn't name the project's default worktree folder (Worktrees.default_directory, which the Git area reads).
- Dictation: a click starts it and a click ends it; holding the button or the shortcut down does not. Hex and the system's own dictation are not offered, no words show while it listens, and the window losing focus does not stop it (a recording ends by itself after about 49 s).
- The `/btw` window stays at the top end: it can't be dragged. Escape closes it without cancelling the question, whose answer is there when it opens again.
- Files from this computer can't be dropped on the composer: `ui` tells nothing of a drop. Copied files are pasted on Windows only, a copied picture on Windows and Linux. The dialogs of macOS (`osascript`) and Linux (`zenity`) and the Linux clipboard have never run.
- A line range that can't be read (OpenCode in WSL names the folder its own way) goes as a path.
- The model list does not list a current model that is no longer available.
- No shortcut leaves the field (`prompt-blur`).
- Prompt history: changing a recalled prompt makes it the draft, so Up no longer replaces it. In the Rust application it does, and the change is lost.
- Nothing calls `.Mention` yet: the Files and Git areas can.
