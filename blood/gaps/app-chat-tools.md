# Tool cards, pictures and links (`app/chat/tools`, `app/chat/media`)

- A card is a view of any height: the transcript's `cn.richtext.Doc` pages need their height in advance, so hosting it there needs the height read back after layout.
- Output, diffs and patches are plain fixed-width text: no selection, syntax or ANSI colours, split view, wrap toggle or diff preferences. `cn.richtext` code, diff and ANSI blocks would give them.
- Subagent cards show their prompt and report, not the child's live steps.
- Groups and cards have no delete action; it goes with the transcript's message actions.
- Pictures: no save, copy, zoom or paging in the viewer; EXIF rotation is not applied.
- Links: `media.open` only opens web addresses. Project paths are resolved (`media.target`) but the Files panel does not take them yet. No bare-path detection, link menu, `mailto:`/`tel:` or in-app preview.
- Read aloud and conversation mode: not ported, `settings/speech/audio.blood` has no `Audio` provider that makes sound.
- An expired login has no recovery form here; signing in is the launcher's card.
