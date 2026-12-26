# Product site and public user help

The guide covers CodeNomad with OpenCode V2. Most readers already use OpenCode, some
are new to it: open each page with the common case in plain words, then give experienced
readers the details. Link to the official V2 docs for OpenCode's own configuration.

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

## Release links and generated blocks

`docs/help/downloads.json` (untranslated, read from this repository even with
`--content`) lists the stable Rune and standalone server release assets in display
order: each entry has `id`, `platform` (`windows`/`macos`/`linux`/`android`),
`host` (`rune`/`server`), `arch` (`x64`/`arm64`) and an asset-name
`template` with one `{version}` (the tag's `MAJOR.MINOR.PATCH`). Templates must
match the real asset names of a published release.

`[label](release:<id>)` links to that asset. With release data the link is the
exact download URL followed by `<span class="download-size">`, decimal megabytes
formatted for the page locale; without release data (local and pull-request builds)
links open `releases/latest` without a size. An id missing from `downloads.json`
is an `unknown-release-asset` problem.

A directive is a top-level paragraph containing only `{{name}}`; the builder
replaces it with generated HTML that has no headings and never becomes the meta
description. `{{release}}` renders a `release-line` paragraph from
`release.published` or, without release data, `release.unavailable` linked to
the latest release.
`{{download-button}}` is allowed only on `download.md` (elsewhere `misplaced-directive`)
and makes that page load `help-download.js` (see below). It renders a hidden
`div.download-primary` holding one hidden `data-download-os` block per target
(`windows`, `macos`, `linux`, `mobile`), each with its final `a.download-main` label and
href: the Rune Windows x64, macOS arm64 and Linux x64 assets from `downloads.json`
with a detail line and size, a secondary Intel Mac link (macOS x64), and
`mobile.html` for phones and tablets. Without release data the desktop targets
open `releases/latest`.
Labels are the `download.*` chrome strings; the search index omits the hidden block.
`{{concept-map}}` belongs on `concepts.md`. It renders the four short definitions
from `concepts` in reading order. Keep the detailed definitions in the article
so they also appear in its Markdown export.
`{{tour-video}}` is allowed only on `index.md` and renders `figure.tour`: a silent
`<video autoplay muted loop playsinline controls preload="metadata">` (`tour.label` as
`aria-label`) whose poster and single `<source>` are `docs/screenshots/codenomad-tour-poster.jpg`
and `codenomad-tour.mp4`, copied to `assets/media/` like images; an `<img>` of the same
poster (`tour.poster` alt); and a caption linking `tour.caption` to the full YouTube tour.
The source's `media` is `(prefers-reduced-motion: no-preference) and (min-width: 721px)`,
so narrow screens and reduced motion download no video; `help.css` hides the player and
shows the image under the exact complement of that condition and in print, so no
player without a video appears. A browser that loads a narrow page and is then widened
keeps that sourceless player until reload. Keep the clip silent H.264 4:2:0, 1280x720,
40-50 s, faststart and at most 3.5 MB, and the poster a 1280x720 JPEG of at most 200 KB;
provenance and encoding live in `docs/screenshots/README.md`.
`{{funding}}` is allowed only on `sponsor.md` and renders `ul.funding`: one outlined
44px button per channel of `docs/help/funding.json`, in file order, labelled `funding.action`
with the channel name in `<bdi>`.
With an empty `funding.json` a page using it is a fatal `missing-funding` problem.
Each directive appears at most once per page (`duplicate-directive`) and every
translation of a page carries the same directives as English (`directive-mismatch`).
Any other `{{` in rendered text, including a directive inside a list item, table
cell, quote or sentence, is an `unknown-directive` problem; inline code and code
blocks are exempt, so samples stay writable. All of these problems are fatal.

A paragraph containing nothing but one link to a help page (`[Download CodeNomad](download.md)`)
gets `class="action"` and renders as the accent button, full width under 720px. Only
the home page uses one; write such a lone link elsewhere only for a primary call to action.

Release data is `{ tag, version, publishedAt, assets: { <id>: { url, size } } }`,
passed as `buildHelp({ release })` or `--release <file>`; the builder never makes
network requests. It revalidates the data and throws on any deviation: exact
keys, a `vMAJOR.MINOR.PATCH` or `rune-vMAJOR.MINOR.PATCH` tag with `version`
equal to its `MAJOR.MINOR.PATCH`, valid UTC timestamps, exact `downloads.json`
ids, each URL equal to
`https://github.com/NeuralNomadsAI/CodeNomad/releases/download/<tag>/<asset>`
with URI-encoded components, and safe positive integer sizes. Version, date and
size are escaped before they fill chrome templates. Tests use the offline fixture
`scripts/fixtures/help-release.json` and fail if `fetch` is called.

## Funding channels

`docs/help/funding.json` (untranslated, read from this repository even with `--content`) lists
the funding channels in display order: each entry has exactly `id` (unique kebab-case), `name`
(non-empty display text, escaped) and `url`. URLs must match an allowlisted
canonical form, currently `https://github.com/sponsors/<login>` (a valid GitHub login) and
`https://ko-fi.com/<page>` (1-50 letters, digits or underscores), each with a lowercase host and
no `www`, credentials, port, query, fragment or trailing path; add a pattern to
`FUNDING_URLS` in `scripts/build-help.mjs`, with tests, before listing another platform.
Adding a channel needs no retranslation: pages reach channels only through `{{funding}}`.
Tests may inject channels with `buildHelp({ funding })`, validated like the file. The footer
**Sponsor** link (`funding.label`, after **Download**) opens `sponsor.html` on every page only
when at least one channel exists and the `sponsor` page is built. Tests allow sponsorship URLs
(GitHub Sponsors, Open Collective, Liberapay, Polar, thanks.dev, PayPal, Patreon, Buy Me a
Coffee, Ko-fi) only inside the generated block, which must list exactly `funding.json`, and only
on `sponsor.html`; never hand-write a funding link in Markdown.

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

## Build and check

```sh
bun install --frozen-lockfile --ignore-scripts
CODENOMAD_HELP_LOCALE=en bun run test:help
bun run test:help
bun run build:help
# Optional browser checks: install Chromium or set CODENOMAD_BROWSER_PATH.
bun ./node_modules/playwright/cli.js install chromium
node scripts/test-help-browser.mjs
```

Output is `dist/help/<locale>/<page>.html`, with `index.html` also serving each
locale directory. Shared assets live under `dist/help/assets/`.

Each page also has `<locale>/<page>.md`, linked as its `text/markdown` alternate: the
source Markdown without `{#id}` suffixes or `{{...}}` directives, with page, anchor,
image, repository and `release:` links made absolute (page links go to the HTML page,
which has the anchors); code is left as written. The **Copy page** button above each
article (`copyPage.*` strings, hidden without JavaScript) copies that file.
`dist/help/llms.txt` lists the English `.md` addresses by menu group.

Serve `dist/help`
with any static HTTP server; no backend, credentials or OpenCode service is
needed. The builder uses the `marked` dependency. To exercise a
throwaway source tree without editing real content:

```sh
bun scripts/build-help.mjs <output-directory> --content <source-directory>
bun scripts/build-help.mjs <output-directory> --release scripts/fixtures/help-release.json
CODENOMAD_HELP_LOCALE=en CODENOMAD_HELP_CONTENT=<source-directory> bun test --timeout 120000 ./scripts/test-help.mjs
```

The source override needs its own `site.json` and locale directories; site CSS,
logo and chrome strings still come from this repository. Builder failures are
fatal except absent translations (warnings); heading drift is fatal in both build
and validation. Rebuilds delete only paths recorded by the previous build in
`.help-output.json`, preserving unrelated files in a caller-supplied output directory.
Tests create and remove only their own temporary directories.

The optional Playwright check exercises the four product previews and theme choice
in every language. It renders English, Hebrew, Nepali, Japanese and Chinese help pages
at desktop/intermediate/mobile widths in light/dark mode, checks project-site links,
the funding buttons (exact label, square 44px targets spanning 390px screens, English and Hebrew),
the Copy page button (clipboard content, announced states, hidden without JavaScript),
search states/keyboard/IME, skip-link focus and the script-free fallback, the home tour
(muted playback at 1440px; at 720px, 390px and with reduced motion an empty `currentSrc`,
no clip request and the visible poster; 16:9 boxes without overflow), and writes captures to `%TEMP%/codenomad-help/` (the OS
temporary directory on other systems). It accepts the same `--content` override.

The product page, navigation and articles work without JavaScript. Use only
first-party assets. Never add analytics, remote fonts or remote runtime requests.
Keep relative links working under a GitHub project-site path.

The root's language script is authorized by its CSP hash. Every page loads
`site.js` before first paint for the theme, language choice, command copying
and current section. Product pages add `help-download.js` and `home.js` for
device links and interactive previews. With release data Windows and x64 Linux
link to the file; the download page offers the other choices, including both Mac builds.
Articles add `help-search.js` and `help-copy.js`, plus `help-download.js` on
`download.html`. Tests check the script list, local resources and CSP.

The article CSP permits same-origin media. Tests allow exactly the home tour's
`<video>` and `<source>` on `index.html`, reject media elsewhere and any iframe, audio,
embed, object or track, resolve `poster` like every local `href`/`src`, and check the
clip and poster files against their budget by parsing the MP4 boxes and JPEG header.
Never embed YouTube or other remote media; link to it.

`docs/help/help-download.js` makes no requests and never probes the architecture.
The named pure `detectDownloadPlatform(navigator)` checks phones and tablets first
(client-hint `mobile`, Android, iPhone/iPad/iPod, and iPadOS's Mac platform with more
than one touch point), then `navigator.userAgentData.platform`, then the user agent and
`navigator.platform`. Windows on ARM gets the x64 build. On Linux, an ARM marker in
`navigator.platform` or the user agent suppresses the x64 button; a browser reporting
only Linux still gets it. Recognized ChromeOS and unknown systems get no button.
The script reveals the matching block and its container only
when that link has an href and a label, so without JavaScript, on failure or for an
unknown system the button stays hidden and the always-rendered table is the download
path. Print hides the button; under 720px it spans the article. The detector and reveal
tests (`scripts/test-help-download.mjs`, imported by `test-help.mjs`) run the script in
a `node:vm` context against the real built page with a minimal fake DOM; the Playwright
check verifies one revealed platform, its 44px target and the no-JavaScript state.

`docs/help/help-search.js` (`connect-src 'self'`) loads only the current locale's build-time `search-index.json`: one
entry per H2-H6 section with the article title, heading, anchor and the section's whole
text, plus one without a heading for the page lead. A result holds every query word, in
any order, in its text, heading or page title; heading matches rank first, then title,
then text, and the excerpt shows the place found. Words are split on spaces only and
matched as normalized substrings, which serves CJK, Devanagari and Hebrew without
libraries or remote requests. Tests resolve every entry to its real HTML anchor and run
the script against a built index. Ctrl/Cmd+K focuses,
arrows select, Enter follows the real link, Escape dismisses/restores focus;
composition and browser Ctrl/Cmd+F are untouched. Empty/no-results/load-failure
states are localized. Search is hidden without JS. Desktop navigation and outline
use CSS-exclusive wide views; narrow layouts use native collapsed disclosures,
so responsive defaults require no extra script. Tables/code scroll locally, inline
code/key chords isolate LTR, and the concept map stacks when the article narrows.

## Application entry points

In `codenomad-rune` (`packages/rune-app`), the desktop Help menu (`platform/titlebar.rs`) puts **CodeNomad Help** first, then **Support CodeNomad**, before **Get updates** and **About**. Command Palette commands and configurable shortcuts (`open-help`, `open-sponsor` in `shell/command_palette/commands.rs` and `shell/shortcuts.rs`) open `https://codenomad.neuralnomadsai.org/<locale>/` and `https://codenomad.neuralnomadsai.org/<locale>/sponsor.html` in the system browser (desktop/Android) or a new browser tab (WebAssembly). `strings::help_url` selects the active UI language for all help links, including Settings, with English for `pt-BR` until that edition is published. The launcher (`launcher/view.rs`) exposes **Support CodeNomad**, and **Preferences → Info** (`settings/info.rs`) provides the Support CodeNomad card.

Search suppresses Chromium/WebKit's native search-cancel affordance; the single
labelled Clear button retains its 44px touch target.

## Publish on GitHub Pages

Pages is enabled with **GitHub Actions** as the source at
**https://codenomad.neuralnomadsai.org/**.

`.github/workflows/help-pages.yml` runs on `main` pushes, manual runs, pull requests
and completed **Release Binaries** (`release.yml`, pushes to `main`) and
**Rune Stable Release** (`rune-release.yml`) runs. It deploys only from `main`
(pushes to `main`, manual runs from `main` and accepted release events, which always check out
`main`). Help sources, screenshots, images, help scripts, the
`scripts/fixtures/help-*.json` fixtures, manifests, lockfile and `.opencode-bun`,
and the Pages workflow itself are in the push and pull-request path filters.

- **Rune Stable Release** starts by manual dispatch. The separate Pages gate admits
  successful runs in this repository: **Release Binaries** on a push to `main`,
  or **Rune Stable Release** on `rust`, `dev` or `main` with event type
  `workflow_dispatch` or `push`. Accepted events check out the trusted `main`
  sources; never use the release run's commit (`head_sha`) or artifacts.
- The build job has `contents: read` and a checkout without persisted credentials;
  only the resolver step receives `GH_TOKEN: ${{ github.token }}`. Deployment alone
  has `pages: write` and `id-token: write`.
- One workflow-level `help-pages-production` concurrency group serializes checkout,
  resolution, build and deployment for every `main` / release run without cancelling the one in
  progress. Pull requests use per-PR groups that cancel superseded runs; rejected
  release events use a per-run group, leaving a pending production run in place.
- Pull requests run `bun run test:help` and build without release data, skipping
  resolution and deployment.

Every other admitted run calls `scripts/resolve-help-release.mjs "$RUNNER_TEMP/help-release.json"`
after the tests, then `bun scripts/build-help.mjs --release` on that file.
Release resolution requires `GITHUB_ACTIONS=true` and `GH_TOKEN`. For local builds,
omit `--release` or pass the fixture. The resolver lists every release page
(`per_page=100`, at most 10 pages, 20-second timeout per request, no redirects) and
follows a `Link` `rel="next"` only to `https://api.github.com` release listings of
this repository. `selectRelease` checks all release records and rejects duplicate
stable candidate tags. It examines `vMAJOR.MINOR.PATCH` and
`rune-vMAJOR.MINOR.PATCH` candidates newest publication first and stops at the
first complete release. For each examined candidate, it rejects duplicate
matches for expected `downloads.json` names and requires one uploaded,
positive-size asset at the expected URL per entry. Incomplete newer candidates
produce a notice with their missing files. Invalid metadata, request failures or
absence of a complete release fail publishing and leave the deployed site live.
The resolver revalidates the output and reads only release metadata; keep
binaries out of this job.

Tests run the resolver offline against trimmed recordings of the release listing,
`scripts/fixtures/help-release-api-page1.json` and `help-release-api-page2.json`,
with an injected fake `fetch` and compare the selected release to
`scripts/fixtures/help-release.json`. A workflow test parses
`help-pages.yml` and checks the trigger, gate, permissions, token scope, concurrency
and pull-request path.

To republish by hand, run **Publish help** from `main`.
The full multilingual check intentionally blocks publishing incomplete translations.
