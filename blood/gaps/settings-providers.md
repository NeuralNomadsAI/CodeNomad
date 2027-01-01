# Settings: providers, integrations, OpenCode, config files, missions, memory, stats, info

## Pages not drawn yet

- Missions: the saved configurations are read and removed here; their roles are not listed.
- Integrations: the documents to attach are listed in the card, and are not read again before attaching (the
  server answers "gone").
- Integrations: an installed one cannot be removed from the application. The Rust application removes it from
  Status → Plugins (`app-status.md`: no plugin sources yet).
- Stats: dates are numeric and counts use a comma in every language; the section shows even on a server without
  statistics, which then says so.
- Providers: the sign-in and the voice provider form take the list's place instead of opening a dialog, the
  pickers have no search, and explanations the Rust cards put behind an info button are written out.
- Memory has no tidying (the cleanup session) and no New / Modified marks. Its editor takes the list's place.
- A Memory or Config Files draft is written as the application quits and comes back at the next start; a process
  that is killed loses it.
- OpenCode has no saved-server picker. Its environment variables belong to Advanced (`settings.md`).
- Config Files: the discard question and the refusal to close over a draft are shown in the page, not in a dialog.

## Info

- The bug link is built without reading the published issue form.
- No diagnostics file download (no save dialog), no desktop self-update, no saved-server picker.
- Runtime platform reads "desktop": the architecture is not asked of the machine.
