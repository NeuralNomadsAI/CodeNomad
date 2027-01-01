# app/agent gaps

- The requested diff has no colours for added and removed lines, unlike a tool card's.
- `ui` does not scroll a focused control into view, and ignores a focus on one below the fold: Enter or a digit cannot move to a question which is not on screen.
- `ui` gives a window shortcut no repeat or release of a typed key: the key which last answered answers again only after 1.1 s without it, where Rune takes a second press at once.
- `ui` names no physical key for typed characters (the host event has it): AZERTY's digit row is matched by the characters it types, and a QWERTY `'` or `-` also picks the 4th or 6th answer.
- The dock's keys step aside while `ui` sees a field focused, or the composer's editor. Another editor drawn without `ui`'s fields has to be added in `App.anchor`. Rune also holds them for the composer's buttons.
- Missions reads no waiting question yet (`cn.client.missions.MissionQuestion` is unused). Once it shows one, it is to send `.Agent { msg: .Reveal { key } }` after opening the conversation.
- A server without `pending-requests` shows only what the project's events name: `app/state` does not sweep its folders.
- A `pattern` outside the constructs both engines read alike, or on non-ASCII text, is left to the server; an invalid one is not detected here.
- Long option descriptions are shown whole, without the step-by-step reveal. A free text is a single line.
