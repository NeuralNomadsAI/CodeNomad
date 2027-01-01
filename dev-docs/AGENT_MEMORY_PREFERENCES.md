# Agent memory in Preferences

Part of [AGENT_MEMORY.md](AGENT_MEMORY.md).

## Preferences review, editing and badges

Rune's **General → Memory** (`packages/rune-app/src/settings/memory.rs` and `packages/rune-app/src/settings/memory/`) binds settings and review to the owning backend. With Memory enabled, **About you** selects global memory; an authorized project adds its scope. The **Entries** summary shows the count and scope limit as `{count}/{limit}`, alongside review badges. An empty scope shows **No memories yet** after a successful read. The editor shows **Excluded from agent context** for flagged entries, which remain editable under the usual write checks. Save uses the displayed revision. **Forget** submits the entry shown for confirmation only if the review still matches its target, namespace, ID and revision. An unchanged refresh preserves consent; a changed entry blocks deletion. Authority changes fence late results, and conflicts preserve edits for review or reload.

Memory and **Tidy up** use the owning backend.

`packages/rune-app/src/settings/memory/seen.rs` records the successful read's `observedAt` while Entries is expanded, including when opening Entries displays a snapshot fetched while folded. The consultation mark is keyed by backend and namespace and advances monotonically in the native preference store or Web local storage. A visit keeps the prior mark as its baseline across refreshes. An entry shows **New** if its creation is after that baseline, or **Modified** if only its update is after the baseline. Flagged entries retain **Needs review**.

The disclosure starts folded and renders rows when expanded. Its summary repeats **New**, **Modified** and **Needs review** badges from the rows. Failed reads leave the previous consultation mark intact and report a retryable error. The editor asks for confirmation on explicit dismissal of a draft with unsaved edits or on reload of a conflicting entry. The native and embedded Preferences close flows also prompt for an unsaved memory draft after checking configuration and palette drafts. A backend owner change resets the editor immediately, including any unsaved edits (`packages/rune-app/src/settings/memory/editor.rs`). Review reads revalidate backend identity across asynchronous work. `memory.changed` and connection recovery invalidate the relevant review.

If transport or backend verification is lost, Rune retains the last verified snapshot and open drafts in state. **Entries** is read-only while Preferences can retry and the selected scope is available, and hidden when reauthentication is required. In Project scope, an offline target hides **Entries** and shows **Memory is unavailable.** while retaining the snapshot and draft. Reauthentication to the same server and scope keeps the draft and refreshes the snapshot to confirm revisions.

### When does General read the Memory setting?

If `GET /api/memory/settings` appears while another section is opening,
compare three paths through Preferences:

- **Poll only.** In the [Missions fixture](../packages/rune-app/src/settings/preferences/tests/missions.rs),
  `make_window` constructs the window and `tick` polls it without running
  `setup`. `settle_meta` expects `GET /api/meta` first. The default General
  selection leaves Memory hidden and `memory_deferred` clear.
- **Open Servers.** In the [desktop fixture](../packages/rune-app/src/settings/view/tests/mobile_responsive.rs),
  [`setup`](../packages/rune-app/src/settings/view/lifecycle.rs) sets
  `memory_deferred` while General waits for the [host check](COMMAND_PALETTE.md#why-did-preferences-open-on-general-instead-of-servers).
  Expect one read each for metadata, Config and State, in any order.
  Entering Servers clears the flag and keeps Memory hidden.
- **Cancel closing.** In the [inline fixture](../packages/rune-app/src/settings/web_tests/navigation_and_drafts.rs),
  request Config Files from a closed panel and create a palette while
  waiting. The first **Escape** cancels the pending navigation and asks
  about the draft. Memory stays hidden. The second **Escape** dismisses
  the confirmation and leaves General open with Memory visible.

[`sync_general_memory`](../packages/rune-app/src/settings/web/navigation.rs)
consumes the deferred flag once General can show Memory again.
[`restore_general_memory`](../packages/rune-app/src/settings/connection.rs)
skips already visible settings. On a new visit,
[`Setting::show`](../packages/rune-app/src/settings/memory.rs) marks the
setting for refresh. With a verified connection and no pending write or
request in flight, `Setting::poll` can then start the read.

### Why did Save report a read error?

Check which operation reached `/api/memory`. Both `list` and `save` use POST.
[`Action::Write`](../packages/rune-app/src/settings/memory/review/actions.rs)
queues the edit with the current Preferences authority. If the list becomes
stale before dispatch, [the review](../packages/rune-app/src/settings/memory/review/sync.rs)
refreshes it before deciding whether to send `save`.

In the [pre-write refresh test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
the user submits `Updated text` for `entry-1`. The `list` request returns
503 with `code: "unreadable"`. The cached revision still matches, so the
[editor](../packages/rune-app/src/settings/memory/editor.rs) keeps the draft,
leaves the busy state and shows **Memory cannot be read.** Save stays
disabled until the entry is writable again.

A successful refresh that finds a different revision triggers a conflict.
If `save` reached the server and its reply was lost, check the fresh list
against the submitted fields as described below.

### Did the memory change survive a lost reply?

Follow the two [Preferences tests](../packages/rune-app/src/settings/preferences/tests/memory.rs)
that drop the HTTP response after receiving the write. In both, the
[review](../packages/rune-app/src/settings/memory/review/sync.rs) records an
`Uncertain` outcome, checks the session directory again and fetches the list.
[`confirmed_by`](../packages/rune-app/src/settings/memory/review.rs) first
checks the server, scope, project context and `scopeKey`.

- **Save.** The entry at `/repo` changes from `Before` to `After`. The
  [editor](../packages/rune-app/src/settings/memory/editor.rs) stays submitted
  [during the read](../packages/rune-app/src/settings/memory/review/actions.rs).
  The same ID now has a different revision and exactly the submitted title,
  type and text. The review confirms the save and the editor closes without
  a discard prompt. If the same target returns mismatched fields, the editor
  keeps the draft and shows the error.
- **Forget.** An absent ID confirms deletion only in the original namespace.
  Here the Git remote changes while the directory remains `/repo`. The new
  `scopeKey` comes with an empty list. The [review panel](../packages/rune-app/src/settings/memory/review/view.rs)
  shows **No memories yet** while
  [native Preferences](../packages/rune-app/src/settings/preferences/drain.rs)
  still counts the deletion as unconfirmed.

### Did the Memory switch take effect?

In the [switch test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
two invalidations during the first `GET /api/memory/settings` produce one
follow-up read. Both return `enabled: false`. Turn Memory on and leave the
section before the `PUT` returns 503.

The [setting](../packages/rune-app/src/settings/memory.rs) finishes the
pending change even while hidden. With the same verified server and valid
authority, it reads the setting back once. `enabled: true` confirms the
choice. A later invalidation waits until the section becomes visible again.

## Cleanup sessions from Preferences

**Tidy up** captures the authorized project directory and selected scope, including for global memory, and asks for confirmation. Changing project or scope suspends the review, clears the confirmation and invalidates the cleanup token, revoking unsent consent. Cleanup requires enabled memory, a safe entry and a fresh `cleanupWritable` probe. The probe verifies the branch through Git, accepting loose and packed refs, creates and removes temporary files in required storage directories, and opens existing entries and the index for update while preserving bytes and history. Rune requires the fresh list's `cleanupDirectory` to match the captured directory before creating a session; recheck write authority again on actual mutations.

### Where did the cleanup conversation go?

The [confirmation handler](../packages/rune-app/src/settings/memory/review/actions.rs)
consumes consent once. Follow the [cleanup request](../packages/rune-app/src/settings/memory/cleanup.rs)
through three decisions:

1. **Create a session?** The client rereads the setting and the selected
   scope. In the [project change test](../packages/rune-app/src/settings/preferences/tests/memory.rs),
   the directory stays `/repo` but `scopeKey` changes. The request stops
   before the session creation POST.
2. **Send the prompt?** The [client](../crates/codenomad-client/src/settings/memory.rs)
   checks the returned session ID and Location. The app rechecks ownership
   and consent before sending. If a check fails after creation, look for the
   session in the project list. The prompt asks the agent to verify claims,
   edit only the chosen scope using fresh revisions, preserve external
   references and unverifiable claims, and report the results.
3. **Open the session?** A current `Prompted` result can request navigation
   even when delivery remains unconfirmed. [`choose_after`](../packages/rune-app/src/launcher/sessions/select.rs)
   respects a newer navigation, a pending selection or a pending history
   search destination. In the [navigation test](../packages/rune-app/src/launcher/session_switch_ux_tests/selection.rs),
   a pending `ses-warm` wins over `ses-other`; a later `ses-a` opens when
   the selection has settled and the navigation ticket still matches.

An unconfirmed attempt leaves **Tidy up** unavailable for that scope during
the current visit. Check the project's sessions before retrying. Leaving
General and returning starts a fresh visit.
