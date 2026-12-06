# External right-panel extensions

CodeNomad panel extensions are independently distributed right-panel **UI
addons**. Open **Customize right panel → Extensions** to browse/search installed
addons and the official catalogue together, choose an addon, review the
downloaded package and confirm installation, which applies immediately. Manual
ZIP installation serves offline/unlisted packages.

On Rune, the native right-panel extension runtime is the PsychoScript panel
script engine ([Rune panel scripts](#rune-panel-scripts)) implemented in
`crates/codenomad-panel-script`, hosted in `packages/rune-app/src/panel_scripts.rs`
and `packages/rune-app/src/panel_scripts/import.rs`, and stored/validated by
`packages/server-rs/src/extensions/scripts.rs`. The sections below also specify
the HTML extension package format (APIs 1 to 4) read by the backend for existing
profile installations.

Extensions list rows carry install, version-change and removal icons beside
ZIP/refresh actions; disposal never replays a mutation.

The official index lives in
[`NeuralNomadsAI/CodeNomad-Extensions`](https://github.com/NeuralNomadsAI/CodeNomad-Extensions).
The catalogue points to exact release assets in official or third-party addon repositories.

API 1 exposes context only (session ID, locale, appearance). API 2 adds
`session.assets.read` for the independent **MCP Assets** addon:
bounded tool-result asset metadata and demand-only embedded bytes from the
currently displayed session, never prompts, transcript text, arbitrary URLs,
local files, credentials or a generic RPC proxy. API 3 adds the explicit
`repository.workItems.read` permission: bounded issue and pull request pages of
the project's GitHub, GitLab or Gitea/Forgejo repository, read by the host, and
opening one item's page in the browser. API 4 carries `session.context` plus any
non-empty subset of a finite permission set used by the independent **Design**
image companion ([API 4](#api-4)): read-back images of the displayed conversation, their prompts,
composer prefill, the Images conversation, the Design agent, panel preferences and per-conversation notes,
and by the **Contribute** addon: the repository's work items, their linked worktrees and, after
CodeNomad's own confirmation, creating one and moving the conversation there.

## Package layout

The ZIP contains exactly two UTF-8 files at its root:

```text
manifest.json
panel.html
```

`panel.html` is self-contained: inline JavaScript/CSS and optional data-URI assets.
Build with any framework outside CodeNomad, then bundle into that one HTML file.
Symlinks, extra files, nested paths, duplicate ZIP entries, encrypted entries and
invalid UTF-8 are rejected. Limits: 2 MiB ZIP, 4 KiB manifest, 2 MiB uncompressed
HTML, 32 installed extensions, 16 MiB persisted installed-extension store.

```json
{
  "id": "example.session",
  "name": "Session example",
  "version": "1.0.0",
  "apiVersion": 1,
  "author": "Example",
  "license": "MIT",
  "repository": "https://github.com/example/session",
  "permissions": ["session.context"]
}
```

- ID: lowercase `namespace.name`, each segment 2–40 characters, letters/digits/
  hyphens, starting with a letter. Use your GitHub account/organization namespace;
  maintain the same ID across releases. The namespace and all other metadata are
  unverified claims.
- Version: `major.minor.patch`, optionally `-prerelease`. Publish new code under a
  new version; never replace the bytes of an already published release asset.
- API version: the extension-host contract major, independent of the application
  version. This host supports APIs 1 to 4. API 2 requires exactly
  `["session.context", "session.assets.read"]` and API 3 exactly
  `["session.context", "repository.workItems.read"]`; API 4 takes
  `session.context` plus a non-empty subset of its ten permissions, each at most
  once, in any order, each dependent one only with the one it extends. An unsupported major API or unknown permission is
  rejected, without executing author code, and the catalogue shows it incompatible.
- Author, name, license and repository are mandatory. Repository must be an HTTPS
  GitHub repository URL, without credentials/query/fragment. Use a real
  repository, SPDX license where possible, and include that license's notice in
  the source and in the self-contained panel.
- Unknown manifest fields are rejected. Additive API-1 evolution must preserve
  existing packages; breaking changes require a new API major and an explicit
  migration.

## Installation and updates

Inspection shows the manifest and SHA-256 of the exact ZIP bytes before install.
The user acknowledges trust; installation starts **disabled** until the addon's
**Customize right panel** checkbox enables it for every project on this
backend/profile; legacy per-window hide flags are ignored. State lives under the
selected profile's `panel-extensions/`, never in a repository or OpenCode
discovery/database directories; in remote access it belongs to the **server
profile**, and each profile/channel installs separately. Legacy global grants
load as enabled and folder-only grants as disabled, with installed packages kept;
reads never rewrite storage, and the next explicit mutation drops folder grants.

The displayed project's backend owns inventory, catalogue reads, package inspection,
installation, activation and removal. `panel-extensions-backend.ts` captures that
backend's attachment before IO; API 2/3/4 and panel-document requests resolve the
same owner, translating the opaque UI instance key to its raw workspace ID only at
the HTTP boundary. Missing backend registrations fail closed. The registered local
backend preserves the injected local URL concatenation and request bytes.
Downloaded HTML becomes a local sandboxed `srcdoc` document. Every HTTP response
and decoded JSON value retains its captured attachment authority; revocation drops
results, closes the frame's port and removes its document. Manager confirmations
belong to the current project/attachment lifetime. Inventory invalidations share
one running read and one trailing refresh, with generation-owned publication and
indicator release; prefill rate limits belong to each backend attachment.
Inventory reads require a JSON array before publishing a verified catalogue;
malformed responses follow the read-failure path and retain the last good display.
Every connected stream notification fences pending inventory reads and reconciles
the catalogue, including the first native SSE open after the initial HTTP snapshot.

To update, download and inspect a new release ZIP and install it over the same ID.
Compare the displayed digest with the publisher's checksum through a trusted
channel. Replacing code revokes **all** activation grants, even when permissions
are unchanged, and drops the record's API 4 preferences. The old package remains
intact on validation, conflict or storage failure. Concurrent mutations compare
exact digests. Removal is explicit and removes only the installed code, its grants,
its preferences and its notes; replacement keeps the notes.

Never add an arbitrary URL installer, silent update, automatic project discovery,
signature authority or remote-code startup hook. Keep trusted source/releases
available for audit; never regard a SHA-256 or a GitHub URL alone as proof of trust.

## Public browser API

The host supplies `window.codenomad` before author scripts run:

```js
const unsubscribe = codenomad.onContext(context => {
  // { apiVersion: 1, sessionId: string | null, locale, appearance: "light" | "dark" }
  document.querySelector("#session").textContent = context.sessionId ?? "—"
})
// codenomad.getContext() returns the latest context, or null before initialization.
// unsubscribe() removes this listener.
```

Never add an instance URL, auth token, directory, prompt, transcript, credential,
filesystem handle, eval callback or native bridge to this API. Panels translate
themselves using `context.locale`. Honor appearance, keyboard navigation, accessible labels and square host chrome.
The panel can be unmounted whenever hidden, disconnected, disabled, replaced,
removed, or when the project/session changes. Treat DOM state as disposable.

Each mounting has a new one-use MessageChannel handshake bound to the injected
document; never turn parent-window messages into an RPC dispatcher. Late HTTP
results and old ports cannot initialize a different session or a
reloaded/navigated document.

## Isolation and limits

### API 2 assets

Use `apiVersion: 2` and the two permissions above. Inspection shows the additional
current-session asset permission before the trust checkbox. The injected context
advertises that package's API version.
API 2 also receives `context.colors` (`background`, `surface`, `text`, `muted`,
`border`, `focus`) from the current host palette. Palette changes republish context.
`background` matches the native panel sections (`--surface-secondary`); `surface`
is the reading canvas (`--surface-canvas`, resolved to a concrete colour). Apply
`background` to the panel document so its `color-scheme` cannot substitute a
browser-default canvas color.

```js
const page = await codenomad.assets.list() // or list(page.cursor) for older pages
// { status: "page", entries: [{ target, name, tool, mime, available }], cursor }
const image = await codenomad.assets.read(page.entries[0].target)
// { status: "asset", mime, uri: "data:...;base64,..." }
const small = await codenomad.assets.read(page.entries[0].target, { thumbnail: true })
// Raster-only, max 256px on either axis, PNG data URI.
const stop = codenomad.assets.onChanged(() => { /* refresh displayed metadata */ })
```

The host owns instance/session/package/digest selectors; the addon supplies only
a bounded cursor or exact asset target. Each server call checks enabled API 2
consent and fresh session Location ownership before and after the fixed native RPC.
The existing presence-owned history bundle validates daemon-storage identity and
session/project/workspace membership again. Reads refuse reverted, removed or
replaced assets; targets carry the URI digest. Tool files stored as OpenCode media
refs list and read as the inline data URIs native reads return (digest of the stored
ref, sizes from the blob without loading it); a ref whose blob is gone is no asset.

Pages return at most 64 metadata entries, examine at most 32 assistant messages and
32 MiB of stored JSON per request (16 MiB per message), yielding between messages.
The newest-first cursor is session/location/undo-bound and fixes the upper sequence;
refresh includes later output, and listed message content may still change. One
SQLite step/JSON parse remains synchronous and bounded by those byte limits. Read
payloads are at most 8 MiB of embedded data URI; remote/local references stay
listed as unavailable, and the host never fetches a URL or opens a local file.

The host fences old ports/session transitions, caps each frame at four concurrent
reads, aborts on unmount/disconnect, and sends coalesced invalidations for tool
completion, content changes, undo, deletion and reconnect. Thumbnails are derived
only from authorized embedded raster bytes and never mount or change transcript rows.
Before host bitmap decoding, PNG/JPEG/GIF/static-WebP headers must admit at most
8,192 pixels per axis and 4,194,304 source pixels (summed across GIF frames).
Malformed/ambiguous headers, animated WebP and AVIF have no host thumbnail;
their metadata and demand-only full preview remain available to the addon.

### API 3 work items

Use `apiVersion: 3` and its two permissions. Inspection shows the repository
permission before the trust checkbox; the context also carries `colors` (API 2).

```js
const page = await codenomad.workItems.list({ kind: "pullRequest", query: "", page: 1 })
// { status: "ok", repository: { provider, host, path, webUrl, access }, items, page, hasMore, total }
// or { status: "unavailable", reason: "no_remote" | "unsupported_host" | "sign_in" | "rate_limited" }
// items: [{ kind, number, title, state: "open" | "closed" | "merged", draft, author, labels, updatedAt, url }]
await codenomad.workItems.open("pullRequest", page.items[0].number) // { opened: boolean }
```

`kind` is `issue` or `pullRequest` (GitLab merge requests). `query` holds words
(a search among open items: literal quoted terms on GitHub, whose search
qualifiers and operators are stripped) or `#number`/`number` (that item in any
state, or none); pages hold at most 20 items, up to page 50, and never advertise
a later one; `fresh` bypasses the 30-second cache. Addons choose only kind,
query, page or number: the host (`server/src/forge/`) reads the project folder's
`upstream` remote, else `origin`, else any forge remote (strictly validated host,
HTTPS port and path segments), and never shows the addon the folder, the remote
URL or credentials. Only items whose page lies under the repository's web
address are published.

github.com, gitlab.com, codeberg.org and gitea.com are read through the user's
signed-in `gh api`, `glab api` or `tea api` (tea ≥ 0.12, with the login matching
the exact host and port, its stderr status checked), falling back to their
anonymous REST API (public repositories, low rate limits). Any other host is
identified and read only through a CLI signed in to it, never contacted
anonymously. CLIs run without a shell, with prompts, pagers, colour, update
checks and telemetry disabled, a 15-second limit and a 4 MiB output budget;
anonymous bodies are bounded to 4 MiB while streaming. CodeNomad stores no token.
Private repositories without a sign-in report `sign_in`.
`ForgeWorkItems.openRepository` shares this detection and bounded transport with
Missions repository-activity reads. Remote discovery ignores inherited Git redirection,
checks cancellation between Git reads and uses one ten-second discovery deadline.

Repository discovery and page reads are shared loads (`forge/shared-loads.ts`):
identical callers join one load, which is cancelled (CLI process or fetch) once
every caller has gone; a caller already gone starts nothing, a cancelled load is
never joined and cache eviction never drops a running one. Every CLI process or
fetch, discovery included, runs within one host-wide budget: four at once,
sixteen waiting, further reads refused. The
routes cancel a read whose caller disconnects, recheck consent before and after
each read and drop the result when the project closed meanwhile. `open` asks the
server for the item's page on the repository's own forge (`forgeWebUrl`), never
an addon URL, and opens it through the host's external link opener: one open at
a time, at most once a second measured at the opener. The channel caps four
requests per frame and aborts on unmount and transport loss.

### API 4

Use `apiVersion: 4`, `session.context` and at least one of the permissions below.
Each permission is one capability with fixed methods and one install sentence
(`panelExtensions.api4.<permission>` in every locale); inspection lists them before
the trust checkbox, activation grants the whole set and replacement revokes it. The
bridge defines only the objects of declared permissions, and every server route
(`server/routes/panel-extension-api4.ts`) checks its own permission on the enabled
exact package before and after IO. Never add a permission registry, generic RPC or partial grant.

| Permission | Frame API | Host authority |
|---|---|---|
| `session.images.read` | `images.status()`, `images.list(cursor?)`, `images.read(target, { thumbnail })`, `images.onChanged(listener)` | displayed conversation; session-pruning `images`/`imageRead` ([gallery](SESSION_PRUNING_RPC.md#image-gallery)) |
| `session.images.prompts` (requires the above) | adds `prompt`, `promptTruncated`, `model` to generations and proven images | only in a root session marked `codenomad.companion: design`, enforced by the plugin |
| `composer.prefill` | `composer.prefill({ text, refs? })` | displayed conversation's composer; `imageReference` per target |
| `images.conversation` | `conversation.status()`, `conversation.open()`, `conversation.startNew()` | the displayed conversation's Location (else the instance's), `images-conversation.ts` |
| `opencode.designAgent` | none | accepted, grants nothing: the Design agent now ships with the Rune Design panel (`opencode.agents`) |
| `panel.preferences` | `preferences.get()`, `preferences.set(object)` | the server profile's store, per extension |
| `panel.notes` | `notes.get()`, `notes.set(text, revision)`, `notes.list(cursor?)`, `notes.delete(sessionID, revision)`, `notes.open(sessionID)`, `notes.onChanged(listener)` | displayed conversation; the server profile's store, per extension and [project identity](AGENT_MEMORY.md) |
| `repository.workItems.read` | API 3's `workItems.list(options)`, `workItems.open(kind, number)`, same messages and routes | as API 3, through API 3's own dispatcher and limits (not the API 4 channel's) |
| `repository.worktrees.read` (requires the above) | `worktrees.list()`, `worktrees.onChanged(listener)` | the repository's linked branches (`forge/work-item-branches.ts`) joined to the worktree inventory |
| `repository.worktrees.write` (requires the above) | `worktrees.open(kind, number)` | a host dialog, then `workItemBranch`, `createWorktree` and the family move |

```js
const status = await codenomad.images.status()
// { generation: "available" | "disabled" | "unsupported", imageModels, designAgent: "present" | "absent" | "user",
//   contentVersion, chatModelSeesImages: boolean | null }
const page = await codenomad.images.list() // { status: "page", entries, cursor } or { status: "blocked", reason }
const image = await codenomad.images.read(page.entries[0].target, { thumbnail: true })
// { status: "asset", mime, uri } | { status: "not-previewable" } | { status: "blocked", reason }
codenomad.images.onChanged(({ gallery, status }) => { /* gallery: restart from page 1; status: read it again */ })
await codenomad.composer.prefill({ text: "Refine {{1}}", refs: [target] }) // "added" | "busy" | "no-session" | "too-long" | "invalid"
await codenomad.conversation.status()
// { lookup: "found" | "absent" | "unknown", imageCount: number | null, lastUsed: number | null, displayedIsImages,
//   gitExclusion: "excluded" | "missing" | "not-repository" | "unavailable" | null }
await codenomad.conversation.open() // { opened, created }; codenomad.conversation.startNew() → { opened }
await codenomad.preferences.get() // object, or "unavailable"
await codenomad.preferences.set({ imagesPerTurn: 3 }) // "saved" | "too-large" | "invalid" | "unavailable"
await codenomad.notes.get() // { text, revision } | null (no note, or no displayed conversation)
await codenomad.notes.set("Plan", 0) // { status: "saved", revision } | { status: "conflict", note } | { status: "too-large" | "full" | "no-session" }
await codenomad.notes.list() // { notes: [{ sessionID, title, text, revision, updated, orphan }], cursor }
await codenomad.notes.delete(sessionID, revision) // { status: "deleted" | "conflict" }
await codenomad.notes.open(sessionID) // { opened }
codenomad.notes.onChanged(() => { /* read again */ })
await codenomad.worktrees.list() // [{ kind, number, branch, worktree, current }], or "unavailable"
await codenomad.worktrees.open("pullRequest", 7) // "confirming" | "current" | "conflict" | "busy" | "no-session" | "unavailable"
codenomad.worktrees.onChanged(() => { /* list again */ })
```

- **Status** reads the session's Location (without a displayed conversation, the
  instance's current Location): generation from `experimental.image_generate` in the
  daemon schema and its effective value, on unless `false` (`opencode/image-settings.ts`), image models
  from the Location's image catalog, the Design agent's content mark
  (`opencode/design/status.ts`), and whether the effective chat model (session,
  else its agent's when available, else the native default) lists an `image*`
  input. No provider name or key leaves the host.
- **Gallery** pages are the plugin's own, with `blocked` reasons passed through
  (`conflict` restarts from the first page). Full-size reads and thumbnails both pass
  `assertThumbnailBounds` first; outside the bounds the answer is `not-previewable`,
  which AVIF always is, since its grids cannot be bounded before decoding. Without a
  displayed conversation the list is empty.
- **Invalidations** reuse native events, coalesced over 300 ms into one
  `images:changed`, delivered to each `images.onChanged` listener as a frozen
  `{ gallery, status }`: the displayed session's tool calls and results, synthetic
  notices, updates, moves, deletion, reverts, compaction and prunes set `gallery`
  (restart from the first page); agent, skill, configuration, plugin, model, provider,
  integration and credential events set `status` (read `images.status()` again);
  reconnects set both. Never poll.
- **Prefill** (`components/panel-extensions/composer-prefill.ts`, [Composer](COMPOSER.md)):
  `{{n}}` markers (1 to 16) must match `refs` exactly; each reference is revalidated by
  its own `imageReference` call, in that call's own read transaction, when the request
  arrives, and cited as a backtick-quoted Location-relative path, never substituted;
  any refused reference makes the whole prefill `invalid`. The added text is at most
  2,048 UTF-8 bytes after substitution; the resulting draft is refused when its trimmed
  text starts with `/` or when the picker's own `findMentionStart` finds an open
  mention at its end. One write of the draft captured at mount, rechecked just before.
  At most one request a second per extension and window: every request accepted past
  the session, shell and rate checks counts, including one that then answers `invalid`
  (malformed input and more than 16 references are refused before counting); shell
  mode answers `busy`. Desktop focuses the composer and retakes focus once a frame
  later; a phone answers, then closes the floating panel and requests composer focus.
  Prefill only writes the draft: never send, attach or run anything from it.
- **Conversation**: `open`/`startNew` resolve title, agent and model as the host's own
  action (`stores/images-conversation.ts`), answer the frame, then show the
  conversation (closing the phone panel); they alone append the `.codenomad/design/`
  exclusion. `status` never writes. For a found conversation it adds its last update
  (`lastUsed`), `imageCount` (its read-back images when the whole gallery fits the one
  page read, i.e. no further cursor; otherwise `null`, never a partial total) and
  `gitExclusion` from a read-only check (`checkDesignFolderExclusion`): the execution
  host's Git resolves the exclude file as for the append, and its lines, compared as Git
  reads them, give `excluded` or `missing`; `not-repository` and `unavailable` as for
  the append.
- **Preferences**: one plain JSON object per installed record, replaced whole, at most
  4 KiB serialized; written through the store's queue and atomic write without a
  catalogue change event. Disabling keeps them; replacement and removal drop them. Only
  the enabled exact package declaring the permission reads or writes them; a corrupt
  store, another digest or a missing package answers `unavailable`, never rewriting the
  file. An invalid stored entry alone reads `{}`. Panels keep only their own display
  settings there; never treat preferences as a security boundary.
- **Notes**: one plain-text note per session, at most 32 KiB UTF-8 and 256 per project,
  filed in `panel-extensions/notes/<key>/<project>.json`, where `<key>` is a random UUID the
  installed record holds (kept by replacement), under the agent-memory project
  identity of the displayed conversation's Location (else the instance's): worktrees of
  one repository share them, clones only when their selected remotes normalize to the
  same repository (a local-path remote identifies each clone's own root). Like agent
  memory, notes need Git to resolve that identity; without it they are unavailable.
  `get`/`set` act only on the displayed conversation; `set` replaces the note when
  `revision` is its current one (0 for none), else answers `conflict` with the current
  note; empty text deletes it. Each project file keeps the highest revision it issued,
  deleted notes' included, so a recreated note never takes a stale writer's; a file
  listing a session twice or a revision above that mark is corrupt.
- **Notes writes**: every catalogue mutation (preferences included), note write and note
  read runs in the store queue under one profile-wide cross-process lock (agent memory's
  `memory/lock.ts`, `panel-extensions/catalogue.lock`): across backends sharing the
  profile, the exact grant, the compare and the write are one transaction, and no read
  sees a removal in progress. A slow release delays the answer at most 250 ms; the next
  acquisition awaits it. Under it a write rechecks the project identity, read again
  uncached, then the session's Location (or the instance Location's ownership), before
  any answer (a `conflict` included), then, once the bytes are staged and right before
  the rename, the request's deadline, connection, instance placement and the anchor
  worktree's deletion fence. Passing that last check starts the commit: from then on the
  rename's own outcome settles the route, not the deadline or the caller's departure,
  and a committed write answers `saved` as is. Reads recheck the project identity after
  their last read; `open` also its target's, and the target worktree's deletion fence.
- **Notes reads**: `list` pages the project's notes newest first (16 a page, decimal
  cursor; same-instant writes by revision), with the session's current title while it is
  still in the project as some open window resolves it, else the last title written
  (titles at most 256 UTF-16 units, never half a character); deleted sessions are
  `orphan`s. `delete` takes any note of the project at its revision; `open` shows only a
  session with a note in the project, owned by this window and still in that project,
  answering the frame first; its navigation gesture is taken when the request arrives,
  so a later user action wins, and it stops on unmount, on any disconnection (even once
  reconnected) or a native generation change. Writes publish a data-free
  `panelExtensions.notesChanged { id }` on their backend; the channel coalesces it with
  reconnects, with session deletions in any instance and with any other instance's
  reconnection (another clone may share the project) into `notes:changed` for that
  package only, and the frame reads again. Another backend sharing the profile sees
  the change on its next read, as for the catalogue and preferences. Deactivation and
  replacement keep notes. Removal drops the record and with it the key, so the catalogue
  write alone commits it (a failure or a crash before it keeps everything, and a
  reinstall gets a new key); the files are deleted after, best effort. The confirmation
  names them.
- **Worktrees** (`forge/work-item-branches.ts`, `worktrees` in `api4-channel.ts`):
  - *Link.* Host-owned data in the repository's config:
    `branch.<name>.codenomad-work-item = <host>/<path>#<kind>/<number>@<start commit>/<name>`, where
    `<name>` is `issue-N` or `pr-N` and the identity keeps the path's case (only the host is lowered).
    Git drops it with the branch; a copy or rename never matches its own name. A branch name alone is
    never proof.
  - *Identity.* The exact lookup (`workItemBranchLookup`, used to open) accepts the branch when its
    reflog's creation entry is CodeNomad's own (`update-ref -m 'codenomad: work item <kind>/<number>'`,
    from the null object ID; read through Git when reflogs are not files, as with reftable), whatever
    rewrites followed (a rebase). Without that entry (expired, or no reflog) the start commit must still
    be an ancestor. Any other creation entry, a logged copy or rename into the name, an unlinked branch
    of that name, or one differing only by case (one ref on case-insensitive file systems) answers
    `conflict`. Every lookup and write first requires the selected remote, read without the forge cache,
    to still name the repository (an `upstream` added meanwhile included): otherwise a lookup or list
    answers `unavailable` and a write `changed`.
  - *List.* `list` joins the links (at most 200, advisory) to the server's fresh worktree inventory:
    `worktree` when any checkout has the branch, even one lacking the opened folder; `current` when every
    loaded member of the displayed family is in it. `onChanged` fires when the inventory, a worktree's
    branch or the family's worktree changes, and once after a reconnection; not when a link alone changes.
  - *Open.* `open` answers `conflict` or `unavailable` (a checkout lacking the opened folder) before any
    dialog, `current` when the family is already there, else `confirming`, then shows the host's own
    confirmation (title: the extension's name; detail: the repository), one at a time, never over another
    host dialog, reserved before answering (a concurrent `open` answers `busy`), aborted on unmount,
    connection loss or the frame navigating away, and `busy` for 10 s after a refusal so a panel cannot
    hold the modal up. Acceptance looks the item up again against the fresh inventory (consent rechecked)
    and refuses any changed repository or target.
  - *Create.* `workItemBranch` (given the confirmed repository) returns the linked branch or creates one,
    never forced, one at a time per Git common directory: `issue-N` at the HEAD of the family's worktree
    checkout root (`fromSlug`, issues only), or `pr-N` at `refs/pull/N/head` (GitHub, Gitea) or
    `refs/merge-requests/N/head` (GitLab), fetched from the selected remote by name with `--refmap=` into
    a scratch ref, in its own process outside the shared Git worker, its tree stopped
    (`stopWindowsProcessTree` on Windows, its process group elsewhere) when the caller goes away or after
    15 s. The remote and consent are checked right before `update-ref` creates the branch (only if absent)
    and again right after; a late change undoes the write: the link always, the ref at that tip unless a
    checkout or other branch settings adopted it meanwhile.
  - *Move.* Before each host mutation the exact lookup must still grant the item's branch for the
    confirmed repository. `createWorktree` checks out that branch only at the returned tip (`revision`;
    never recreated or guessed from a remote-tracking branch), and `setWorktreeSlugForParentSession`
    moves the whole family (`wholeFamily`), rechecking inside the move queue right before dispatch and on
    the server (`branch`) that the target still checks out that branch. A refused move keeps the created
    worktree and reports its own failure.
- **Channel** (`api4-channel.ts`): one dispatcher per mounting. Frame-supplied capability
  and method names select only own entries of `Map`s; never index an object with frame
  data (inherited names such as `constructor` would run). Inputs are validated per
  method, and deferred host actions are host functions only (`typeof after === "function"`). The bridge refuses a
  fifth pending request and the host refuses one too, so the cap holds for any sender on
  the port. Each request is answered or failed within 19.5 s (the bridge's own limit is
  20 s), its fetch aborted so the route cancels the plugin call. Results after unmount, a
  session change or the deadline are dropped. Host actions that remove the frame
  (showing the conversation, closing the phone panel) run one task after the answer is
  posted, so the frame handles its answer first; showing the conversation then selects
  it only if the mount's conversation is still the selected one after hydration (a
  conversation the user picks meanwhile wins; the phone panel still closes).
- **Server routes** settle on their 19 s deadline or the caller's departure even while a
  read still waits: the answer races the abort, and the signal reaches every daemon read
  the route makes (each also bounded to 8 s), image settings included. The conversation
  helper (`resolveImagesConversationAt`) unwinds on abort too, so its worktree-deletion
  fence is released at once. Each read registers a fence; after the last
  read the route re-reads the session (same Location, still owned) or the Location's
  ownership, then the extension's consent, then asserts every connection it read through
  as current, synchronously, before answering. Any change fails the request.

Prompts reach the frame only with their separate permission; an approved author can
exfiltrate them like API 2 bytes, which the install sentence and the help state.

### Sandbox

Author code runs in an iframe with `sandbox="allow-scripts"` as its only grant.
The sandbox flags, CSP and document prefix come from `lib/offline-html-frame.ts`,
which the workspace HTML preview shares (`dev-docs/FILES_PANEL.md`).
A host-inserted CSP precedes author bytes and allows only inline scripts/styles
and data/blob image assets: network APIs, external scripts/styles/images, nested
frames, base URLs, objects and form targets are blocked. Windows Tauri may inject
native bridge objects into subframes; the frame's opaque origin, CSP and native
transport restrictions must prevent their use.

A hostile approved author can still hang its renderer and attempt
self-navigation, which CSP blocks only partly; a navigated document never
acquires the context handshake and is detached on the next load. Install only
trusted authors and never pass secrets to extensions. Qualify desktop-native
command denial with the native fixture, beyond Chromium frame tests.

## Independent GitHub repository rules

Copy `examples/panel-extension/` into a separate repository, replace its example
identity/repository, and commit source, license, README, manifest and build recipe.
Publish a GitHub Release with:

1. A tag matching the manifest version, e.g. `v1.0.0`.
2. An immutable `namespace.name-1.0.0.zip` release asset and SHA-256 file.
3. Supported API major, requested permissions, changelog, maintainer and issue URL.
4. Reproducible build/test instructions and dependency licenses if bundling a UI.
5. Security reports handled by the extension author; never request credentials,
   weaken the sandbox, depend on application internals or auto-run commands.

Build the ZIP and its `.sha256` file with the commands in
`examples/panel-extension/README.md` and publish that asset (never GitHub's
source ZIP, which adds a parent directory and extra files). Submit a catalogue PR to the official
repository with the full manifest, plain-text description, exact tag/ZIP filename
and SHA-256; see its `CONTRIBUTING.md`.

## Online catalogue and download boundary

The backend fetches only the fixed public HTTPS index
`https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad-Extensions/main/catalog.json`.
Opening the manager loads catalogue metadata only. Display reads coalesce
and cache for 30 seconds; Refresh bypasses the snapshot. A failed online read never
disables installed addons or local ZIP installation. The UI shows unsupported
API/permission entries as incompatible and disables their install action.

Selecting an entry reads a fresh index and downloads that **exact** tagged asset.
The hash and full ZIP manifest must match the catalogue. Confirmation repeats the
fresh index/download verification: withdrawal, changed digest/metadata, corrupt
bytes, a changed installed target or missing consent cannot silently install a
different package.

Index schema 1 is `{ schemaVersion: 1, extensions: [...] }`. Each entry has
`manifest`, `description`, `digest` and `release: { tag, asset }`; unknown fields
and duplicate addon IDs are rejected. Limits are 128 entries and 256 KiB UTF-8.
Packages use the same existing ZIP/storage budgets and disabled-first policy.

Clients submit only the addon ID/digest; repository/tag/asset URLs are derived
from the validated index. Downloads allow only HTTPS `github.com` and its exact
public release CDN hosts `release-assets.githubusercontent.com` and
`objects.githubusercontent.com`, with at most three redirects and a 15-second
deadline. Credentials, nonstandard ports, arbitrary hosts/protocols, redirected
catalogues and oversized streamed bodies fail closed. Never send a GitHub token,
CodeNomad cookie, directory, session content or provider secret upstream.

The reviewed index is the sole integrity source. Removing an index entry blocks
only future online installation; installed copies and local ZIP installation remain.

## Checks

```sh
node --import tsx --test packages/server/src/panel-extensions/extension.test.ts
node --import tsx --test packages/server/src/panel-extensions/catalog.test.ts
node --import tsx --test packages/server/src/opencode/session-pruning/assets.test.ts packages/server/src/server/routes/panel-extension-assets.test.ts
node scripts/test-panel-extension-native.mjs # isolated Tauri: WebView2, WKWebView or WebKitGTK
node scripts/test-panel-extension-native.mjs --api2
node scripts/test-panel-extension-native.mjs --api3
node scripts/test-panel-extension-native.mjs --api4
node scripts/test-panel-extension-electron.mjs # real preload, createWindow webPreferences; Linux may add --no-sandbox
node --import tsx --test packages/server/src/forge/forge.test.ts packages/server/src/forge/work-item-branches.test.ts packages/server/src/server/routes/panel-extension-work-items.test.ts
node --conditions=browser --import tsx --test packages/ui/src/components/panel-extensions/work-items-channel.test.ts
node --conditions=browser --import tsx --test packages/ui/src/lib/backend-panel-extensions-routing.test.ts
node --import tsx --test packages/ui/src/components/panel-extensions/image-bounds.test.ts
node --import tsx --test packages/server/src/panel-extensions/api4.test.ts packages/server/src/server/routes/panel-extension-api4.test.ts packages/server/src/remote-control/panel-extension-remote.test.ts
node --conditions=browser --import tsx --test packages/ui/src/components/panel-extensions/composer-prefill.test.ts packages/ui/src/components/panel-extensions/api4-messages.test.ts
node scripts/run-session-pruning-native.mjs /absolute/path/to/opencode # isolated CLI/config/database
# from packages/ui:
node --import tsx --test tests/browser/panel-extensions.test.ts
node --import tsx --test tests/browser/panel-extension-api4.test.ts # real composer beside the real panel
```

Server checks cover format/permission/API validation, ZIP bounds/path attacks,
durable general activation, conservative legacy consent, replacement revocation,
concurrent changes and corrupt-state preservation. Catalogue checks cover SSRF/redirect/budget rejection, manifest/hash
verification, metadata-only discovery and withdrawn selections after warm reads.
Rendered tests use the real right panel, installer, routes and event dispatcher
for online browse/search/consent, offline fallback, incompatibility and lifecycle.
The native runners share `scripts/panel-extension-native-probe.mjs`: the frame is
built from `PANEL_EXTENSION_SANDBOX` and `panelExtensionDocument` (the real panel
must use that constant as its only sandbox), and must report `self.origin === "null"`,
an unreachable `parent.document`, no native line besides the host's positive
control, no request to the loopback leak counter (fetch, XHR, beacons, sockets,
event streams, workers, images, scripts, styles, fonts, media, frames, objects,
forms, popups) and exactly one port answer per declared method. Each run also hosts
the same frame with `allow-same-origin` added and with the CSP meta removed, and
fails unless the probe detects both.

The macOS (WKWebView) and Linux (WebKitGTK) runs are manual, on the macOS and
Ubuntu test VMs, after each change to the frame document, bridge, panel iframe or
desktop hosts. Each host needs a checkout of the change with `npm ci` and
`npx --no install-electron` (Electron's binary), the Node release pinned in
`.node-version`, Rust's `cargo` on `PATH` and Tauri 2's platform
prerequisites (Xcode Command Line Tools; WebKitGTK 4.1 and libsoup 3 development
packages). Both webviews need the desktop session of a logged-in user:

- **Ubuntu (GNOME Wayland)**: with the user logged in at the console, a shell over
  SSH reaches that session by exporting
  `WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/run/user/$(id -u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u)/bus XDG_SESSION_TYPE=wayland`,
  then runs `node scripts/test-panel-extension-native.mjs` with no option and with
  `--api2`, `--api3` and `--api4`, and `node scripts/test-panel-extension-electron.mjs`.
  Electron's OS sandbox needs `node_modules/electron/dist/chrome-sandbox` owned by
  root with mode 4755; otherwise Electron refuses to start, and
  `--no-sandbox` runs the probe without that OS layer.
- **macOS**: log in to the desktop at the VM console (after resuming, correct the
  clock with `sudo sntp -sS time.apple.com`), open Terminal in that session, and run
  the same five commands. Over SSH without a desktop login the WKWebView host
  never loads its page and the runner fails on its 60-second limit.

A run counts only when every command prints its summary and exits 0; record the
host, OS version and each summary's `real` line in the review.

## Agent conventions

- Right-panel customization (`packages/rune-app/src/shell/right_panel_customize.rs`) keeps Extensions below a separator in a disclosure collapsed on each popup opening. Expanding mounts one compact searchable list combining installed and online addons, deduplicated by ID; collapse, dismissal and inactive/instance changes dispose its requests and confirmations; never add separate list modes or a floating extension window. The per-addon checkbox above the disclosure is the sole activation control, including for disabled installed addons; never add a manager switch or a per-window visibility gate. Reset changes built-in layout only, never addon consent. Keep metadata on hover/focus and technical consent details folded; retain explicit trust and digest-bound replacement/removal. Installation and activation are profile-wide.
- The native Rune panel extension runtime is the PsychoScript panel script engine in `crates/codenomad-panel-script` (`src/lib.rs`, built on `rune-psychoscript` and `rune_theme_codenomad::panel_script`), hosted in `packages/rune-app/src/panel_scripts/` and backed by `packages/server-rs/src/extensions/scripts.rs`.
- The official Rune panel script catalogue is `catalog.json` in `NeuralNomadsAI/CodeNomad-Panels`; the HTML catalogue stays in `NeuralNomadsAI/CodeNomad-Extensions`; metadata discovery never downloads author code. Inspect/install revalidate the exact index, manifest and SHA-256 digest and use bounded credential-free HTTPS GitHub release downloads (`github.com`, `release-assets.githubusercontent.com`, `objects.githubusercontent.com`), never client-provided URLs. Install or replacement revokes activation.
- Never grant panel scripts ambient filesystem, network or OpenCode access: every capability is gated by its manifest permission and exposed exclusively through `require("@codenomad")` and server-side `/api/panel-scripts/{id}/call` validation.

## Rune panel scripts

PsychoScript (JavaScript/TypeScript) panel scripts are the native right-panel extension runtime for Rune (`crates/codenomad-panel-script/src/lib.rs`, `packages/rune-app/src/panel_scripts/`, `packages/server-rs/src/extensions/scripts.rs`).

### Package layout and limits

A Rune panel script ZIP contains `manifest.json` (`apiVersion: 1`, <= 4 KiB), one entry module (`init.js`, `init.ts`, `init.jsx`, or `init.tsx`), and up to 15 additional root script/JSON modules (16 modules total, matching `^[a-z][a-z0-9_-]{0,39}\.(?:js|ts|jsx|tsx|json)A Rune panel script ZIP contains `manifest.json` (`apiVersion: 1`, <= 4 KiB), one entry module (`init.js`, `init.ts`, `init.jsx`, or `init.tsx`), and up to 15 additional root script/JSON modules (16 modules total, matching ). A package holding `opencode.agents` also carries at least one OpenCode agent (`opencode/agents/<id>.md`) or skill (`opencode/skills/<id>/SKILL.md`), plus their notices (`opencode/<name>.md|.txt`), within the same 16-file budget; the panel's sources never include them. Both the ZIP and the total expanded content are bounded to 2 MiB; the profile store (`panel-scripts.json`, locked with `panel-scripts.lock`, separate from HTML `panel-extensions/`) is capped at 16 MiB.

### Permissions and `@codenomad` API

A manifest must include `session.context` and may request any unique subset of the finite permissions enforced by both `crates/codenomad-panel-script/src/lib.rs` and `packages/server-rs/src/extensions/scripts.rs`:

| Permission | `@codenomad` methods |
|---|---|
| `session.context` | `codenomad.context()` (session ID, locale, appearance) |
| `session.images.read` | `codenomad.images.status`, `codenomad.images.list` |
| `session.images.prompts` | Image prompt metadata returned with image reads |
| `composer.prefill` | `codenomad.composer.prefill` |
| `images.conversation` | `codenomad.conversation.status`, `codenomad.conversation.open`, `codenomad.conversation.startNew` |
| `opencode.agents` | none: while enabled, the package's OpenCode agents and skills are added to OpenCode (the user's own of the same id win) |
| `panel.preferences` | `codenomad.preferences.get`, `codenomad.preferences.set` (4 KiB limit) |
| `repository.workItems.read` | `codenomad.workItems.list({ kind, query, page })` → `{ status, repository, items, page, total, hasMore }` or `{ status: "unavailable", reason }`; `codenomad.workItems.open({ kind, number, repository })` opens the item's page if `"host/path"` still matches the checkout's repository |
| `repository.worktrees.read` (requires `repository.workItems.read`) | `codenomad.worktrees.list()` → `{ repository, links }`, with up to 200 `{ kind, number, branch, worktree, current }` links for the given `"host/path"`; `codenomad.worktrees.changed` signals an inventory change |
| `repository.worktrees.write` (requires `repository.worktrees.read`) | `codenomad.worktrees.open({ kind, number, repository })` asks for confirmation in the native window, then creates or reuses the item's worktree and moves the conversation family |
| `panel.notes` | `codenomad.notes.get()` → `{ note }`, `note` being `{ text, revision }` or `null`; `notes.set({ text, revision, sessionID? })` → `{ status: "saved", revision }`, `{ status: "conflict", note }`, `too-large`, `full` or `no-session`; `notes.list(cursor?)` → `{ notes: [{ sessionID, title, text, revision, updated, orphan }], cursor }`; `notes.delete({ sessionID, revision })` → `deleted` or `conflict`; `notes.open(sessionID)` → `{ opened }`; `notes.changed` (a signal) |

Notes (`extensions/script_notes.rs`) are one per conversation, filed by the project's [agent-memory identity](AGENT_MEMORY.md) of the displayed conversation's folder (else the workspace's), in `panel-script-notes/<id>/<project>.json` beside the store: up to 256 notes, 32 KiB per note and 9 MiB of encoded JSON per project. A missing `notes.get` response means unavailable. `notes.set` defaults to the displayed conversation; a deferred draft may name another conversation owned by the workspace with the same project identity. A write takes the store lock, checks the caller's revision and issues a greater one than any the project issued, deleted notes' included; empty text deletes. Each write publishes `storage.stateChanged` with owner `panelScriptNotes` and the package id, and Rune fires `notes.changed` in that package's docked and floating panels. `notes.open` shows a conversation only when it has a note here and still belongs to this project. Disabling or replacing the package keeps its notes; removing it deletes them.

Backend calls (`POST /api/panel-scripts/{id}/call`) enforce a 19-second timeout (`CALL_TIMEOUT`), verify the installed digest and enabled state, and reject any method outside the script's declared permissions.

Beside `@rune/ui`, CodeNomad adds themed elements: `ui.button(label, { onPress, disabled })`, `ui.choice({ label, options, selected, onChange })` (0-based), `ui.field({ key, value, label, placeholder, rows, disabled, onChange })`, and with their permissions `ui.image(...)` and `ui.viewport(...)`. A field shows `value` and keeps its own text, caret and undo history in the application's state (`Fields`, under the panel's id and the field's `key`); `onChange({ text })` follows each edit. A new `value` replaces the text unless it is the text already typed, so echoing an edit back keeps the caret.

### Inspection, installation and `panel.html` migration path

- **Local ZIP inspection (`POST /api/panel-scripts/inspect`)**: `packages/rune-app/src/panel_scripts/import.rs` picks a `.zip` file (`application/zip` on Android), uploads the bytes for in-memory parsing without extracting paths or running code, and displays the manifest, permissions and SHA-256 digest for explicit user review.
- **Installation (`POST /api/panel-scripts`)**: receives the reviewed bytes, digest, observed installed digest (or `null`) and explicit acknowledgement. New or replaced scripts start disabled.
- **Catalogue (`GET /api/panel-scripts/catalog`, `POST /api/panel-scripts/catalog/install`)**: resolves official Rune releases from `NeuralNomadsAI/CodeNomad-Panels` (`catalog.json`), verifying release name, manifest and digest before persisting.
- **Existing `panel.html` installs**: Rune neither lists nor migrates them; their stores, grants, preferences and notes stay untouched. A package this version cannot run (a newer one, or Luau) stays hidden in `panel-scripts.json` until one of the same id replaces it.
- **Host support**: Rune Web can select, inspect, review and install packages on its connected backend (`GET/POST /api/panel-scripts`, `POST /api/panel-scripts/inspect`, `GET/POST /api/panel-scripts/catalog*`, `GET/PATCH/DELETE /api/panel-scripts/{id}`); script activation and PsychoScript execution run on the native Rune host (`GET /api/panel-scripts/{id}/sources`, `POST /api/panel-scripts/{id}/call`).
