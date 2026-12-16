import { isDeepStrictEqual } from "node:util"
import type { Tool } from "@opencode/schema/tool"
import { activeRun } from "./autonomy"
import { evaluateConditions, type EventEvaluationResult } from "./events"
import {
  buildOpeningPrompt, dueCallers, isRunningShellPass, lastPassOutcome, matchesRegistrationName,
  oneShotDeadline, stripScheduleServerFields, type DueCaller,
} from "./runtime-helpers"
import {
  activeShellRuns, lifecycleBusy, pendingResume, withGoalControl, withMissionLifecycleLock, withScheduleActivity, withScheduleTickLock,
} from "./runtime-locks"
import {
  closeIdlePass, deliverLaunch, isScheduledPass, isShellPass, launchBudgetSpent, nextPassPlan,
  publishSpentCalendar, settleIdlePassLocked, settleUndeliveredLaunch,
  type IdlePassEnd, type ScheduleTickContext,
} from "./runtime-pass"
import {
  MISSION_SUMMARY_MAX, isTerminalMissionStatus, lastAdmittedRun, makeId, trimText,
  matchesDeferredTick, tickRuleKey, type DeferredTick, type MissionDocV3, type MissionRunV3, type MissionScheduleV3,
} from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

export {
  deliverLaunch, isScheduledPass, isShellPass, launchBudgetSpent, nextPassPlan,
  settleIdlePassLocked, settleUndeliveredLaunch,
  type IdlePassEnd, type ScheduleTickContext,
}

export type ScheduleTickCaller = Pick<Tool.Context, "sessionID" | "automation"> & { generation?: number }

export interface ScheduleTickResult {
  readonly outcome: "fired" | "skipped" | "waiting" | "failed" | "unread"
  readonly reason?: string
  readonly runID?: string
}

class ScheduleTickAbort extends Error {
  constructor(readonly reason: string) {
    super(reason)
  }
}

// A rename can refresh the stored rule key while a release is queued or
// verifying the session. Validate the stored binding and every decision field.
function currentDecision(doc: MissionDocV3, rule: MissionScheduleV3, observed: DeferredTick) {
  const saved = doc.deferredTicks?.find(t => t.runID === observed.runID)
  return saved && matchesDeferredTick(doc, rule, saved) && isDeepStrictEqual(saved, { ...observed, ruleKey: saved.ruleKey })
}

function assertScheduleRunnable(cur: MissionDocV3, scheduleID: string, now: number, deferred?: DeferredTick) {
  const sch = cur.schedules.find(s => s.id === scheduleID)
  if (!sch || !sch.enabled) throw new ScheduleTickAbort("schedule-disabled")
  if (cur.status === "paused" || isTerminalMissionStatus(cur.status)) {
    throw new ScheduleTickAbort(`mission-${cur.status}`)
  }
  if (deferred && !currentDecision(cur, sch, deferred)) {
    throw new ScheduleTickAbort("schedule-changed")
  }
  if (sch.trigger.type === "at") {
    if (sch.lastTickAt !== undefined && !deferred) throw new ScheduleTickAbort("already-consumed")
    const deadline = oneShotDeadline(sch)
    if (deadline === undefined || !(deadline <= now)) throw new ScheduleTickAbort("not-due")
  }
  return sch
}

function sameDefinition(a: MissionScheduleV3, b: MissionScheduleV3): boolean {
  return isDeepStrictEqual(stripScheduleServerFields(a), stripScheduleServerFields(b))
}

function sameRule(a: MissionScheduleV3, b: MissionScheduleV3): boolean {
  if (a.generation !== b.generation) return false
  if (a.name === b.name) return sameDefinition(a, b)
  // Only a retained countdown can keep its native name across a rename.
  return matchesRegistrationName(a, b.name) && a.automationID === b.automationID
    && a.oneShotDueAt === b.oneShotDueAt && sameDefinition(a, { ...b, name: a.name })
}

/** A rejected write may already have landed. Confirm the unique receipt under the lifecycle lock. */
async function writePass(
  store: MissionStoreV3, missionID: string, runID: string, status: MissionRunV3["status"],
  update: (mission: MissionDocV3) => MissionDocV3,
  suspended?: (mission: MissionDocV3) => MissionDocV3,
): Promise<MissionDocV3> {
  try {
    if (suspended) return await store.updateForTick(missionID, update, suspended)
    return await store.update(missionID, undefined, update)
  } catch (error) {
    if (error instanceof ScheduleTickAbort || error instanceof MissionStoreError) throw error
    const stored = await store.get(missionID)
    if (suspended && stored?.deferredTicks?.some(tick => tick.runID === runID)) return stored
    const run = stored?.runs.at(-1)
    if (!stored || run?.id !== runID) throw error
    if (run.status === status) return stored
    // Retry only the result write, never the command or its admission.
    if (run.status === "running" && status !== "running") return store.update(missionID, undefined, update)
    throw error
  }
}

function runningCoordinatorPass(mission: MissionDocV3) {
  const run = activeRun(mission)
  return mission.status === "running" && run && !run.shell ? run.id : undefined
}

export function runScheduleTick(
  ctx: ScheduleTickContext,
  missionID: string,
  scheduleID: string,
  caller?: ScheduleTickCaller,
): Promise<ScheduleTickResult> {
  const receivedAt = ctx.now()
  const origin = caller?.automation?.id
  // A newly created one-shot can leave inventory before its receipt is
  // published. Record explicit proof before waiting for that publication.
  const pending = caller && (origin || caller.generation !== undefined)
    ? { project: ctx.store.projectToken, mission: missionID, session: caller.sessionID, schedule: scheduleID, origin, generation: caller.generation, receivedAt }
    : undefined
  if (pending) dueCallers.add(pending)
  return withScheduleActivity<ScheduleTickResult>(ctx.store.projectToken, missionID, scheduleID, "tick", async current => {
    const mission = await ctx.store.get(missionID)
    if (caller && !mission) {
      throw new Error("codenomad.mission_tick must run inside the owning Mission session")
    }
    if (!mission) return { outcome: "skipped", reason: "mission-not-found" }
    // A native caller can precede its registration receipt. Check it under the lifecycle lock.
    // Anonymous ticks need an inventory snapshot before a preceding tick can clean it up.
    let calendar = mission
    let received = calendar.schedules.find(s => s.id === scheduleID)
    // Two-field actions identify only an intact historical schedule. A
    // replaced rule needs either its generation or the native registration ID.
    const generation = caller?.generation ?? (caller && !origin ? 0 : undefined)
    const matches = (rule: MissionScheduleV3) => (generation === undefined || generation === (rule.generation ?? 0))
      && (!origin || !rule.automationID || origin === rule.automationID)
    // A replacement may fire while its native create is still returning.
    // Keep the original receipt time and pass, and require the published identity.
    if ((!mission.sessionID || (caller && caller.sessionID !== mission.sessionID) || !received || !matches(received)
      || mission.status === "paused" || isTerminalMissionStatus(mission.status))
      && (origin || caller?.generation !== undefined) && lifecycleBusy(ctx.store.projectToken, missionID)) {
      const published = await withMissionLifecycleLock(ctx.store.projectToken, missionID, () => ctx.store.get(missionID, true))
      // Migration can replace a deleted conversation. Only the newly
      // published session and registration can authenticate its first tick.
      if (!published || (published.sessionID !== mission.sessionID && published.sessionID !== caller?.sessionID)) {
        return { outcome: "skipped", reason: "schedule-changed" }
      }
      calendar = published
      received = calendar.schedules.find(s => s.id === scheduleID)
    }
    if (caller && (!calendar.sessionID || caller.sessionID !== calendar.sessionID)) {
      throw new Error("codenomad.mission_tick must run inside the owning Mission session")
    }
    if (!received || !matches(received)) {
      return { outcome: "skipped", reason: "unverified-cadence" }
    }
    const cadence = received.enabled && calendar.status !== "paused" && !isTerminalMissionStatus(calendar.status)
      && (!!origin || ctx.native.verifyCadence(calendar, received).catch(() => false))
    const due = received.trigger.type === "at" && received.enabled && received.lastTickAt === undefined ? pending : undefined
    if (pending && !due) dueCallers.delete(pending)
    return withScheduleTickLock<ScheduleTickResult>(ctx.store.projectToken, missionID, async queued => {
      const verified = await cadence
      try {
        return await runScheduleTickLocked(ctx, missionID, scheduleID, {
          schedule: received, verified, sessionID: calendar.sessionID, origin, queued, receivedAt, current, pending: due,
          runningPass: runningCoordinatorPass(mission), lastRunID: mission.runs.at(-1)?.id,
        })
      } catch (error) {
        if (error instanceof ScheduleTickAbort) {
          if (due && verified) {
            dueCallers.delete(due)
            await retireRejectedTick(ctx, calendar, received, receivedAt)
          }
          return { outcome: "skipped", reason: error.reason }
        }
        if (error instanceof MissionStoreError && error.code === "not-found") return { outcome: "skipped", reason: "mission-not-found" }
        throw error
      }
    })
  }).finally(() => { if (pending) dueCallers.delete(pending) })
}

async function retireRejectedTick(ctx: ScheduleTickContext, before: MissionDocV3, received: MissionScheduleV3, receivedAt: number) {
  const due = oneShotDeadline(received)
  if (!received.automationID || due === undefined || !(due <= receivedAt)) return
  await withMissionLifecycleLock(ctx.store.projectToken, before.id, async () => {
    const doc = await ctx.store.get(before.id)
    const rule = doc?.schedules.find(s => s.id === received.id)
    if (!doc || ctx.signal?.aborted || doc.sessionID !== before.sessionID || doc.status !== "idle"
      || !rule?.enabled || rule.lastTickAt !== undefined || rule.automationID !== received.automationID
      || rule.generation !== received.generation || oneShotDeadline(rule) !== due || !isDeepStrictEqual(rule.trigger, received.trigger)) return
    const retired = await ctx.native.retireRejectedTick(doc, rule, due)
    if (!retired) return
    ctx.emit(retired)
    await publishSpentCalendar(ctx, retired, ctx.now())
  }, "after-control")
}

interface TickReceipt {
  schedule: MissionScheduleV3
  pending?: DueCaller
  directory?: string
  runningPass?: string
  lastRunID?: string
  verified: boolean
  sessionID?: string
  origin?: string
  queued: boolean
  receivedAt: number
  current(): boolean
}

function assertTickSource(receipt: TickReceipt, previous: MissionScheduleV3, schedule: MissionScheduleV3) {
  if (!sameRule(previous, schedule) || (previous.automationID && previous.automationID !== schedule.automationID)
    || (receipt.origin && schedule.automationID && receipt.origin !== schedule.automationID)) {
    throw new ScheduleTickAbort("schedule-changed")
  }
  if (!receipt.origin && schedule.trigger.type !== "at" && !receipt.current()) {
    throw new ScheduleTickAbort("unverified-cadence")
  }
}

async function runScheduleTickLocked(
  ctx: ScheduleTickContext,
  missionID: string,
  scheduleID: string,
  receipt: TickReceipt,
): Promise<ScheduleTickResult> {
  // Resume publishes the active calendar before the native registration receipts.
  const resume = pendingResume(ctx.store.projectToken, missionID)
  if (resume) await resume
  const { schedule: received, queued } = receipt
  const once = received.trigger.type === "at"
  const changedPass = (doc: MissionDocV3) => once && doc.runs.at(-1)?.id !== receipt.lastRunID
  let { mission, schedule, busy } = await withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    let doc = await ctx.store.get(missionID)
    if (!doc) throw new ScheduleTickAbort("mission-not-found")
    const rule = doc.schedules.find(s => s.id === scheduleID)
    if (!rule || receipt.sessionID !== doc.sessionID) throw new ScheduleTickAbort("schedule-changed")
    if (rule.trigger.type === "at" && oneShotDeadline(rule) === undefined && sameRule(received, rule)) {
      assertTickSource(receipt, received, rule)
      doc = await ctx.native.recoverDeadline(doc, rule, receipt.origin)
    }
    // An exhausted shell still needs settlement. An ambiguous anonymous inventory
    // may be reconciled here, but can never authorize a launch on this tick.
    const initial = isShellPass(doc) ? undefined : assertScheduleRunnable(doc, scheduleID, receipt.receivedAt)
    assertTickSource(receipt, received, initial ?? rule)
    if (receipt.origin && !await ctx.native.verifyCadence(doc, initial ?? rule, receipt.origin)) {
      throw new ScheduleTickAbort("unverified-cadence")
    }
    const verified = receipt.verified && (receipt.origin || !queued || await ctx.native.verifyCadence(doc, rule))
    // Keep the pass observed at receipt across both queues. A missed idle
    // can still be recovered by this tick; a coordinator's own finish cannot.
    const pass = receipt.runningPass ?? runningCoordinatorPass(doc)
    // The last history entry can be a completed shell. Compare the observed
    // coordinator independently of the append fence for a subsequent pass.
    if (!once && receipt.runningPass && doc.runs.at(-1)?.id !== receipt.lastRunID
      && runningCoordinatorPass(doc) !== pass) throw new ScheduleTickAbort("pass-ended")
    if (!changedPass(doc) && doc.status === "running") {
      if (isShellPass(doc) && !isRunningShellPass(doc)) {
        const runID = doc.runs.at(-1)?.id
        const failed = doc.schedules.find(s => s.lastRunID === runID)
        doc = await closeIdlePass(ctx, doc, { status: "failed" }, ctx.now(), failed?.id)
      } else if (!doc.autonomy && !isShellPass(doc)) {
        const running = doc
        const check = await withGoalControl(ctx.store, running, () => settleIdlePassLocked(ctx, running, ctx.now()))
        doc = check.mission ?? check.result ?? running
      }
    }
    const schedule = assertScheduleRunnable(doc, scheduleID, receipt.receivedAt)
    if (!verified) throw new ScheduleTickAbort("unverified-cadence")
    assertTickSource(receipt, received, schedule)
    // A verified tick still consumes its deadline when the pass it observed
    // finished explicitly during verification or while waiting for the lock.
    const busy = changedPass(doc) || doc.status === "running" || (pass !== undefined && doc.reportedRunID === pass)
    if (!busy) {
      try {
        const prepared = await ctx.prepareLaunch(doc, receipt.origin, receipt.pending)
        doc = prepared.mission
        if (prepared.directory === ctx.directory) receipt.directory = ctx.directory
      } catch { throw new ScheduleTickAbort("launch-preparation-failed") }
    }
    return { mission: doc, schedule, busy }
  })
  // This tick can move a migrated coordinator and its registration together.
  const switched = mission.sessionID !== receipt.sessionID
  if (switched) {
    const moved = assertScheduleRunnable(mission, scheduleID, receipt.receivedAt)
    const linked = once ? !moved.automationID && oneShotDeadline(moved) === oneShotDeadline(schedule) : !!moved.automationID
    if (!sameRule(schedule, moved) || !linked) throw new ScheduleTickAbort("schedule-changed")
    schedule = moved
    receipt = { ...receipt, sessionID: mission.sessionID, origin: receipt.origin && moved.automationID }
  }
  const spent = launchBudgetSpent(mission, ctx.now())
  const event = !busy && !spent && schedule.conditions?.length
    ? await evaluateConditions(schedule.conditions, ctx.directory, schedule.checkpoints, ctx.eventDeps, ctx.signal)
    : undefined

  return admitTick(ctx, missionID, receipt, schedule, event, { busy, spent, switched })
}

/** Continue the native decision, never a date alone. Conditions were already
 * evaluated by the tick, whose registration may have left native inventory. */
export function releaseDeferredTick(ctx: ScheduleTickContext, missionID: string, tick: DeferredTick) {
  return withScheduleTickLock<"noop" | "unavailable" | "reconciled">(ctx.store.projectToken, missionID, async () => {
    await pendingResume(ctx.store.projectToken, missionID)
    if (ctx.signal?.aborted || !tick.directory) return "noop"
    const doc = await ctx.store.get(missionID, true)
    const schedule = doc?.schedules.find(s => s.id === tick.scheduleID)
    if (!doc || !schedule || !currentDecision(doc, schedule, tick)) return "noop"
    // The releasing Location may belong to another checkout of this project.
    if (await ctx.native.sessionActivity(tick.sessionID, doc, tick.directory) === "unavailable") return "unavailable"
    const event = tick.checkpoints && { status: "changed" as const, checkpoints: [...tick.checkpoints], summary: tick.summary }
    await admitTick({ ...ctx, directory: tick.directory }, missionID, tick, schedule, event)
    return "reconciled"
  })
}

async function admitTick(
  ctx: ScheduleTickContext, missionID: string, receipt: TickReceipt | DeferredTick, schedule: MissionScheduleV3,
  event?: EventEvaluationResult, { busy = false, spent = false, switched = false } = {},
): Promise<ScheduleTickResult> {
  const scheduleID = schedule.id
  const once = schedule.trigger.type === "at"
  const changedPass = (doc: MissionDocV3) => once && doc.runs.at(-1)?.id !== receipt.lastRunID
  const deferred = "ruleKey" in receipt ? receipt : undefined
  const runID = deferred?.runID ?? makeId("run")
  const shellKey = `${ctx.store.projectToken}:${missionID}`
  const transition = await ctx.native.withLaunchLock(missionID, async begin => {
    // A registration can be replaced during observation before its ID is saved.
    if ("origin" in receipt && receipt.origin && !schedule.automationID) {
      const latest = await ctx.store.get(missionID)
      const rule = latest?.schedules.find(s => s.id === scheduleID)
      if (!latest || !rule || !await ctx.native.verifyCadence(latest, rule, receipt.origin)) {
        throw new ScheduleTickAbort("unverified-cadence")
      }
    }
    // Commit a changed checkpoint only in the same write that claims the pass.
    let transitioned = await writePass(ctx.store, missionID, runID, "running", cur => {
      if (ctx.signal?.aborted) throw new ScheduleTickAbort("plugin-unloaded")
      const ts = ctx.now()
      const current = assertScheduleRunnable(cur, scheduleID, Math.min(receipt.receivedAt, ts), deferred)
      if (cur.sessionID !== receipt.sessionID) throw new ScheduleTickAbort("schedule-changed")
      if (deferred && !sameRule(schedule, current)) throw new ScheduleTickAbort("schedule-changed")
      if (switched && once && (current.automationID || oneShotDeadline(current) !== oneShotDeadline(schedule))) {
        throw new ScheduleTickAbort("schedule-changed")
      }
      if ("verified" in receipt) assertTickSource(receipt, schedule, current)
      // Another pass can also start during condition evaluation. Only the
      // verified one-shot receipt belongs to this tick, never the new pass.
      const superseded = changedPass(cur)
      if (!busy && !superseded && cur.pendingGoalClear) throw new ScheduleTickAbort("goal-cleanup-pending")
      const expired = !superseded && (spent || launchBudgetSpent(cur, ts))
      const lastOutcome = superseded || expired || busy || cur.status === "running" ? "skipped"
        : event?.status === "unread" ? "unread" : event?.status === "unchanged" ? "waiting" : "fired"
      const updated: MissionScheduleV3 = {
        ...current, lastTickAt: deferred?.receivedAt ?? ts, lastOutcome,
        ...(lastOutcome === "fired" ? { lastRunID: runID } : {}),
        ...(event && lastOutcome !== "skipped" ? { checkpoints: event.checkpoints } : {}),
      }
      const exhausted = expired || (lastOutcome === "fired" && launchBudgetSpent(cur, ts, 1))
      const schedules = cur.schedules.map(s => {
        const rule = s.id === scheduleID ? updated : s
        return exhausted ? { ...rule, enabled: false } : rule
      })
      if (lastOutcome !== "fired") {
        if (!expired || cur.status === "running") return { ...cur, schedules }
        // Expiry closes the calendar with the last admitted pass, however it settled.
        return { ...cur, schedules, status: lastPassOutcome(cur) ?? "completed" }
      }
      const run: MissionRunV3 = {
        id: runID, trigger: "schedule", scheduleID, status: "running", startedAt: ts,
        ...(schedule.kind === "shell" ? { shell: true } : {}),
      }
      return {
        ...cur, schedules, status: "running", runs: [...cur.runs, run],
        ...(schedule.kind !== "shell" ? { ...nextPassPlan(cur), reportedRunID: undefined } : {}),
        ...(cur.autonomy && schedule.kind !== "shell" ? { autonomy: begin(runID, ts, cur.autonomy.tokenBudget) } : {}),
        // The previous ID can exclude a stale activation, but its command
        // and ownership evidence belong exclusively to the settled pass.
        ...(cur.goal && schedule.kind !== "shell" ? { goal: {
          armingPreviousID: cur.goal.goalID ?? cur.goal.armingID ?? cur.goal.observedID ?? cur.goal.armingPreviousID,
          restartResumes: 0, updatedAt: ts,
        } } : {}),
      }
    }, once && !deferred && receipt.sessionID ? cur => {
      if (!receipt.directory) throw new ScheduleTickAbort("unverified-directory")
      // Only a would-be launch reaches this branch. Consume the deadline
      // now, but commit checkpoints and spend the launch budget with the run.
      const tick: DeferredTick = {
        runID, sessionID: receipt.sessionID!, directory: receipt.directory, lastRunID: receipt.lastRunID, scheduleID,
        ruleKey: tickRuleKey(cur.schedules.find(s => s.id === scheduleID)!), receivedAt: receipt.receivedAt,
        checkpoints: event?.checkpoints, summary: event?.summary,
      }
      return {
        ...cur, deferredTicks: [...(cur.deferredTicks ?? []), tick],
        schedules: cur.schedules.map(s => s.id === scheduleID ? { ...s, lastTickAt: tick.receivedAt, lastOutcome: "waiting" } : s),
      }
    } : undefined)
    const rule = transitioned.schedules.find(s => s.id === scheduleID)!, outcome = rule.lastOutcome!
    const isDeferred = transitioned.deferredTicks?.some(tick => tick.runID === runID)
    try {
      if (!rule.enabled) transitioned = await ctx.native.syncAutomations(transitioned)
      else if (once && outcome !== "fired" && !isDeferred && rule.automationID) transitioned = await ctx.native.syncAutomations(transitioned).catch(() => transitioned)
      if (outcome === "fired" || isTerminalMissionStatus(transitioned.status)) {
        const summary = outcome === "fired" ? undefined : lastAdmittedRun(transitioned)?.summary
        await ctx.syncParentNode(transitioned, deferred ? transitioned.updatedAt : rule.lastTickAt!, summary)
      }
    } catch (error) {
      if (outcome !== "fired") throw error
      // The pass is reserved, but neither a shell nor a coordinator has taken ownership yet.
      await closeIdlePass(ctx, transitioned, { status: "failed" }, ctx.now(), scheduleID)
      return { outcome: "failed" as const, reason: "launch-sync-failed", runID }
    }
    if (outcome !== "fired") {
      ctx.emit(transitioned)
      if (isDeferred) return { outcome, reason: "calendar-suspended" }
      if (once && outcome !== "skipped" && transitioned.status === "idle") await publishSpentCalendar(ctx, transitioned, ctx.now())
      // Only an already-running tick for the same pass may retry its wake.
      if (changedPass(transitioned)) return { outcome, reason: "pass-ended" }
      const reason = !rule.enabled ? "schedule-exhausted" : outcome === "skipped" ? "already-running"
        : outcome === "waiting" ? "conditions-unchanged" : event?.error
      return { outcome, reason }
    }
    if (schedule.kind === "shell") {
      activeShellRuns.set(shellKey, runID)
      ctx.emit(transitioned)
      return { outcome, mission: transitioned, armed: false }
    }
    const armed = await ctx.native.armGoal(transitioned)
    if (armed.armed && armed.mission.status === "running") ctx.onGoalArmed?.(armed.mission.id)
    ctx.emit(armed.mission)
    return { outcome, ...armed }
  })
  if (transition.outcome !== "fired") {
    ctx.native.clearOpeningReservation(runID)
    return transition
  }
  if (schedule.kind === "shell") {
    try {
      return await runShellPass(ctx, missionID, schedule, runID)
    } finally {
      activeShellRuns.delete(shellKey)
    }
  }
  const mission = transition.mission
  if (mission.sessionID && mission.status === "running") {
    const text = schedule.kind === "prompt" && schedule.prompt
      ? `${schedule.prompt}${event?.summary ? `\n\nEvent: ${event.summary}` : ""}`
      // The final launch still gets the scheduled brief after the remaining triggers have been disabled.
      : buildOpeningPrompt({ ...mission, schedules: [schedule] }, `Schedule "${schedule.name}"${event?.summary ? ` (${event.summary})` : ""}`)
    if (await deliverLaunch(ctx, transition, text, ctx.now) === "failed") {
      return { outcome: "failed", reason: "not-delivered", runID }
    }
  } else ctx.native.clearOpeningReservation(runID)
  return { outcome: "fired", runID }
}

async function runShellPass(
  ctx: ScheduleTickContext, missionID: string, schedule: MissionScheduleV3, runID: string,
): Promise<ScheduleTickResult> {
  const res = await ctx.runShell(schedule.command ?? "", ctx.directory).catch(error => ({
    exitCode: 1, output: trimText(error instanceof Error ? error.message : String(error), MISSION_SUMMARY_MAX),
  }))
  const status = res.exitCode === 0 ? "completed" : "failed"
  const outcome = status === "completed" ? "fired" : "failed"
  const summary = res.output || `exit ${res.exitCode}`
  const endedAt = ctx.now()
  await withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    const settled = await writePass(ctx.store, missionID, runID, status, cur => {
      const run = cur.runs.at(-1)
      if (run?.id !== runID || run.status !== "running") throw new ScheduleTickAbort("pass-ended")
      return {
        ...cur,
        status: cur.status !== "running" ? cur.status : cur.schedules.some(s => s.enabled) ? "idle" : status,
        runs: cur.runs.map(r => r.id === runID ? { ...r, status, endedAt, summary } : r),
        schedules: cur.schedules.map(s => s.lastRunID === runID && sameDefinition(s, schedule) ? { ...s, lastOutcome: outcome } : s),
      }
    })
    const closed = await ctx.native.reconcileAutomations(settled)
    // A pause holds the calendar, not the result of an already admitted command.
    await ctx.syncParentNode({ ...closed, status }, endedAt, summary)
    ctx.emit(closed)
  }, "after-control")
  return { outcome, runID }
}
