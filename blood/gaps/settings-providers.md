# Settings: providers, integrations, OpenCode, config files, missions, memory, stats, info

## Pages not drawn yet

- Missions: the saved configurations are read and removed here; their roles are not listed.
- Integrations: the documents to attach are listed in the card, and are not read again before attaching (the
  server answers "gone").
- Stats: dates are numeric and counts use a comma in every language; the section shows even on a server without
  statistics, which then says so.
- Providers has sign-in, accounts and model visibility; not its web search, images or voice cards. The sign-in
  takes the list's place instead of opening a dialog, and the provider picker has no search.
- Memory has no tidying (the cleanup session) and no New / Modified marks. Its editor takes the list's place; a
  draft stays while the application runs, and quitting drops it without asking.
- OpenCode has no executable path picker, environment variables or saved-server picker.
- Config Files: the discard question and the refusal to close over a draft are shown in the page, not in a dialog.
  Quitting by closing the last project window drops a draft without asking.

## Info

- The bug link is built without reading the published issue form.
- No diagnostics file download (no save dialog), no desktop self-update, no saved-server picker.
- Runtime platform reads "desktop": the architecture is not asked of the machine.
