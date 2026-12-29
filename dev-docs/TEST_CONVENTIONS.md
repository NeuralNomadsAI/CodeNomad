# Test conventions

For asynchronous changes, start with the [transition map](TRANSITIONS.md). When the owner, decision or regression fixture changes, update the relevant guide and its pointers in the same change.

Before adding a new qualification driver, browser probe or standalone test harness, read the documents that record the project's test methods — [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md), [`scripts/rune/web-README.md`](../scripts/rune/web-README.md) and [Contributing](../CONTRIBUTING.md) — and reuse an established method when it fits. Introduce new test infrastructure only when the existing methods do not cover the case.

Document new drivers, probes and standalone test harnesses in those method documents in the same change so contributors and agents can discover and reuse them.

For tests that deliberately fail a subprocess, keep its diagnostic available
to the assertion. The [Android packaging test](../scripts/rune/bundle-android.test.mjs)
captures the rejected icon error on `stderr`. The
[native runner test](../scripts/native-fixture-diagnostics.test.mjs)
checks the exception in the [child receipt](NATIVE_FIXTURES.md#when-a-fixture-child-exits-zero-with-malformed-jsonl)
and omits `GITHUB_ACTIONS` for that child so Bun leaves workflow annotations
to the parent test.

## An iOS run ends before the simulator tests

Check the job annotation and the last completed step in the
[iOS workflow](../.github/workflows/rune-ios.yml). A job without a runner
has an empty step list. A successful **Bundle** still leaves simulator
startup, unit tests and the connected journey to verify.

On `dev`, [iOS](../.github/workflows/rune-ios.yml),
[Android](../.github/workflows/rune-android.yml) and
[native checks](../.github/workflows/rune-native.yml) each keep their active
run. Within each [concurrency group](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency),
the next queued run replaces the pending one. Check the commit of the run
that reached the simulator. On `rune/ios-**`, a new run on the same branch
can also cancel the active one.

The [connected journey](../scripts/rune/ios-sim-e2e.mjs) opens a preview
in `ses_short`, then [edits and captures it behind another tab](../scripts/rune/mobile-preview.mjs).
Check `preview-hidden.png` for the green page with `Field 42`, one click
and one wheel. Compare it with the page in `preview-returned.png`.
In the `motion` lines, the two idle reads should show the same counter.
Check `Choice 2 Paint 1` before returning: a green background alone only
proves that the click handler ran. Compare the WebKit process counters
as described in [mobile qualification](../scripts/rune/QUALIFICATION.md#aperçu-masqué-sur-téléphone).
The [fixture](../packages/rune-app/fixtures/preview-agent.mjs)
supplies browser commands through the server; the app supplies the image.

The reader stage restores a project file and
[switches between HTML and source](../scripts/rune/mobile-html.mjs).
If the reader is present but looks empty, compare `html-source.png` with
`html-rendered.png` in the `rune-ios` artifact. The native page draws above
the application canvas. A release notification hides native views;
the simulator dismisses it before checking the page. Check the simulator
capture for “Script ran”.

## A native job stops during restoration

Check the [headless job](../.github/workflows/rune-native.yml) annotation
and step times. Its two-hour limit covers setup, native and WebAssembly
builds, tests and restoration together. If the job reaches that limit,
compare the time left when restoration started with a completed run on
the same OS. Use the last fixture result to identify the first unchecked
case. With an empty step list, check whether GitHub assigned a runner.

On Windows the [launcher](../packages/rune-app/fixtures/launcher-fixture.mjs)
runs three family moves. Find the profile's `proof.json` in the native
artifact. Read `result` first, then `placement.mode`, `placement.moves`
and `placement.client`. Both `normal` and `busy` issue one native move.
In `busy`, the [client](../packages/rune-app/tests/probes/git_panel.rs)
must see a refusal, keep the original checkout available and choose the
destination again. In `ambiguous`, the second move attempts a
[rollback](WORKTREE_SESSION_PLACEMENT.md#moving-a-split-family-across-worktrees).
`unconfirmed: true` describes the hold the probe exercised. It verifies
that a fresh check lifts the hold before printing the proof. All three
cases require the draft to survive and zero prompts.

## Diagnosing a slow cold session switch

The [native workflow](../.github/workflows/rune-native.yml) runs the timed
[cold switch case](../packages/rune-app/src/launcher/cold_switch_tests/cold_open.rs)
alone on each desktop platform. The clock starts before selecting `ses-b`
and stops when the accessibility tree contains its first transcript.
The 400 ms limit includes scheduling, local HTTP and frame construction.

Compare the elapsed time with the [request trace](../packages/rune-app/src/launcher/cold_switch_tests.rs).
The history window must start before placement finishes. The active reader
must reuse that window, with zero repeat workspace catalog reads. A slow
sample and a duplicate read need separate investigations. For the case
where the stream stays closed, follow `cold_switch_can_paint_while_the_stream_is_still_opening`
in [`cold_open.rs`](../packages/rune-app/src/launcher/cold_switch_tests/cold_open.rs).

`window-response` marks the start of the reply. A switch can cancel a
window, outline or [fast tail](SESSION_HISTORY_NAVIGATION.md#cold-session-selection-and-fast-tail)
read while the [fixture writes the body](../packages/rune-app/src/files/test_http.rs).
In the timed case, `ses-b` must show `First cold transcript`
and its reader must leave the provisional state. For the deliberately held
reads, compare `cancelled-window` and `cancelled-outline` with the end of
the next placement check. Each socket must close first.

When a [reopened conversation](../packages/rune-app/src/launcher/session_switch_ux_tests/record_after_rebind.rs)
lands on the next message, compare the bookmark on disk with the row on screen.
The [switch fixture](../packages/rune-app/src/launcher/session_switch_ux_tests.rs)
answers permission receipt reads with `{"receipts":[]}`. A malformed page adds
a [retry control](../packages/rune-app/src/chat/receipts/view.rs) to the assistant
row, changing its height between reads.

## Checking the synthetic OpenCode request log

The [Android server fixture test](../packages/rune-app/fixtures/android-native-serve.test.mjs)
checks each HTTP response, then waits up to two seconds for all seven
status and path pairs. The [synthetic endpoint](../packages/rune-app/fixtures/synthetic-opencode.mjs)
appends each line asynchronously. The final `200 GET /api/location` can
appear before the earlier `400 POST /api/session/ses_short/prompt`.
Compare complete lines: a rejected session creation and a rejected prompt
share the prefix `400 POST /api/session`.

If session lookups start returning `500` while a synthetic reply streams,
check [the fixture database](../packages/rune-app/fixtures/fixture-database.mjs).
WAL lets the server finish reading a page while the fixture commits the
next one. The Android server fixture test holds that read open, then
checks that a failed copy leaves the last page intact and the next
write can succeed.

## Diagnosing a native WebKit input failure

The [native probe](../scripts/rune/QUALIFICATION.md#gestes-dans-les-aperçus-webkit)
exercises the macOS and Linux adapters on the same form. For `Timeout: load`,
check the [fixture listener](../crates/codenomad-desktop-webview/examples/webkit-input/guest.rs).
Both listeners log a socket that cannot take a read timeout and continue
accepting connections. After load, compare `clicks`, `painted` and `inner`.
If `inner` reaches 120 but `painted` trails `clicks`, check the hidden
view's frame clock. On macOS, the [probe's event loop](../crates/codenomad-desktop-webview/examples/webkit-input/macos.rs)
must dispatch AppKit events so WebKit sees the window's occlusion change.
A changed `outer` points to the coordinates sent to the view.

## Diagnosing a Chromium preview failure

The [native workflow](../.github/workflows/rune-native.yml) groups two suites
under **Run preview and automation tests**. Use the failing file and
the first failed assertion to choose a reproduction. With the repository's Bun
and Playwright Chromium and WebKit installed, run the matching command from the root:

```sh
bun test --timeout 60000 ./packages/server-rs/src/previews/runtime.test.mjs
bun test --timeout 60000 ./crates/codenomad-desktop-webview/page/native-programs.test.ts
```

- The [preview runtime suite](../packages/server-rs/src/previews/runtime.test.mjs)
  injects `runtime.html` into controlled pages. In the Back cases, distinguish
  a failure to observe `traverse`, a missing `load`, a wrong `reload` flag and
  a mismatch between the two visit signals. The case sets a 15-second test
  timeout and a 3-second Playwright page default. On a timeout waiting for the
  next `load`, compare the guest's input, requests and navigation commit
  with the wrapper's visit signals. Both frames fit the controls without
  scrolling. After `traverse`, Chromium can still send pointer events to
  the wrapper's iframe element. The fixture moves the pointer until the
  guest target matches `:hover`, then clicks once. A hover timeout puts
  the failure before activation. For `#save`, look for `pointerdown`, `click` and `submit`;
  `#save-link` goes straight from `click` to the save. Both issue
  `POST .../save` before navigating to `.../next`. A commit with both
  signals shifts the investigation to delivery of the incoming document's
  `load` and the wrapper's wait. The wrapper snapshot is taken after failure
  and can include a late result.
- The [page program suite](../crates/codenomad-desktop-webview/page/native-programs.test.ts)
  runs the shipped automation programs on offline pages. The `cdp` and
  `webkit` labels identify the program under test. The field insertion case
  names the actual browser too: Chromium on all runners and WebKit on Linux.
  `domTest` skips a case when its browser is absent. Check the executed count
  and exercise the native hosts separately.

For native popup ownership, focus or renderer transfer, follow the
[desktop host checks](BROWSER_AUTOMATION.md#focused-validation) separately.
