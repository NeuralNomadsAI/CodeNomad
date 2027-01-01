# Product site and public user help

The guide covers CodeNomad with OpenCode V2. Most readers already use OpenCode, some
are new to it: open each page with the common case in plain words, then give experienced
readers the details. Link to the official V2 docs for OpenCode's own configuration.

For release links, funding channels, build/validation commands and GitHub Pages publishing, see [USER_HELP_RELEASE.md](USER_HELP_RELEASE.md).

## Writing rules

- Start a page or section with what it is for, then the usual steps. Limits, exceptions
  and rare cases go under a `### Details and limits` heading.
- One fact, one page; elsewhere, link to it. Closing and quitting live in `desktop`,
  pairing in `remote-control`, certificates in `remote-access`, headless start in `server`,
  downloads in `download`, restarting and reloading OpenCode in `opencode`.
- Write "conversation"; use "session" only to quote a label. Prefer server, folder and
  OpenCode to backend, location, native, admission or daemon.
- Bold is for what the reader clicks or sees on screen, spelled exactly as in the app's
  catalogue for that language.
- Warn only where it prevents a loss or a surprise, once, in one sentence.
- Check every statement in the code of the version it documents. Leave out what you could
  not check, and say so in the pull request.
- Developer content (building, packaging, plugin and extension formats) belongs in
  `BUILD.md`, `CONTRIBUTING.md` or `dev-docs/`.

## Sources and navigation

- `/` serves the English product page. Its translated versions live at
  `/home/<locale>.html`. Keep `/<locale>/` for help: the app links there directly.
  The root selects a language from the visitor's choice, then browser preferences
  (`zh-*` → `zh-Hans`, `iw` → `he`). Explicit `index.html` links open English
  even when the browser blocks storage. Language links keep the current page.
- `docs/help/home/home.html` is a static template. Use `{{key}}` for text and
  accessible labels, `{base}` for site-relative assets, `{docs}` for the help
  overview and `{download}` for the primary link's attributes. Keep
  `docs/help/home/i18n/<locale>.json` in sync with the template and
  `BUILDER_KEYS` in `scripts/help-site.mjs`. The builder escapes these strings.
  Keep the product page independent of release announcements.
- `docs/help/home/assets/` holds the fonts and licences, NeuralNomadsAI mark, screenshots and
  silent product demo (1280×720, 25 s). Use real CodeNomad captures from an isolated
  demo project, with localized descriptions. The header uses `images/CodeNomad-Icon.svg`.
  List product assets in `HOME_ASSETS`. The demo
  loads on request. The help overview has a separate tour with its own playback rules.
- `docs/help/site.json`: the ten published help locales and the ordered section/page list.
  Section ids are `start`, `work`, `delegate`, `anywhere`, `configure`, `server`,
  `help`. Each page appears once and `index` comes first. The header **Download** link
  opens `download` on every page. The `help`
  section ends with `support` (bug reports and source builds) and `sponsor` (**Support CodeNomad**:
  why and how to fund development).
- `docs/help/<locale>/<page>.md`: one H1 supplies the article and search title.
  Locales are `en`, `fr`, `de`, `es`, `he`, `ja`, `ne`, `ru`, `tr`, `zh-Hans`.
- `docs/help/i18n/<locale>.json`: short navigation labels (`pages`), section names,
  concept summaries, search, download and funding strings. Add each page slug to
  `pages` in every language.
- `docs/help/site.css` supplies the two themes, header and footer. Page styles
  live in `docs/help/home/home.css` and `docs/help/help.css`. Use logical properties
  for Hebrew RTL. Never import application styles or runtime.

Every H2/H3 (and deeper heading, if used) needs an explicit ASCII kebab-case id:

```md

## Answer requests {#answer-requests}
### Permissions {#permissions}

[Another page](permissions.md#answer-questions-forms)
[This page](#permissions)
![Workspace](../../screenshots/newSession.png)
```

The builder strips the suffix and assigns the id. Do not translate or reorder
ids: every translated page must have exactly the English ordered (level, id) list.
The single H1 is the page title, without an explicit id; an H1 `{#id}` is an error,
never silently discarded. Link to an H2 section instead.
Ids are unique within a page; `content`, `help-query` and `help-results` are reserved
for site chrome. Avoid raw
HTML headings or images: Markdown supplies the metadata needed for validation.

Inter-page Markdown links become same-locale HTML links with their anchors
intact. HTTPS links stay unchanged. Relative repository-reference links outside
the guide become GitHub links; relative images (whose real path must stay inside
the repository) are copied once into shared `assets/media/`, not fetched from
remote hosts. Use paths relative to the source
page, including the locale directory.

## Translation workflow

Write/update English first, then copy the page to the other locale directories
and translate its prose, H1 and link labels while preserving filenames, heading
ids and local link targets. Use the app's own terminology where relevant.
Add a new page to `site.json` and provide it in every locale.

Missing translations still build: the selected language's chrome remains, a
translated notice explains the fallback, and the English article has `lang="en"`
and `dir="ltr"`, including within Hebrew pages. The page's language menu and
`hreflang` alternates retain its identity in every language. An absent translation
offers a contribution link for that locale; existing pages link to their editor.

The full check fails for missing translations, heading-id drift, unresolved
links/anchors/images, duplicate or missing heading ids and invalid page
structure. `CODENOMAD_HELP_LOCALE=en` checks English alone while translation is pending.

## Application entry points

In `codenomad-rune` (`packages/rune-app`), the desktop Help menu (`platform/titlebar.rs`) puts **CodeNomad Help** first, then **Support CodeNomad**, before **Get updates** and **About**. Command Palette commands and configurable shortcuts (`open-help`, `open-sponsor` in `shell/command_palette/commands.rs` and `shell/shortcuts.rs`) open `https://codenomad.neuralnomadsai.org/<locale>/` and `https://codenomad.neuralnomadsai.org/<locale>/sponsor.html` in the system browser (desktop/Android) or a new browser tab (WebAssembly). `strings::help_url` selects the active UI language for all help links, including Settings, with English for `pt-BR` until that edition is published. The launcher (`launcher/view.rs`) exposes **Support CodeNomad**, and **Preferences → Info** (`settings/info.rs`) provides the Support CodeNomad card.

Search suppresses Chromium/WebKit's native search-cancel affordance; the single
labelled Clear button retains its 44px touch target.
