# Missions autonomy in OpenCode

Programmed Missions run in the OpenCode service while both Rune and its
CodeNomad backend are closed. Native Automations own scheduled wakes. The
[calendar tool](../packages/opencode-plugins/src/opencode/missions/mission-calendar-tool.ts)
uses the service's own authenticated Mission RPCs to create, start and observe
a one-time launch. See [calendar execution](MISSIONS.md#mission-calendar-tool).

[`desktop-plugin.ts`](../packages/opencode-plugins/src/opencode/missions/desktop-plugin.ts)
keeps Mission business handlers active while a backend lease or retained work
requires them. A calendar step can activate them without a backend, and a
durable registration marker lets an already running project resume registration
after OpenCode starts again. Prepared and paused one-time Missions wait for
Play. The [business tool hook](../packages/opencode-plugins/src/opencode/missions-plugin.ts)
removes the `mission_*` tools from model requests when the route is dormant.
Executors that use `route()` require an active route. Project reads via
`mission.inspect({ project })`, settings and the `control`, `configure` and
`delete` tools call the owning backend bridge directly and use its admission
checks. The
[native goal watchdog](../packages/opencode-plugins/src/opencode/missions/native-coordinator-goal.ts)
reconciles an opted-in coordinator's `/goal` across service restart. The
watchdog calls `codenomad.mission_goal_reconcile` every minute in
`ses_cn_goal_<projectToken>`. The tool requires that carrier session and native
unattended context. When the goal runtime is available, Missions activation
calls `reconcileProject(true)`
to include opted-in Missions without a saved goal record. Mission identity
and goal lifecycle remain separate records.

[`lifetime.ts`](../packages/opencode-plugins/src/opencode/missions/lifetime.ts)
retains the business route for work, pending receipts or uncertain journal
coverage. Hints can retain the route; release requires the authoritative
snapshot. A wake that needs the calendar's Mission RPCs retains the route for
those steps; an event check with no news can skip registration.

[`coordinator-goal.ts`](../packages/opencode-plugins/src/missions/coordinator-goal.ts)
arms a deterministic goal for Start, pauses/resumes the Mission-owned goal
with lifecycle control, and can clear an unfinished owned goal on Stop or
finalization. Deleting an active Mission tombstones its map. The native delete
RPC attempts to remove the watchdog record, and the watchdog drops records
for missing maps. The native goal can keep running after deletion.
Reconciliation stores its deduplication state at
`codenomad-missions/coordinator-goal-v1/<projectToken>/<missionID>`, outside
the Mission journal. Those writes leave the Mission revision and journal
capacity unchanged.
While the Mission runs, a completed native goal and its runtime record are
retained (reconciliation clears only `pausedByMissionAt` if set); when the
Mission reaches a terminal state, the completed native goal stays and the
runtime record is discarded. Restart
recovery allows one resume per identified dead boot and up to three per retained goal
record. Once terminal cleanup removes the record, a recovered Mission that arms
again starts a fresh counter. The runtime respects foreign goals and manual
clears. For a running Mission with an owned paused goal, `pausedByMissionAt`
takes precedence over the live pause reason. The marker is saved before the
native pause command and can survive a failed command. Without it, automatic
resume requires a restart pause.
On a Mission change, the plugin passes the control's `coordinatorGoalMission`
journal projection to the runtime. Reuse that projection for reconciliation;
the control returns a map only for a Mission with the goal option enabled.

Unattended assignments and report delivery use the native session's existing
environment and permissions. An owning backend supplies profile environment
and host-scoped controls through [backend routing](MISSIONS.md#backend-routing).
Keep autonomy in the service; never keep a CodeNomad backend alive to run a
Mission calendar or modify OpenCode to add a parallel scheduler.
