# Status panel: gaps found against a real server

- A project with no session selected shows the raw key `sessionList.empty` (seen with `tools/try.ps1` right after
  opening a repository). `app/status/status.blood` asks for it in `draw`; `theme/strings/keys.blood` has no such key.
