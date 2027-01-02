# Settings: providers, integrations, OpenCode, config files, missions, memory, stats, info

## Pages not drawn yet

- Missions: the saved configurations are read and removed here; their roles are not listed.
- Integrations: the documents to attach are listed in the card, and are not read again before attaching (the
  server answers "gone").
- Providers: the sign-in and the voice provider form take the list's place instead of opening a dialog, the
  pickers have no search, and explanations the Rust cards put behind an info button are written out.
- Memory has no tidying (the cleanup session) and no New / Modified marks. Its editor takes the list's place.
- A Memory or Config Files draft is written as the application quits and comes back at the next start; a process
  that is killed loses it.
- OpenCode's environment variables belong to Advanced (`settings.md`).
- Config Files: the discard question and the refusal to close over a draft are shown in the page, not in a dialog.

## Info

- The bug link is built without reading the published issue form.
- No diagnostics file download (no save dialog), no desktop self-update, no saved-server picker.
- Runtime platform reads "desktop": the architecture is not asked of the machine.
- Web search: with the default Disabled and the project set to Exa, the card reads "Search in this project: Disabled" (the value is the server's; not looked into).
