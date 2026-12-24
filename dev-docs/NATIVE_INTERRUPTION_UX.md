# Native interruption UX

Rune's non-modal dock is owned by `packages/rune-app/src/agent/`. It shows
the selected permission or native Form with its source and uses previous/next
controls only for multiple requests, clamped at either end. Request editors
retain partial answers while collapsed. Drafts for other conversations and
global Forms survive rapid conversation switches within the workspace, even
before fresh request snapshots arrive (`packages/rune-app/src/agent/drafts.rs`).
The composer keeps its draft; a short session stack scrolls to leave the
dock's controls reachable.

## Ownership and navigation

- Requests of the open conversation and its descendants can expand normally.
  Other conversations and sessionless project Forms have distinct textual
  provenance and start as compact previews. Expanding one stays in place;
  conversation-owned requests offer explicit source navigation. Opening a
  project badge selects the dock request without moving to its source.
- Explicit request selection stays in place while the request is pending.
  Automatic selection prefers the active conversation and its family over
  unrelated requests (`packages/rune-app/src/agent/actions.rs`).
- Native Forms project only typed metadata markers without retaining raw
  `metadata` JSON (`crates/codenomad-client/src/agent_api/decode.rs`).
  `Form.kind` is `Some(FormKind::Question)` only for session-owned Forms
  (`FormOwner::Session` or `FormOwner::OtherSession(_)`) whose `metadata.kind`
  equals `"question"` with verified tool provenance (`ToolSource` or valid
  `metadata.tool.{messageID,id}`), and `None` otherwise. `Form.infer_websearch`
  independently matches `metadata.kind == "websearch.provider"`.
- Collapse keeps the request open. Reply and cancel use the captured owning
  session or a global Form's exact native Location. Per-kind generations
  and settlement tombstones guard refreshes; a failed submission reads its
  owning scope before releasing an uncertain result. Never replay a reply
  automatically (`packages/rune-app/src/agent/forms_sync.rs`,
  `packages/rune-app/src/agent/permissions_sync.rs`,
  `crates/codenomad-client/src/agent_api/forms.rs`).
- The proxy checks the exact pending request before forwarding permission
  replies and session-scoped Form replies or cancellations. For global Form
  mutations, it verifies the owned Location and leaves pending-request
  validation to OpenCode. Permission decisions accept `once`, `always` or
  `reject` and an optional reason of up to 4,096 UTF-16 units. Interruption
  validates the optional boolean `resume`. The proxy
  rechecks session ownership before forwarding the reply. Receipt preparation
  uses the admitted pending snapshot and pins its original storage namespace.
  After a successful native reply, durable confirmation can fill an empty
  receipt slot or upgrade a `native` receipt with the same decision, even
  if the workspace closes. The snapshot must still exist. All other
  receipts stay as written, including `codenomad` and `yolo` receipts
  and conflicting native decisions.
  Only event emission requires the workspace record to remain current
  (`packages/server-rs/src/opencode_proxy/request.rs`,
  `packages/server-rs/src/opencode_proxy/mutation.rs`,
  `packages/server-rs/src/opencode_proxy/mutation/finalize.rs`,
  `packages/server-rs/src/sessions/receipts.rs`).
- For a paged permission diff, reaching the last page or successfully copying
  the full diff satisfies review. A change to the diff fingerprint resets review;
  asynchronous copy completion stays with its original review identity
  (`packages/rune-app/src/agent/permission_diff.rs`).
- Permission detail reads (`GET .../session/:session/permission/:id`) and
  summarized lists (`GET .../session/:session/permission` with
  `x-codenomad-permission-diff: summary-v1`) emit
  `x-codenomad-permission-review: v2`, forwarded across the multi-backend relay
  only for those exact session-scoped GET routes
  (`packages/server-rs/src/opencode_proxy/dispatch.rs`,
  `packages/server-rs/src/previews/backend/relay.rs`). The server strips
  unqualified metadata keys (including `metadata.input` and raw MCP arguments)
  from permission details and emits typed, bounded projections for two guarded
  categories (`crates/codenomad-client/src/agent_permissions/review_projection.rs`,
  `packages/server-rs/src/opencode/controls/review.rs`):
  - **Unattended automations** (`metadata.automation` + `metadata.unattended: true`):
    `name` (≤ 512 B), temporal `trigger` (`at` | `every` | `cron`, ≤ 256 B) with
    optional `tz` (≤ 128 B), and either exact `command` (≤ 256 KiB) or exact
    `code` (≤ 256 KiB) with declared `tools` (≤ 128 items, ≤ 256 B each).
  - **`artifact_publish`**: `title` (≤ 512 B), `provider` (≤ 256 B),
    `destination` (≤ 1,024 B), and `visibility` (`local` | `private` | `public`),
    requiring `resources` to equal `["{destination}:{visibility}"]` and optional
    `save` to be empty or equal to that exact target.
  List summaries defer guarded categories (`codenomadReviewDeferred: true`) for
  explicit detail consultation. Incomplete, ambiguous, over-ceiling, event-triggered,
  or extra-key guarded requests project as `codenomadReviewUnavailable: true`
  (`PermissionReviewDetail::Unavailable`), blocking `once`/`always` while
  preserving `reject` by exact `(session, id)`.

## Why does the dock ask to load details again?

Select `auto_1` in the [permission fixture](../packages/rune-app/src/agent/permission_diff/tests.rs).
Both its review and its diff are deferred. The ordinary `plain_1` diff
loads on selection. For `auto_1`, expand the dock, focus **Load details**
and press **Enter**.

1. The [view](../packages/rune-app/src/agent/permission_diff/permission_review.rs)
   captures the permission ID, owning session, ownership relative to the
   active session, summary and queue generation. The [read handler](../packages/rune-app/src/agent/permission_diff/detail_sync.rs)
   requires a live v2 request matching the displayed selection. The
   [worker](../packages/rune-app/src/agent/worker.rs) uses a cancellable
   read and wakes the permissions lane so a queued refresh can proceed.
2. `apply_permission_detail` checks the outstanding read ID, generation,
   session and selection again. The action, resources and `save` scope
   must match the summary. A failed read offers **Retry**. An incompatible
   projection shows **Permission details are unavailable.**
3. The fixture shows **Nightly backup**, `Cron 0 9 * * 1-5 (Europe/Paris)`,
   the code, `bash`, `read`, `write` and **Always Allow scope**. A publication
   shows title, provider, destination and visibility instead. The approval
   buttons open once a publication is displayed, or once the last page of an
   automation's command or code is reached or its full text copied
   (`detail_reviewed`).

### Where does focus go after Load details?

Follow `per_code` in the [focus fixture](../packages/rune-app/src/agent/permission_diff/tests.rs).
[`load_button`](../packages/rune-app/src/agent/permission_diff/permission_review.rs)
moves focus only when the detail request starts and the button still
holds focus. Compare these stops:

1. With `permissions_lane.trailing` set, press **Enter** on **Load details**.
   The [request handler](../packages/rune-app/src/agent/permission_diff/detail_sync.rs)
   declines the read. The button keeps keyboard focus and the worker
   queue stays empty.
2. Clear the pending refresh and click **Load details**. Focus moves to
   the [form header](../crates/rune-theme-codenomad/src/form_controls/fields.rs)
   without a keyboard focus ring. Press **Enter**, **Space** and **Ctrl+Enter**
   there. Each leaves the permission undecided.
3. Fail the read and activate **Retry** with **Enter**. The header now
   has visible keyboard focus and retains it when the code arrives.
   With just the `read` tool, **Tab** reaches **Copy code**.

Collapse and reopen the dock. Start another read, click the denial reason
field and type `x` before the response arrives. After `apply_permission_detail`,
check both `reasons["per_code"].focused` and the saved text: the field
still has focus and contains `x`.

### Switch tabs during a read

Follow `g1` in the [tab and paging fixtures](../packages/rune-app/src/agent/permission_diff/tests/purge_and_paging.rs).
[`Cache::park`](../packages/rune-app/src/workspace/cache.rs) temporarily
holds the tab during background work and preserves the displayed request.
Switching away through `Cache::take` calls `suspend_for_stash`. It cancels
the read, forgets the displayed identity and clears protected content.
When the tab returns, `g1` is deferred again. Its command and accompanying
diff stay absent even if the old result arrives. The ordinary diff, form
draft and typed denial reason survive.

Collapsing the dock, switching requests, refreshing the queue, losing
connectivity or scope, rejecting or replacing the request also clears
protected details. Keep them out of receipts, durable state, window titles,
logs and notifications.

### Check which text was copied

In `both_1`, advance the command to `CMD_END`. The diff still shows
`DIFF_START`. Each copy control copies its own full text. The
[paging state](../packages/rune-app/src/agent/permission_diff.rs) keeps
separate `PagedText` values for the automation and **Requested diff**,
using `Arc<str>` and pages of up to 10,000 UTF-16 units. NUL disables
copy. `PagedIdentity` includes the target session so reusing a request
ID in another session invalidates the old page and copy controls.

### Why does Tab reach Tools before Copy code?

Compare `per_code` with `per_keys` in the
[keyboard fixture](../packages/rune-app/src/agent/permission_diff/tests.rs).
The [review view](../packages/rune-app/src/agent/permission_diff/permission_review.rs)
lists up to eight tools inline. With 24 tools, `per_keys` gets a separate
**Tools** region. Like the diff, code and command panes, it uses
[`readable_tool_pane`](../crates/rune-theme-codenomad/src/tool_card.rs)
with a localized name and a height limit from `interruption::panel`.

1. Press **Tab** from the header. In **Tools**, **PageDown** advances
   the list, **End** reaches its last entry and **Home** returns to the top.
2. Tab through **Copy code** and **Next page** to **Code**. **PageDown**
   scrolls within the current page. **Down** advances further. Compare
   the offset and maximum in `a11y_scroll` after **End**, **PageUp** and
   **Home**. To change pages, activate **Next page**.
3. In `diff_keys`, tab from `permission-diff-next` to the region named
   **Requested diff · main.rs** for `src/main.rs`. **End** and **Home**
   move within the diff. From either source region, **Tab** reaches the
   denial reason. The fixture checks that scrolling sends no decision.

## Did a permission reply reach the server?

Start with the [dock fixture](../packages/rune-app/src/agent/shortcut_tests/diff_review.rs).
For a protected request, [`can_reply_permission`](../packages/rune-app/src/agent/actions.rs)
blocks `once` and `always` until its details are displayed and read, and
for good when they are `Unavailable`. With the owning session online and the
queue ready, **Deny** still sends `reject`. The approval examples below call
the client directly.

### Count the reply POSTs

Follow `per_art` and `per_auto` in the
[client fixtures](../crates/codenomad-client/src/agent_api/tests/permission_review_v2_tests.rs).
Both summaries in `ses_1` defer the details. Before approving,
[`Backend::agent_action`](../crates/codenomad-client/src/agent_api/actions.rs)
reads the owning session's queue again. It fetches detail for a deferred
diff or detail, an expected protected detail, or a list without `v2`.

| Change during review | Requests to `POST .../permission/:id/reply` |
|---|---|
| `per_art` changes from `github-gist:public` to `github-gist:private` on the detail read. | Zero. The reviewed destination and visibility must still match. |
| `per_auto` changes from 04:00 UTC daily to every minute. | Zero, even with identical code and tools. |
| Restore the original details. | One `always` for `per_art` with its exact `save` scope and one `once` for `per_auto`. |
| In the conflict fixture the server answers `409 permission_review_changed`. | One approval attempt. The client never replays it. The fixture's other POST is the rejection of `per_bad`. |

### Identify which check stopped approval

The client compares `action`, `resources`, `save`, `diff` and `detail`.
For `v2` it sends `x-codenomad-permission-review: v2` and a
[`v2:<sha256>` proof](../crates/codenomad-client/src/agent_permissions/review_projection.rs)
in `x-codenomad-permission-diff`, binding those fields to the session and
request ID. The [proxy](../packages/server-rs/src/opencode_proxy/mutation/finalize.rs)
checks the headers and [reads the live request](../packages/server-rs/src/opencode/controls.rs)
before forwarding. Compare the [server cases](../packages/server-rs/src/opencode/controls/review_tests.rs):
changing just the title of `per_art_1` with the same ID and diff gives
`409 permission_review_changed`. A `v1` or legacy approval of the original
protected request gives `409 permission_review_required`.

For a saved server, check the [relay fixture](../packages/server-rs/src/previews/backend/relay_tests.rs):
only a single `v2` response header on a session permission list or detail
GET passes through. In the client's `v1` case, `per_auto_stripped` looks
like an ordinary shell command in the list. The detail reveals an unattended
automation and stops approval. The ordinary `per_ord` edit still accepts
a `v1` diff proof; a changed diff yields `permission_diff_changed`.

For `reject`, the client skips the approval comparison. The proxy checks
the exact pending session and request through the
[denial reader](../packages/server-rs/src/opencode/controls/denial.rs).
Durable receipts exclude `metadata` and `save`.

## Replying to a native Form

An answer can reach OpenCode before the dock gets the HTTP response. When
debugging an apparent duplicate, count the reply POST separately from the
reads that refresh the dock. A new request can arrive during that same interval.

1. **Submit.** [`answer_form`](../packages/rune-app/src/agent/actions.rs) validates
   drafts and calls `act`. When unlocked, `act` bumps `forms_lane.generation` to
   `act_gen`, sets `forms_lane.busy = true`, and queues `PendingJob::Act` on the
   `form_mutations` [worker](../packages/rune-app/src/agent/worker.rs).
2. **Send.**
   [`agent_form_action`](../crates/codenomad-client/src/agent_api/actions.rs)
   re-reads the owning scope to verify the same `id`, `fields` schema and `kind`, then sends
   `POST .../form/:id/reply`. On 2xx, the worker emits `ActFormOutcome(Ok, act_gen)`.
   On an uncertain failure, follow the owning scope read (`ActFormSnapshot`)
   through [pending request recovery](SESSION_RECOVERY.md#pending-request-recovery-after-reconnect).
   HTTP 400 and 422 take the validation rejection path.
3. **Settle a successful reply.**
   [`handle_act_form_outcome`](../packages/rune-app/src/agent/forms_sync/mutations.rs)
   clears `busy`, tombstones and removes the form, and starts one `SessionForms` and
   one `GlobalForms` read via
   [`forms_sync.rs`](../packages/rune-app/src/agent/forms_sync.rs) at the current
   generation. If `act_gen` matches `forms_lane.generation`,
   `confirmed_forms_generation` advances and unlocks the dock.

- **SSE before HTTP.** `form.replied` arrives via
  [notifications](../crates/codenomad-client/src/stream/notifications.rs) and
  [workspace dispatch](../packages/rune-app/src/chat/events/workspace.rs), calling
  `resolve_request` / `refresh_settled_request`. While `busy` is true, it tombstones
  the ID, bumps `forms_lane.generation` to `sse_gen`, and marks both reads trailing.
  When `ActFormOutcome(Ok, act_gen)` runs in
  [`poll`](../packages/rune-app/src/agent/poll.rs), starting reads at `sse_gen`
  clears both trailing flags so one sweep runs. A newer SSE during an active read
  still queues one trailing pass.
- **Second request during reply.** `form.created` calls `notice_request` /
  `refresh_forms`, bumping `sse_gen != act_gen`. `ActFormOutcome(Ok, act_gen)` leaves
  `confirmed_forms_generation` behind `sse_gen`.
  [`forms_locked()`](../packages/rune-app/src/agent/mod.rs) stays true until
  the session read at `sse_gen` loads the new form. In the two-request
  fixture, `frm_2` then becomes the selected request.

Witnesses in
[`form_reply_dedup_tests.rs`](../packages/rune-app/src/agent/form_reply_dedup_tests.rs):

- `form_reply_after_in_flight_sse_dispatches_single_session_and_global_sweep`: SSE
  before HTTP, plus a later SSE during an active read.
- `concurrent_second_form_notice_during_reply_stays_locked_until_session_forms_loads_it`:
  a concurrent second form holds `forms_locked()` until loaded.
- `form_reply_sse_race_avoids_duplicate_workspace_sweep_end_to_end`: one
  `SessionForms`, one `worktrees`, and one `pending-requests` GET after POST.

For permission requests, trace [review of the exact patch](RUNE.md#reviewing-a-permission-patch)
before following the [decision receipt](#transcript-history).

### The same Form ID now describes a different request

The [client fixture](../crates/codenomad-client/src/agent_api/tests/form_decode_tests.rs)
keeps `frm_same`, session `ses_q`, title `Questions`, fields and answer
`{"q0":"A"}` constant. Only the metadata returned by the owning session
changes. Count requests to `POST .../form/frm_same/reply`:

| Answer prepared for | Live Form on recheck | Cumulative POSTs |
|---|---|---:|
| Question | `kind: "question"` with tool `msg_1` / `call_1` | 1 |
| Ordinary Form | Same verified Question | 1 |
| Question | Metadata removed | 1 |
| Question | `kind: "question"` alone, without tool provenance | 1 |
| Ordinary Form | Metadata removed | 2 |

If the count stays at one, inspect the [decoder](../crates/codenomad-client/src/agent_api/decode.rs)
before looking for a failed HTTP write. Both `agent_form_action` and
`agent_action` [compare the captured kind](../crates/codenomad-client/src/agent_api/actions.rs)
with the freshly decoded kind alongside the ID and fields. In the last
row the fixture submits a matching ordinary answer explicitly.

## Question choice keyboard shortcuts

[`question_keys`](../packages/rune-app/src/agent/question_keys/mod.rs) and its
[arrival guard](../packages/rune-app/src/agent/question_keys/guard.rs) provide
dock-local keyboard shortcuts for verified native Questions while leaving
permissions, Web Search provider Forms, global Forms and generic Forms on their
own controls. `is_question_form` gates solely on
[`Form::is_question()`](../crates/codenomad-client/src/agent_api/types.rs)
(`Form.kind == Some(FormKind::Question)`), session ownership, `!infer_websearch`
and supported choice-field safety (`string` or `multiselect` with an `options`
array, non-empty `key`, no `hidden` or `when`; `custom: false` is admitted for
closed choices).

- **Arrival guard (800 ms) and rendered fence.** `view()` and
  `form_panel` record the expanded request (either an `Rc<PermissionIdentity>`
  covering `id`, effective target session, `message`, `supported`, `can_save`,
  `tool` and `Permission::review()`, or an `Rc<FormIdentity>` covering `(id,
  owner, kind, infer_websearch, tool, title, fields)`) alongside
  `presentation_epoch`, `presented`, `shown_at` and `interacted` in
  `QuestionKeyGuard`. `forget_pending_request` clears any settled request's
  rendered identity. Every newly presented, replaced (including same-ID
  changes), scope-renewed or re-expanded request bumps `presentation_epoch` and
  mounts one zero-size
  `layout::layout_probe("question-arrival-{instance_id}-{epoch}")` via
  `Ui::presentation_probe` (keyed by active agent `instance_id` and monotonic
  epoch so swapping agent instances without an empty frame always fires
  `on_mount`, and `renew_scope` / `Cache::take` immediately call
  `clear_rendered_request()` to drop any `PermissionReviewDetail` and re-arm
  cached docks) whose `on_mount` marks the request `presented` (and stamps
  `tx.clock()` for Questions) once on the presentation frame, after Rune's
  pre-key route commit. Before running any
  dock keyboard decision, choice, cancel or submit shortcut, `dock_keys.rs`
  verifies that the currently selected request is `presented` and matches the
  observed identity (and fences composer focus), blocking stale keys and
  rescued button focus across `Question -> Permission`, `Question -> Form`,
  `Form -> Permission` or `Permission -> Permission` replacements until the
  frame mounts; the `reject`, `allow_always`, `allow_once`, `answer-question`
  and `cancel-question` action callbacks check the same `Rc` identity,
  presentation flag, open dock, active selection and scope so stale clicks or
  inherited activations cannot act before paint while deliberate shortcuts on
  Permissions and ordinary Forms stay immediate upon mount. For 800 ms after
  Question presentation, bare `Enter` (including on non-final Question fields), `Mod+Enter`, `Enter`/`Space` on `answer-question` and sole
  single-choice `1–9` are consumed without mutating, advancing, lifting the
  guard or falling through until the window elapses or the user interacts in the
  dock (pointer selection, arrow/Tab navigation, `Space` on choices,
  `Shift+Enter`, or editing the custom input including `Mod+V`/`X`/`Z`).
  Deliberate pointer clicks on a painted `answer-question` stay immediate.
  Keyboard submission requires an unlocked form, a fresh key press and
  no active IME composition or blocking overlay.
- **Digits `1–9`, `Enter` and `Mod+Enter`.** Dock dispatch in
  [`dock_keys.rs`](../packages/rune-app/src/agent/dock_keys.rs) reuses focus
  helpers in [`focus.rs`](../packages/rune-app/src/agent/focus.rs) and choice
  mutations in [`actions.rs`](../packages/rune-app/src/agent/actions.rs).
  Outside text inputs and command/alt/logo modifiers, `1–9` reads the unshifted
  physical digit row (`tx.physical_key()` via `physical_slot`) and logical
  `'1'..='9'`: it targets the focused field (or the sole field), submitting a
  single-choice sole question after the guard, advancing multi-question radios,
  toggling multiselects, and focusing `custom-{key}` on `n + 1` when `custom` is
  enabled. On a focused choice card (`focused_form_choice`), `Shift+Enter` selects or toggles
  without submitting, while bare `Enter` advances or submits on the last/only
  question only when every field has an answer (otherwise focusing the first
  unanswered field). Dock disclosures (`pending-toggle`,
  `pending-external-preview`) and other controls keep their native `Enter`
  activation, `Submit` keeps deliberate optional submission, `Mod+Enter` accepts
  `Ctrl+Enter` and macOS `Cmd+Enter` (`cmd + logo`) while rejecting standalone
  `logo` on Questions and Forms, and permission shortcuts stay unchanged.
- **Passive Question prompt Markdown.** When `is_question_form(form)` is true,
  [`form_view.rs`](../packages/rune-app/src/agent/form_view.rs) passes the raw
  non-blank field description (`raw_field_description`, preserving leading
  indentation and exact fallback text) through
  [`form_controls::question_prompt_markdown`](../crates/rune-theme-codenomad/src/form_controls/prompt_markdown.rs)
  with a length-prefixed per-`(form.id, field_key)` slot key. Plain prompts
  without likely Markdown delimiters and oversized prompts (> 30,000 bytes)
  short-circuit directly to selectable plain text without hashing or parsing;
  candidate prompts run one bounded `pulldown_cmark` admission pass and render
  via `markdown::hold_frame` (`rune::memo` keyed on `(appearance_key(), prompt)`,
  no global content cache) using shared `markdown::prose_style` and `TextRole`
  fonts with selectable plain-text copy (`copy_html(false)`), read-only tasks
  (`tasks_read_only`), no links or external loading, and disabled diagram/math
  renderers. Links, images, reference definitions, tables, raw HTML,
  conservative Kit-special delimiters (`|`, `[~]`, `$`, `\(`, `\[`), special or
  non-simple fence tags (`mermaid`, `math`, `latex`, `tex`, `diff`, `patch`, or
  any attribute/punctuation metadata), deep nesting, or prompts over 10,000
  UTF-16 units fall back to full untrimmed selectable plain text without
  truncation. Generic Forms stay plain text via `form_controls::question_prompt`.

### Does Enter add a line or submit the answer?

Follow `q-custom` in the [keyboard fixture](../packages/rune-app/src/agent/shortcut_tests/question_shortcuts.rs).
This verified Question has two choices and allows a custom answer.

1. Focus the `fast` choice and press **3**. `DigitPlan::JumpCustom`
   records an interaction and focuses **Mode · Custom answer**. Inside
   the editor, digits are text.
2. Type `alpha, beta`, press **Enter**, type `line 2`, then press
   **Shift+Enter**. Paste lines 3 through 8. The draft keeps the comma
   and normalizes the pasted CRLF between lines 3 and 4 to LF.
   The reply queue is still empty.
3. The [scalar field](../packages/rune-app/src/agent/form_view/scalar.rs)
   uses [`question_custom_textarea`](../crates/rune-theme-codenomad/src/form_controls/text_edit.rs).
   It grows from one to six lines, then scrolls internally to keep the
   caret on line 8 in view. **Tab** moves focus. The input budget is
   [20,480 UTF-16 units](../crates/rune-theme-codenomad/src/form_controls/clamp.rs).
4. Press **Ctrl+Enter**. `handle_preview_key` checks the submit shortcut
   before handing ordinary Enter to the editor. The fixture receives
   `Action::Answer` for `q-custom` with all eight lines in one `q0`
   string and `Some(FormKind::Question)`.

Compare the other inputs in that fixture:

| Request | Action | Result |
|---|---|---|
| `q-early` | Focus the prefilled editor and immediately press **Ctrl+Enter**. | The 800 ms guard consumes the shortcut. The text stays `prefilled` and the queue stays empty. |
| `q-early` | After the guard expires, start IME composition and press **Enter**, then **Ctrl+Enter**. | The draft and reply queue remain unchanged. |
| `q-multi` | Paste `one` and `two` on separate lines into **Targets · Other values**. | The [single-line field](../packages/rune-app/src/agent/form_view/multiselect.rs) holds `one two`. Use commas to separate values. |
| `f-plain` | Paste `a` and `b` on separate lines into the same scalar field shape with `kind: None`. | **Mode · Other values** holds `a b`. |

If the request changes while the editor is open, check the
[replacement and focus cases](../packages/rune-app/src/agent/shortcut_tests/question_guards.rs)
and [the final Form check](#the-same-form-id-now-describes-a-different-request).

## Pending recovery

`GET /api/workspaces/:id/pending-requests` uses
`packages/server-rs/src/sessions/pending.rs`.
The query requires at least one `directories` value; each
`optionalDirectories` value must also appear in `directories`.
Pending requests live in OpenCode's memory only, so
`packages/server-rs/src/sessions/pending/native.rs` reads them through
OpenCode's routes: `GET /api/debug/location` names the loaded Locations, then
`GET /api/form` and `GET /api/permission/request` list each loaded Location
whose directory was requested. A directory that is not loaded has empty queues
and is not asked, which would load it. A Location that closes between the two
steps is loaded again by its list reads. The loaded list omits `workspaceID`:
requests of an OpenCode workspace, whose conversations CodeNomad does not show,
are not listed.

All reads of an answer share a two-second deadline, 16 Locations at a time.
A directory is `error` with reason `unavailable` when one of its reads fails,
misses the deadline, answers for another Location, breaks the
`contracts/pending.json` shape or exceeds 1,024 Forms or permissions; other
directories keep their coverage. Two identical loaded rows (they differ by a
`workspaceID` the public routes omit) make the directory `not-owned`. The
whole answer is 503 when the loaded list cannot be read, more than 64
Locations match or the queues exceed 4 MiB.

The broker verifies registered-only checkout ownership, connection and deletion
scope before and after native I/O. Only validated directory reads establish
queue coverage for clearing pending requests. Fresh filesystem proof of a
missing or outside path can mark an optional historical candidate `excluded`,
leaving its queue uncovered. Indeterminate ownership is a directory error.
The broker rechecks the exclusion proof after native I/O and reports a
directory error if it changed. Missing required candidates and partial reads
preserve uncertainty. For its inventory-derived global Form scan, the client
uses the service directory where supplied and skips worktrees marked
`nestedFolderMissing` (`crates/codenomad-client/src/agent_api/forms.rs`).

`crates/codenomad-client/src/agent_api/pending_scan.rs` batches and rotates
worktree coverage, subdividing failed batches within time and concurrency
bounds; a 503 with code `timeout` ends the sweep instead of splitting. When
the route is unsupported (404, 405, 501 or `supported: false`),
the client's Form path tries ordinary scoped lists for up to 16 directories per
sweep; failed snapshots retain incomplete coverage. With no candidate inventory
it can make a best-effort default-scope Form read. These fallback reads supply
Form coverage. Rune keeps uncovered queues and form drafts and uses bounded
follow-ups for incomplete project scans.

### The dock is empty but the active tab still cannot close

After signing in again, follow the [active tab check](../packages/rune-app/src/workspace/state/tabs/close.rs)
to [`Ui::navigation_blocked`](../packages/rune-app/src/agent/mod.rs).
A dirty Form field or a nonempty denial reason can block closing even
when both request lists are empty.

In the [recovery tests](../packages/rune-app/src/agent/external_form_reconcile_tests.rs),
type `unfinished` in the child session's Form `q` or in the denial reason
for permission `p`. Both examples use `/wt/sub`.
[`reauthenticate` and `rebind`](../packages/rune-app/src/agent/session.rs)
retain the edit and its owner while clearing the lists.
For a conversation switch, trace the same owner and directory through
[`SavedDrafts`](../packages/rune-app/src/agent/drafts.rs).

Compare three results in [`apply_forms_with_authority`](../packages/rune-app/src/agent/forms_sync/apply.rs):

| What the scan returns | What happens to `unfinished` |
| --- | --- |
| An empty result for `/repo` | The edit still blocks closing. |
| The request returns in `/wt/sub` | The editor keeps the text. |
| A scan covering `/wt/sub` omits the request | The edit is removed and this block clears. |

Check which requests the scan covered. For a Form, a direct scan of the
[owning session](../crates/codenomad-client/src/agent_api/types.rs)
also counts. For the restored denial reason in this example, check
`external_permissions_known` and the saved directory against
`scanned_global_directories`. A Form-only read leaves the reason pending.

## Transcript history

The completed question card reads native input and `metadata.answers`
(`packages/rune-app/src/chat/tools/question.rs`). Durable permission receipts
are separate read-only annotations. Rune appends per-message receipts only
to assistant rows, outside tool rendering; the session-level disclosure holds
unanchored receipts. Message copy, search and speech use native message bodies
and parts, separate from the annotations
(`packages/rune-app/src/chat/reading/anchor.rs`).
Other Forms are presented through the request dock. Session questions also get a
card in [Direct](DIRECT_CHANNEL.md#answering-a-native-question).

`packages/server-rs/src/sessions/receipts.rs` stores snapshots and settlements
in atomic per-request records under `permission-receipts`. The namespace hashes
the backend OS tag, the native configuration discovery path (normalized on
Windows) and the Basic credential fingerprint. The stored request is limited
to request/session IDs, resources,
optional action and message, and optional source message/tool-call IDs.
Settlement adds decision, provenance, resolution time and an optional reason.
Keep raw native metadata and permission diffs out of the durable record.

A durable decision requires an observed native settlement event or a
CodeNomad-confirmed reply. A native event can create a minimal record with
`native` provenance before a request snapshot is available; a late snapshot
with an action can enrich it and anchor it to its source message when known.
Confirmed replies retain the submitted reason when present. Rune labels
`yolo` receipts **Automatic decision**
(`packages/rune-app/src/chat/receipts/view.rs`). Saved Always Allow rules
record policy; receipts identify the decision that settled a particular
request.

Stored text is capped at 4,096 UTF-16 units and resources at 64. Owned reads
scan up to 500 records to return up to 100 receipts per page; an empty page
may carry a cursor. Receipt removal requires an observed `session.deleted`
event with at least one recipient and a current native endpoint.

Reconnect enumerates loaded Locations, checks registered ownership and
captures snapshots only for requests still in the permission queues.
Receipts for deletions missed during disconnect remain on disk
(`packages/server-rs/src/sessions/receipts/recovery.rs`).

### Why did the decision count drop after switching tabs?

**Session permission decisions** counts the unanchored receipts currently
loaded in the [session disclosure](../packages/rune-app/src/chat/receipts/view.rs).
Follow `ses_fixture` in the [receipt tests](../packages/rune-app/src/chat/receipts/tests.rs):

1. The first `unanchored=true` read returns `one` and cursor `page-b`.
   **Load more decisions** follows that cursor and adds `two`. The count is 2.
2. Hide the tab. A [receipt change](../packages/rune-app/src/chat/events/workspace.rs)
   with `message: None` marks the session list dirty. The hidden tab
   consumes the event without starting a request.
3. Return to the conversation. The automatic read starts at page one,
   without a cursor. Both receipts remain visible until the response
   replaces the list with `one` and a new cursor, `page-c`. The count is 1.
4. Choose **Load more decisions** again. Only now does the client request
   `page-c`. The count returns to 2 and the next cursor is `page-d`.

On [reconnect](../packages/rune-app/src/chat/events/connection.rs) every
tracked scope becomes dirty. [`Receipts::poll`](../packages/rune-app/src/chat/receipts.rs)
discards results overtaken by invalidation and refreshes visible scopes
through the background read queue. An off-screen message can wait until
its row returns. First pages replace the list; subsequent pages append
previously unseen request IDs.

Check `next` even on an empty page. In the ten-page fixture `page-8`
returns no rows and points to `page-9`. Following that cursor adds
`receipt-128`, the 129th decision, and ends pagination.

## Conversation permissions

`GET`/`PUT /api/workspaces/:id/sessions/:sessionId/permission-mode` reads or
sets `{ mode: "autonomous" | "supervised" }` for the root of an owned
conversation family; a fork starts a separate family. A subagent response
includes `rootSessionID`. OpenCode evaluates and settles the session's ordered
native `permissions` rules for every client. CodeNomad sends explicit
decisions and manages only its own rule block.

**Status → Permissions** shows the resolved root's mode for the family,
including on a child. A mode change writes only that root. The buttons and
folded icon share the confirmed value. The panel reads on visible demand,
native `session.permissions` and reconnect, and coalesces invalidations.
Writes retain the last confirmed value while settling and use authoritative
readback. A failed read or disconnect revokes edit authority until recovery.
After a lost PUT acknowledgement, Rune reconciles with a GET even while the
panel is hidden. Never replay the PUT to settle it. If the GET fails,
ordinary sends stay blocked until readback succeeds. **Reload permissions**
schedules another GET
(`packages/rune-app/src/shell/status_permissions.rs`,
`packages/rune-app/src/composer/actions/send.rs`).

Supervised appends `ask` for `edit *` and `shell *`, then projects matching
configuration rules in native order, followed by the session's own matching
rules. Projection preserves `deny` and `ask` and converts `allow` to `ask`.
Home-relative configuration edit resources requiring native expansion fail
closed. Matching project Always Allow approvals can still settle an `ask`;
other actions retain their native rules.

The backend records an exact contiguous owned span and session identity.
An Autonomous write removes only that span. A fork that retains an inherited
Supervised block after removal returns `supervised`. For a fork with only an
unverified copied Supervised block, the change to Autonomous returns HTTP 409
`PERMISSION_BLOCK_UNVERIFIED` and preserves the native rules. An explicit
Supervised write may append a separately identifiable block. A verified root
fork copy can be rewritten or removed.
Child-copy verification checks the immediate parent or direct fork source;
a fork also requires that source untouched since the copy. Verification needs
neither Git nor an open project (the folder is then proven under the server's
root). The conversation's project must be the one OpenCode gives its folder,
except `"global"`, which the folder alone places; a `"global"` copy is verified
only in its source's folder.
Verified copies in children or unowned forks permit additive deny refreshes
while preserving the stored rules. A new child of an existing subagent can
therefore inherit that subagent's rules after the root's mode has changed
(`packages/server-rs/src/sessions/permission_mode/routes.rs`,
`packages/server-rs/src/sessions/permission_mode/observed.rs`).
Mode writes, refresh and proxy permission PATCH use a per-session lock and
fresh reads. The backend confirms a replacement only when a fresh native read
matches the entire intended array, including when the PATCH acknowledgement
is lost. A refresh records the old and proposed blocks before dispatch and
retains both until readback confirms the replacement. Independent native
clients can still write between the read and whole-array update
(`packages/server-rs/src/sessions/permission_mode/mod.rs`).
On `session.deleted`, the backend locks the session and removes its private
permission-mode records only after a live native session read returns a
404 with `SessionNotFoundError` and the matching `sessionID`
(`packages/server-rs/src/sessions/permission_mode/observed.rs`,
`packages/server-rs/src/opencode/mod.rs`).

CodeNomad refreshes known blocks before forwarding prompt, command or shell
sends, and, in open projects, after native connection, configuration or
permission events.
If it cannot identify an owned Supervised span, the send can proceed under
the existing native rules. A failed additive refresh on a fork also allows
the send to proceed if a fresh target read succeeds. Unchanged rules require
no write (`packages/server-rs/src/sessions/permission_mode/mod.rs`).

`ui.settings.newConversationPermissions` defaults to Autonomous and applies
to eligible root creation through the proxy
(`packages/server-rs/src/opencode_proxy/mutation/body.rs`) and the Images
broker. For Images Open/New, the fixed RPC helper supplies the Supervised
rules when configured (`packages/server-rs/src/sessions/pruning_panel.rs`).
Mission coordinator root sessions created by the bundled Missions plugin
(`packages/opencode-plugins/src/missions-v3/runtime.ts`) use
`MISSION_SESSION_PERMISSIONS` (`execute *` and `codenomad_mission_tick *`
allow rules in `packages/opencode-plugins/src/missions-v3/runtime-format.ts`),
independent of `ui.settings.newConversationPermissions`. Forks keep native
copied rules.
The ownership, projection and event code is in
`packages/server-rs/src/sessions/permission_mode/`.

## Saved project permission rules (read-only)

`GET /api/workspaces/:id/permission/saved[?directory=…]` reads the OpenCode
project's saved **Always Allow** rules even with no conversation selected.
The [server](../packages/server-rs/src/sessions/saved_permissions/mod.rs)
uses a dedicated route outside the generic proxy allowlist.
The route is admitted for remote `GET` requests in
`packages/server-rs/src/auth_types/catalog.rs` and returns `Cache-Control: no-store`.

### Does an empty list mean the project has no saved rules?

Check `projectId` alongside `items`. In the [server tests](../packages/server-rs/src/sessions/saved_permissions/tests.rs),
the first read returns `psv_1` for `edit` on `src/*`. The next read returns
`{"projectId":"proj_alpha","items":[]}`. Both reads identify the same
[native project](WORKTREE_SESSION_PLACEMENT.md#shared-model-explicit-user-choice),
which independent clones can share. An empty list describes that project.

Compare three outcomes before interpreting the result:

| What the server observed | Response | Client outcome |
|---|---|---|
| An ordinary folder without Git resolves to `dir_a1b2c3d4e5f6` in the fixture | `200`, including the `notes.md` rule | `SavedPermissions` with that `project_id` |
| The workspace closes during the read | `404` with `Workspace not found` | `WorkspaceUnavailable` |
| The native saved-rules endpoint returns `404`, `405` or `501` | `501` with `unsupported` | `Unavailable` |

The [client tests](../crates/codenomad-client/src/agent_api/tests/saved_permissions_tests.rs)
also cover a missing CodeNomad route: a plain `404 Not Found` maps to
`Unavailable`. Keep these errors distinct from a successful empty read.

### Checking the scope of a read

- Strict query parsing rejects empty `&` segments, malformed `%` escapes,
  invalid UTF-8, unknown/duplicate keys, or control characters (`400`), and
  rejects any `projectID`, `project`, or workspace override (`403`). Omitting
  `directory` targets the workspace root; supplying `directory` requires live
  ownership proof (`worktrees::owns_proof`) bounded by the 12 s route budget,
  principal cancellation, and workspace closure, and never falls back to the
  root on refusal.
- The server resolves the non-empty `project.id` from native `GET /api/location`
  for the admitted directory, verifies scoped canonical identity for `directory`,
  `project.directory`, and `project.canonical` (requiring shared Git common
  directory ownership whenever `project.directory` or `project.canonical`
  differs from the admitted checkout, plus Git project-ID consistency on linked
  worktrees), and passes that explicit `projectID` to `GET /api/permission/saved`
  (avoiding OpenCode's unfiltered listing when `projectID` is empty).
  An empty native ID fails with `502` and records zero requests to the
  saved-rules endpoint. The `"global"` ID lists like any other: its rules apply
  to the folder that resolves to it.
- Every returned row is validated against the resolved `project.id`; mixed or
  malformed rows fail the full request (`502`). Responses are capped at 2 MiB
  and 2,000 items (`413`, `code: "too_large"`), with no silent truncation.
  Upstream `404`/`405`/`501` maps to `501` (`code: "unsupported"`), distinct
  from `503` temporary unavailability and `404` `"Workspace not found"`.
  Post-I/O TOCTOU checks revalidate principal, native endpoint, workspace record,
  directory ownership proof, and any shared Git checkout ancestry before
  returning `{ projectId, items }`.
- [`Backend::saved_permissions`](../crates/codenomad-client/src/agent_api/saved_permissions.rs)
  accepts an optional directory. Inspect `classify_status` for HTTP failures
  and `decode_saved_permissions` for malformed successful responses.

### Moving a conversation while saved rules reload

Open **Status → Permissions → Always Allow rules**. In the
[launcher fixture](../packages/rune-app/src/shell/status_permissions/tests/saved_rules.rs),
the folded, idle section skips target resolution and sends no request.
Pressing **Enter** uses [`Launcher::project_backend`](../packages/rune-app/src/launcher/mod.rs)
to read `/api/workspaces/owned/permission/saved` without `directory`.
The `edit` rule for `src/*` appears even with no conversation selected.

Now follow `saved_rules_target_exact_worktree_cancel_on_fold_and_isolate_late_responses`
in the same file. The conversation `ses_wt` starts in `/repo/wt-feature`.

1. **Expand, fold, reopen.** The first GET includes the worktree directory.
   Folding the section disconnects that request. Reopening starts a new
   read and shows `psv_wt1`, the `shell` rule for `cargo test`.
2. **Choose Reload saved rules**, then change the conversation directory
   to `/repo/wt-next` while Git still points at `wt-feature`.
   [`session_checkout`](../packages/rune-app/src/git/binding.rs) requires
   matching server, connection, workspace, session and directory.
   [The view](../packages/rune-app/src/shell/status_permissions/saved.rs)
   shows loading in place of `psv_wt1` even before the next poll.
   `apply_poll` drops the old receiver and waits for Git to catch up.
3. **Check the next request.** It names `/repo/wt-next`. Both worktrees
   resolve to `proj_wt`. `BoundTarget::matches` compares the directory,
   backend URL, workspace and connection. Only `psv_wt2` (`edit` on
   `docs/*`) appears. A late reply to the abandoned reload cannot add
   `psv_stale`.

Pending selection or placement holds the read. A removed checkout shows
**Project is no longer available.** Never retry at the root on a mismatch,
removal or revoked connection. A failed read clears the displayed rules.
The [poller](../packages/rune-app/src/shell/status_permissions.rs) routes
`401` through `shell::handle_unauthorized`. `Forbidden` uses a generic
access-denied message. Keep failures distinct from a confirmed empty list.

Each request uses `Reads::visible` and `platform::reads::cancellable`.
The [virtualized list](../crates/rune-theme-codenomad/src/status_panel/saved_permissions.rs)
supports up to 2,000 rules, keyboard, touch and RTL. Reading rules leaves
the conversation's permission mode and its `settling()` state unchanged.

The [isolated Rust fixtures](NATIVE_FIXTURES.md#rust-server-fixtures) cover
permission routes, child and fork copies, and native events
(`test:native:session-permission-mode`), and receipt recovery at initial
attach, after a native SSE reconnect and after backend restart
(`test:native:permission-receipts`).

## Agent conventions

- Keep live request handling in the dock and stored decisions read-only in
  history. Preserve explicit provenance, draft and selection identities,
  bounded diff reads, and reachable footer actions.
- Reconcile against exact authoritative coverage. Never turn partial scans
  into empty queues, infer permission settlements from tool output or broaden
  recovery to every native Location.
