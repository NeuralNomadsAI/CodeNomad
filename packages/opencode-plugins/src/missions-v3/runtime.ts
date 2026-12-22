import type { Plugin } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { AbsolutePath } from "@opencode/schema/schema"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { MissionAutonomy, activeRun, newPass, openingInstruction, withPendingUsage } from "./autonomy"
import { preserveAccounting } from "./budget-attribution"
import { canCheckChildWake, childWaitBoundToPass, matchesChildWait, pendingChildRepair } from "./child-wait"
import { collectResumeOpenings, decideResumeNode, heldResumeNodes, initResumeGuards } from "./delivery-decision"
import type { EventEvaluatorDeps } from "./events"
import { beforeArming, resetGoalForNextPass } from "./goal-observation"
import { IdlePublication } from "./idle-publication"
import { cleanupManagedSessions } from "./managed-sessions"
import { movingCalendar } from "./registration-batches"
import {
  MissionCrudHandler, ownsParentPublication,
  type CreateMissionInput, type ReportMissionInput, type TaskManageInput, type UpdateMissionInput,
} from "./runtime-crud"
import {
  isRestartResumable, isRunningShellPass, MISSION_SESSION_PERMISSIONS, MissionNativeBridge,
  buildOpeningPrompt, defaultRunShell, executionCreateFields, firstLaunchStatus, lastPassOutcome,
  mapMissionStatusToNodeStatus, reactivatedSchedules, type ArmGoalResult, type DueCaller,
} from "./runtime-helpers"
import { MissionIdleHandler } from "./runtime-idle"
import {
  assertControlReady, assertNoPendingStop, childWaitChanged, deferForTree, withGoalControl,
  withMissionDeletion, withMissionLifecycleLock, withMissionTreeControl, type TreeReplay,
} from "./runtime-locks"
import { pauseAutonomousTree, pauseBudgetMission, pauseMissionTree } from "./runtime-pause"
import { DEFAULT_RECONCILE_UNAVAILABLE_RETRIES, MissionReconciler, type ReconcileStartupOptions } from "./runtime-reconcile"
import {
  deliverLaunch, isShellPass, launchBudgetSpent, nextPassPlan, runScheduleTick,
  type ScheduleTickCaller, type ScheduleTickContext, type ScheduleTickResult,
} from "./runtime-schedule"
import { stopMissionTree } from "./runtime-stop"
import { MissionWakeCoordinator } from "./runtime-wake"
import {
  MISSION_V3_VERSION, beforeFirstPass, lastAdmittedRun, makeId, ownedByProject, passID, trimText,
  type MissionControlAction, type MissionDocV3, type MissionExecutionV3, type MissionNodeStatus,
  type MissionReportV3, type MissionStatus, type MissionTreeRollup,
} from "./schema"
import { MissionStoreError, MissionStoreV3, allowsChildAdmission, releasedWork, requireRevision, unlinkChild } from "./store"

export {
  MISSION_CONTEXT_MAX_BYTES, MISSION_GOAL_RESTART_REASON, MISSION_MAX_RESTART_RESUMES,
  MISSION_SESSION_PERMISSIONS, MISSION_TICK_CODE, buildGoalObjective,
} from "./runtime-helpers"
export type { CreateMissionInput, ReportMissionInput, TaskManageInput, UpdateMissionInput } from "./runtime-crud"
export type { ReconcileStartupOptions } from "./runtime-reconcile"
export type { ScheduleTickResult } from "./runtime-schedule"

export interface MissionChangedEvent {
  readonly missionID: string
  readonly rootID: string
  readonly revision: number
}

export interface MissionRuntimeOptions {
  readonly driver?: "native" | "mission"
  readonly onChanged?: (event: MissionChangedEvent) => void
  readonly eventDeps?: EventEvaluatorDeps
  readonly runShell?: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
  readonly now?: () => number
  readonly signal?: AbortSignal
  readonly reconcileRetryDelayMs?: number
}

const MISSING_PARENT_LINK = Symbol("missing-parent-link")

function awaitedChildren(doc: MissionDocV3) {
  return doc.status === "running" && doc.autonomy?.phase === "children" ? doc.autonomy.waiting : undefined
}

export class MissionRuntimeV3 {
  readonly autonomy: MissionAutonomy
  readonly idlePublication: IdlePublication
  private readonly now: () => number
  private readonly runShell: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
  private readonly native: MissionNativeBridge
  private readonly signal?: AbortSignal
  private readonly armedInThisProcess = new Set<string>()
  private readonly deliveryParents = new Map<string, string>()
  private readonly reconciler: MissionReconciler
  private readonly idleHandler: MissionIdleHandler
  private readonly wake: MissionWakeCoordinator
  private readonly crud: MissionCrudHandler

  constructor(
    private readonly ctx: Plugin.Context,
    readonly store: MissionStoreV3,
    private readonly options: MissionRuntimeOptions = {},
  ) {
    this.now = options.now ?? Date.now
    this.runShell = options.runShell ?? defaultRunShell
    this.signal = options.signal
    this.idlePublication = new IdlePublication(check => this.reconciler.confirmIdle(check), this.signal)
    this.native = new MissionNativeBridge(ctx, store, this.now, this.signal)
    const committed = store.withReadRetry()
    this.autonomy = new MissionAutonomy(ctx, committed, this.native, this.now, (doc, before) => this.emit(doc, before),
      {
        tree: doc => this.pauseAutonomousTree(doc),
        budget: doc => pauseBudgetMission({
          ...this.controlContext, store: committed,
          syncParentNode: (child, ts) => this.syncParentNode(child, ts, { committed: true, store: committed }),
        }, doc, this.now, () => this.isAborted()),
      },
      (child, summary, check) => this.syncParentNode(child, this.now(), {
        committed: true, store: check ? committed.withReadRetry(2) : committed,
        summary, registered: check?.remaining, inline: check?.inline,
      }),
      (doc, busyAt) => this.idlePublication.defer(doc, undefined, busyAt, activeRun(doc)?.startedAt ?? 0),
      this.signal, options.reconcileRetryDelayMs)
    const runtime = this
    this.reconciler = new MissionReconciler({
      store: this.store,
      native: this.native,
      autonomy: this.autonomy,
      idlePublication: this.idlePublication,
      armedInThisProcess: this.armedInThisProcess,
      signal: this.signal,
      now: this.now,
      get passContext() { return runtime.passContext },
      isAborted: () => this.isAborted(),
      emit: (doc, before) => this.emit(doc, before),
      trackChildDelivery: doc => this.trackChildDelivery(doc),
      ensureRootCoordinator: (doc, caller, native) => this.ensureRootCoordinator(doc, caller, native),
      ensureCalendarCoordinator: (doc, status) => this.ensureCalendarCoordinator(doc, status),
      reconcileCalendarLink: (before, child) => this.reconcileCalendarLink(before, child),
      syncParentNode: (child, ts, opts) => this.syncParentNode(child, ts, opts),
      recheckInstruction: (doc, trigger) => this.wake.recheckInstruction(doc, trigger),
      recheckDeferredTicks: (doc, opts) => this.wake.recheckDeferredTicks(doc, opts),
      recheckReleasedPass: (doc, restart) => this.wake.recheckReleasedPass(doc, restart),
      recheckChildWait: parent => this.wake.recheckChildWait(parent),
      recheckAutonomousParent: parentID => this.wake.recheckAutonomousParent(parentID),
      controlMission: (id, action, opts) => this.controlMission(id, action, opts),
    })
    this.idleHandler = new MissionIdleHandler({
      ctx: this.ctx,
      store: this.store,
      native: this.native,
      autonomy: this.autonomy,
      idlePublication: this.idlePublication,
      now: this.now,
      isAborted: () => this.isAborted(),
      recheckInstruction: (doc, trigger) => this.wake.recheckInstruction(doc, trigger),
    }, this.reconciler)
    this.wake = new MissionWakeCoordinator({
      store: this.store,
      native: this.native,
      autonomy: this.autonomy,
      reconciler: this.reconciler,
      deliveryParents: this.deliveryParents,
      signal: this.signal,
      now: this.now,
      get passContext() { return runtime.passContext },
      isAborted: () => this.isAborted(),
      emit: (doc, before) => this.emit(doc, before),
      syncParentNode: (child, ts, opts) => this.syncParentNode(child, ts, opts),
      scheduleContext: scheduleID => this.scheduleContext(scheduleID),
    })
    this.crud = new MissionCrudHandler({
      ctx: this.ctx,
      store: this.store,
      native: this.native,
      autonomy: this.autonomy,
      wake: this.wake,
      armedInThisProcess: this.armedInThisProcess,
      driver: this.options.driver,
      now: this.now,
      get passContext() { return runtime.passContext },
      isAborted: () => this.isAborted(),
      emit: (doc, before) => this.emit(doc, before),
      createMissionSession: (id, rootID, parentID, title, directory, execution) =>
        this.createMissionSession(id, rootID, parentID, title, directory, execution),
      resolveCalendarCoordinator: (doc, previous) => this.resolveCalendarCoordinator(doc, previous),
      reconcileCalendarLink: (before, child) => this.reconcileCalendarLink(before, child),
      syncParentNode: (child, ts, opts) => this.syncParentNode(child, ts, opts),
      updateParentNode: (child, ts, change, replay, store, passSummary) =>
        this.updateParentNode(child, ts, change, replay, store, passSummary),
      deliverOpening: launch => this.deliverOpening(launch),
      controlMission: (id, action, opts) => this.controlMission(id, action, opts),
      pauseAutonomousTree: doc => this.pauseAutonomousTree(doc),
    })
  }

  private isAborted(): boolean {
    return this.signal?.aborted === true
  }

  private emit(doc: MissionDocV3, before?: MissionDocV3): void {
    this.autonomy.track(doc)
    this.trackChildDelivery(doc)
    this.idlePublication.changed(doc)
    // Acknowledgement, quota and settlement all lift the same child gate.
    // Explicit tree Resume drains its own snapshot on successful delivery.
    const opening = before?.pendingInstruction
    if (opening && doc.autonomy && !doc.pendingInstruction && allowsChildAdmission(doc)
      && doc.sessionID === opening.sessionID && passID(doc) === opening.runID
      && doc.nodes.some(n => n.kind === "mission")) {
      void this.reconciler.retryReconciliation(() => this.wake.recheckOpeningChildren(doc)).catch(() => undefined)
    }
    this.options.onChanged?.({ missionID: doc.id, rootID: doc.rootID, revision: doc.revision })
  }

  private trackChildDelivery(doc: MissionDocV3) {
    // Restart can create a receipt after the initial inventory. Tool success
    // can follow the child's final link write.
    const waiting = awaitedChildren(doc)
    const native = canCheckChildWake(doc.goal?.childWait)
    for (const [sid, parent] of this.deliveryParents) if (parent === doc.id) this.deliveryParents.delete(sid)
    if (!waiting && !native) return
    if (native) childWaitChanged(this.store.projectToken, doc)
    for (const node of doc.nodes) {
      if (node.kind === "mission" && node.sessionID && (waiting ? waiting.includes(node.childMissionID)
        : node.status === "running" || node.childMissionID === doc.goal?.childResult)) {
        this.deliveryParents.set(node.sessionID, doc.id)
      }
    }
  }

  /**
   * A Mission's coordinator conversation is always a root conversation, sub-Missions included: as a child session
   * it would count as a subagent and, at OpenCode's default depth, could not delegate its own tasks. The Mission
   * tree lives in the documents (`parentID`), and sub-Missions report upward through the runtime.
   */
  private async createMissionSession(
    id: string,
    rootID: string,
    parentID: string | null,
    title: string,
    directory: string = this.ctx.location.directory,
    execution?: MissionExecutionV3,
  ): Promise<string> {
    const createdSession = await this.native.run(
      this.ctx.session.create({
        title,
        ...executionCreateFields(execution),
        location: { directory: AbsolutePath.make(directory) },
        metadata: { "codenomad.mission": { version: MISSION_V3_VERSION, missionID: id, rootID, parentID } },
        permissions: MISSION_SESSION_PERMISSIONS,
      }),
    )
    return createdSession.id
  }

  /**
   * Sub-Missions created before coordinators became root conversations kept a child session, which cannot delegate
   * at OpenCode's default depth. Between launches (idle or draft) one gets a root conversation; a running or paused
   * one keeps its conversation, and is upgraded before its next start or launch. Callers hold the lifecycle lock.
   * Ticks must run in the coordinator session, so the Automations move with it: they are deleted first, then the new
   * session and the cleared IDs land in one write. On a partial failure before commit, rollback re-reads storage,
   * restores any withdrawn schedules on the old coordinator (pinning observed one-shot deadlines), and cleans up the
   * unclaimed replacement session. A restart after commit recreates the cleared IDs via `syncAutomations`.
   */
  private async ensureRootCoordinator(
    doc: MissionDocV3, caller?: { scheduleID: string; origin?: string; pending?: DueCaller }, native = this.native,
  ) {
    if (!doc.parentID || !doc.sessionID || (doc.status !== "idle" && doc.status !== "draft")) return { mission: doc }
    const info = await native.verifiedSession(doc.sessionID, doc, undefined, !!caller)
    if (info === "unavailable") return { mission: doc }
    const directory = info.location?.directory
    if (!info.parentID) return { mission: doc, directory }
    const inventory = await native.requireScheduleInventory(doc, !!caller)
    // The replacement keeps the old conversation's checkout, whichever worktree runs this reconciliation.
    const sessionID = await this.createMissionSession(
      doc.id, doc.rootID, doc.parentID, doc.title, info.location?.directory, doc.profiles?.coordinator)
    const switched = await native.moveCoordinator(doc, sessionID, inventory, caller, async restored => {
      this.emit(await this.reconcileCalendarLink(doc, restored))
    })
    // The verified tick moves with its coordinator, without a new native ID.
    // Keep the parent waiting through publication and condition evaluation.
    if (caller?.pending) {
      caller.pending.session = sessionID
      caller.pending.origin = undefined
      caller.pending.generation = switched.schedules.find(s => s.id === caller.scheduleID)?.generation ?? 0
    }
    // The move is published. Confirm the related writes without replaying native creation.
    const updated = await native.syncAutomations(switched, undefined, "retry")
    if (updated.sessionID !== sessionID) throw new MissionStoreError("conflict", "Mission coordinator changed")
    await this.syncParentNode(updated, this.now(), { committed: true })
    this.emit(updated)
    return { mission: updated, directory }
  }

  private async resolveCalendarCoordinator(doc: MissionDocV3, previous = doc): Promise<MissionDocV3> {
    const directory = doc.migrationCalendarDirectory ??
      (!doc.sessionID && doc.schedules.some(s => s.enabled) ? this.ctx.location.directory : undefined)
    if (!directory || (doc.status !== "idle" && doc.status !== "running")) return doc
    // A move validates the proposed ancestry both before registration and
    // at publication. The stored coordinator still belongs to the old branch.
    if (doc.parentID && doc.parentID === previous.parentID) await this.store.assertCoordinator(doc, "activate")
    const existing = doc.sessionID ? await this.native.run(
      this.ctx.session.get({ sessionID: Session.ID.make(doc.sessionID) }).pipe(Effect.catch(error =>
        typeof error === "object" && error !== null && "_tag" in error && error._tag === "Session.NotFoundError"
          ? Effect.succeed(undefined)
          : Effect.fail(error),
      )),
    ) : undefined
    if (existing && !ownedByProject(existing.projectID, existing.location?.directory, doc.projectID, doc.projectCanonical)) {
      throw new Error("Calendar coordinator belongs to another project")
    }
    const sessionID = existing?.id
      ?? await this.createMissionSession(doc.id, doc.rootID, doc.parentID, doc.title, directory, doc.profiles?.coordinator)
    const { migrationCalendarDirectory: _, ...current } = doc
    return { ...current, sessionID }
  }

  private async ensureCalendarCoordinator(doc: MissionDocV3, status = doc.status): Promise<MissionDocV3> {
    const proposed = { ...doc, status }
    const resolved = await this.resolveCalendarCoordinator(proposed)
    // Resume can reuse the new session after a failed inventory read. Only
    // its activation write publishes the new status and schedule generation.
    if (resolved === proposed) return proposed
    const saved = await this.store.update(doc.id, doc.revision, () => ({ ...resolved, status: doc.status }))
    return { ...saved, status }
  }

  /** A repair can lose or restore the only coordinator registration while a
   * shell keeps the calendar idle. Recheck even after a lost publication. */
  private async reconcileCalendarLink(before: MissionDocV3, child: MissionDocV3) {
    if (!child.parentID) return child
    // Both compensation and startup own the child's lifecycle lock. Retire
    // missing due receipts before publishing, even if a sibling can launch.
    let current = child
    let registered: boolean | undefined
    if (child.status === "idle") {
      await this.native.hasFutureLaunch(child, async (checked, remaining) => {
        current = checked
        registered = remaining
      }, true)
      if (registered === undefined) return current
    }
    if (before.status !== current.status || firstLaunchStatus(current)) {
      await this.syncParentNode(current, this.now(), { committed: true, registered, reconcileResult: true })
    }
    return current
  }

  private async syncParentNode(child: MissionDocV3, ts: number, options: {
    committed?: boolean; store?: MissionStoreV3; summary?: string; registered?: boolean; inline?: boolean; reconcileResult?: boolean
  } = {}): Promise<void> {
    if (!child.parentID) return
    let { registered } = options
    if (registered === undefined && firstLaunchStatus(child) === "ready") registered = await this.native.hasFutureLaunch(child)
    const status = firstLaunchStatus(child, registered) ?? mapMissionStatusToNodeStatus(child.status)
    const settled = status === "completed" || status === "failed"
    // Calendar repair publishes the same result as attachment, including an empty summary.
    const last = options.reconcileResult && settled && !beforeFirstPass(child) && !activeRun(child)
      ? lastAdmittedRun(child) : undefined
    const change = last ? { status, summary: child.autoReport && last.status === status ? last.summary : undefined } : { status }
    const parent = await this.updateParentNode(child, ts, change, options.committed, options.store, options.summary, options.reconcileResult)
    // A scheduled pass can settle at idle without a coordinator report.
    // Release the child lock independently of the parent's lifecycle lock.
    if (parent?.autonomy && child.status !== "running") {
      // The publisher can still hold the child's lock. Carry confirmed
      // absence into this wait instead of consulting the inventory again.
      if (!options.inline) await this.wake.checkAutonomousParent(parent, status === "failed" ? child : undefined)
    } else if (settled && !options.reconcileResult && parent?.goal?.childResult === child.id) {
      void this.wake.wakeParent(parent).catch(() => undefined)
    } else if (parent && (child.status === "paused" || child.status === "stopped")) {
      // A retried control may be publishing an already committed departure.
      this.wake.recheckChildWait(parent)
    }
  }

  private async updateParentNode(
    child: MissionDocV3, ts: number, change: { status?: MissionNodeStatus; summary?: string },
    replay = false, store = this.store, passSummary?: string, reconcileResult = false,
  ): Promise<MissionDocV3 | undefined> {
    if (!child.parentID) return
    // A settled child is already committed. Retry only its parent update,
    // deferring a busy worker handoff just as for an acknowledged report.
    const settled = change.status === "completed" || change.status === "failed"
    const committed = replay || settled
    if (settled) store = store.withReadRetry(2)
    const parent = await store.get(child.parentID, committed)
    const link = parent?.nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)
    if (!parent || !link) return
    const first = beforeFirstPass(child)
    if (first && link.sessionID === child.sessionID
      && (link.status === change.status || (link.status === "pending" && change.status === "ready"))) {
      if (link.status === "failed" && parent.autonomy?.waiting?.includes(child.id)) return parent
      return
    }
    const betweenPasses = (child.status === "idle" || child.status === "paused")
      && child.runs.at(-1)?.status !== "running" && change.summary === undefined && !settled
    let updated: MissionDocV3
    try {
      updated = await store.update(parent.id, undefined, cur => {
        const currentLink = cur.nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)
        if (!currentLink) throw MISSING_PARENT_LINK
        const sameSession = !currentLink.sessionID || !child.sessionID || currentLink.sessionID === child.sessionID
        const reportsWait = !reconcileResult && (change.summary !== undefined || settled) && child.autoReport
          && sameSession && childWaitBoundToPass(cur)
        return {
          ...cur,
          ...(reportsWait ? { goal: { ...cur.goal!, childResult: child.id } } : {}),
          nodes: cur.nodes.map(n =>
            n.kind === "mission" && n.childMissionID === child.id
              ? { ...n, title: child.title, brief: trimText(child.objective, 240), ...change,
                  ...(betweenPasses && !first && (n.status === "completed" || n.status === "failed")
                    ? { status: n.status } : {}),
                  ...(settled && child.autoReport && change.summary === undefined
                    && (reportsWait || awaitedChildren(cur)?.includes(child.id)) ? { summary: passSummary } : {}),
                  ...(child.sessionID ? { sessionID: child.sessionID } : {}), updatedAt: ts }
              : n,
          ),
        }
      }, committed ? "retry" : change.status === "running" ? "confirm" : undefined)
    } catch (error) {
      if (error === MISSING_PARENT_LINK) return undefined
      throw error
    }
    this.emit(updated)
    return updated
  }

  createMission(input: CreateMissionInput): Promise<MissionDocV3> {
    return this.crud.createMission(input)
  }

  private async deliverOpening(launch: ArmGoalResult): Promise<MissionDocV3> {
    const started = launch.mission
    if (!started.sessionID || started.status !== "running") return started
    const delivery = await deliverLaunch(this.passContext, launch, buildOpeningPrompt(started), this.now)
    if (delivery === "queued") return started
    return (await this.store.get(started.id)) ?? started
  }

  updateMission(input: UpdateMissionInput): Promise<MissionDocV3> {
    return this.crud.updateMission(input)
  }

  manageTask(input: TaskManageInput): Promise<MissionDocV3> {
    return this.crud.manageTask(input)
  }

  report(input: ReportMissionInput): Promise<{ mission: MissionDocV3; report: MissionReportV3; notifiedParent: boolean }> {
    return this.crud.report(input)
  }

  interruptChildWait(sessionID: string, created: number, handled?: Promise<void>, directory?: string, coordinator?: Promise<MissionDocV3 | undefined>) {
    return this.wake.interruptChildWait(sessionID, created, handled, directory, coordinator)
  }

  recoverChildDelivery(sessionID: string, directory?: string) {
    return this.wake.recoverChildDelivery(sessionID, directory)
  }

  private scheduleContext(scheduleID: string): ScheduleTickContext {
    // Both direct and deferred ticks consume their receipt at admission.
    // Retry reads through parent publication, Goal confirmation and delivery.
    const store = this.store.withReadRetry()
    const native = new MissionNativeBridge(this.ctx, store, this.now, this.signal)
    return {
      ...this.passContext, store, native, directory: this.ctx.location.directory, now: this.now, signal: this.signal,
      syncParentNode: (child, ts, summary) => this.syncParentNode(child, ts, { store, summary }),
      onGoalArmed: id => { this.armedInThisProcess.add(id) },
      prepareLaunch: async (doc, origin, pending) =>
        this.ensureRootCoordinator(await native.finishGoalClear(doc), { scheduleID, origin, pending }, native),
      eventDeps: this.options.eventDeps, runShell: this.runShell,
    }
  }

  async handleScheduleTick(missionID: string, scheduleID: string, caller?: ScheduleTickCaller): Promise<ScheduleTickResult> {
    const result = await runScheduleTick(this.scheduleContext(scheduleID), missionID, scheduleID, caller)
    if (result.reason === "already-running") {
      // Revisit a restart resume refused at startup, without admitting another pass.
      await withMissionLifecycleLock(this.store.projectToken, missionID, async () => {
        const doc = await this.store.get(missionID)
        if (!doc?.sessionID || doc.status !== "running" || isShellPass(doc)
          || (doc.goal?.status !== "paused" && !doc.goal?.restartPending && !canCheckChildWake(doc.goal?.childWait))) return
        const { sessionID } = doc
        await withGoalControl(this.store, doc, async () => {
          const live = await this.native.readGoal(sessionID)
          if (live === "unavailable") {
            if (canCheckChildWake(doc.goal?.childWait)) {
              void this.wake.retryChildWake(doc, DEFAULT_RECONCILE_UNAVAILABLE_RETRIES - 1).catch(() => undefined)
            }
            return
          }
          if (matchesChildWait(doc, live) || (pendingChildRepair(doc, live) && !beforeArming(doc, live))) {
            const resumed = await this.wake.wakeParentLocked(doc)
            if (!resumed.emitted && resumed.mission.revision !== doc.revision) this.emit(resumed.mission)
          } else if (live && isRestartResumable(doc, live)) {
            await this.reconciler.applyGoalChangeLocked(doc, live)
          }
        })
      })
    }
    return result
  }

  async controlMission(
    missionID: string,
    action: MissionControlAction,
    options: { expectedRevision?: number; graceful?: boolean; deleteSessions?: boolean; deleteManagedSessions?: boolean } = {},
  ): Promise<{ affectedIDs: string[]; mission?: MissionDocV3 }> {
    const { expectedRevision } = options
    if (action === "delete") return withMissionDeletion(this.store, missionID, expectedRevision, async (treeTopDown, all) => {
      const target = treeTopDown[0]!
      const bottomUp = [...treeTopDown].reverse()
      const deleteSessions = options.deleteSessions ?? (options.deleteManagedSessions === undefined)
      const removed: MissionDocV3[] = []
      const deletingIDs = new Set(bottomUp.map(d => d.id))
      const survivingSessions = new Set(
        all
          .filter(d => !deletingIDs.has(d.id))
          .flatMap(d => [
            d.sessionID,
            ...d.nodes
              .filter(n => !(n.kind === "mission" && n.childMissionID !== undefined && deletingIDs.has(n.childMissionID)))
              .map(n => n.sessionID),
          ])
          .filter((sid): sid is string => Boolean(sid)),
      )
      const cleanedSessions = new Set<string>()
      for (const node of bottomUp) {
        this.native.cancelPrompts(node.id)
        const latest = await this.store.get(node.id)
        if (!latest) continue
        await this.native.deleteAutomations(latest)
        if (latest.sessionID && !survivingSessions.has(latest.sessionID) && !cleanedSessions.has(latest.sessionID)) {
          cleanedSessions.add(latest.sessionID)
          await this.native.clearGoal(latest)
          await this.native.interruptSession(latest.sessionID)
          if (deleteSessions) await this.native.removeSession(latest.sessionID)
        }
        const deleted = await this.store.take(latest.id, !deleteSessions && !!latest.sessionID && !survivingSessions.has(latest.sessionID))
        if (deleted) removed.push(deleted)
        this.autonomy.forget(latest)
        this.armedInThisProcess.delete(latest.id)
        for (const [sid, parent] of this.deliveryParents) if (parent === latest.id) this.deliveryParents.delete(sid)
        if (latest.sessionID) this.idlePublication.cancel(latest.sessionID, latest.id)
        this.options.onChanged?.({ missionID: latest.id, rootID: latest.rootID, revision: latest.revision + 1 })
      }
      if (target.parentID) {
        const parent = await this.store.get(target.parentID, true)
        if (parent && parent.nodes.some(n => n.kind === "mission" && n.childMissionID === target.id)) {
          const updated = await this.store.update(parent.id, undefined, cur => ({
            ...cur, nodes: unlinkChild(cur, target.id, this.now()),
          }), "retry")
          this.emit(updated)
          this.wake.recheckChildWait(updated)
        }
      }
      // Only committed one-time deletions can authorize best-effort cleanup. Missing proof keeps the conversation.
      if (options.deleteManagedSessions === true && !target.schedules.length) {
        await cleanupManagedSessions(this.ctx, this.native, this.store, removed, all).catch(() => undefined)
      }
      return { affectedIDs: bottomUp.map(d => d.id) }
    })

    const ts = this.now()
    if (action === "pause" || action === "stop") {
      const ctx = this.controlContext
      return action === "stop" ? stopMissionTree(ctx, missionID, expectedRevision, ts)
        : pauseMissionTree(ctx, missionID, expectedRevision, options.graceful === true, ts)
    }

    if (action === "resume") {
      return withMissionTreeControl(this.store, missionID, expectedRevision, "resume", async tree => {
        requireRevision(missionID, await this.store.get(missionID), expectedRevision)
        // A suspended calendar can leave both parent and child running
        // with revoked openings. Confirm every parent before releasing a child.
        const openings = collectResumeOpenings(tree)
        const [pending] = openings
        if (pending && deferForTree(this.store.projectToken, pending, replay => this.resumeTree(tree, missionID, ts, openings, replay))) return
        await this.resumeTree(tree, missionID, ts, openings)
      })
    }

    return this.startMission(missionID, expectedRevision, ts)
  }

  private async resumeTree(tree: MissionDocV3[], missionID: string, ts: number, openings: Set<string>, replay?: TreeReplay) {
    const { stopped, blocked } = initResumeGuards(tree, openings)
    try {
      for (const latest of tree) {
        if (this.isAborted()) return
        const decision = decideResumeNode(latest, {
          ancestorStopped: Boolean(latest.parentID && stopped.has(latest.parentID)),
          inOpenings: openings.has(latest.id),
          hasReplay: Boolean(replay),
          isRunningShell: isRunningShellPass(latest),
          lastOutcome: lastPassOutcome(latest),
        })
        if (decision.action === "skip-stopped") { stopped.add(latest.id); continue }
        if (decision.action === "skip") { blocked.delete(latest.id); continue }
        if (decision.action === "confirm-running-opening") {
          await this.wake.resumeOpening(latest, latest, replay!)
          blocked.delete(latest.id)
          continue
        }
        if (decision.action === "fail-orphaned-shell") {
          await this.reconciler.failOrphanedShell(latest, true)
          blocked.delete(latest.id)
          continue
        }
        const { nextStatus, waking } = decision
        let updated = await this.ensureCalendarCoordinator(latest, nextStatus)
        if (updated.sessionID) await this.store.assertCoordinator(updated, nextStatus === "draft" ? undefined : "activate")
        const liveRules = await this.native.requireScheduleInventory(updated)
        if (this.isAborted()) return
        if (decision.driver === "goal") {
          const live = updated.sessionID ? await this.native.readGoal(updated.sessionID) : "unavailable"
          const armed = await this.native.armGoal(updated, live)
          if (!armed.armed && (live === "unavailable" || live?.status !== "active")) {
            throw new MissionStoreError("conflict", `Mission ${updated.id} could not resume`)
          }
          this.armedInThisProcess.add(updated.id)
        }
        updated = await this.store.update(latest.id, undefined, raw => {
          const cur = withPendingUsage(this.store.projectToken, raw)
          return {
            ...cur, status: nextStatus, schedules: reactivatedSchedules(cur, liveRules),
            pendingInstruction: waking ? openingInstruction(cur) : cur.pendingInstruction,
            ...(waking && cur.autonomy ? { autonomy: {
              ...newPass(ts, cur.autonomy.tokenBudget), turns: cur.autonomy.turns,
              ...(cur.pendingInstruction ? {
                openingSince: cur.autonomy.openingSince ?? cur.autonomy.since,
                backgroundAt: cur.autonomy.backgroundAt,
                ...(cur.autonomy.waiting?.length ? { phase: "children" as const, waiting: cur.autonomy.waiting } : {}),
              } : {}),
              cost: cur.autonomy.cost, tokens: cur.autonomy.tokens,
              ...(cur.autonomy.usageKeys?.length ? { usageKeys: cur.autonomy.usageKeys } : {}),
              budgetBase: cur.autonomy.phase === "budget" ? cur.autonomy.tokens : cur.autonomy.budgetBase ?? 0,
            } } : {}),
          }
        })
        if (decision.driver === "autonomy" && updated.autonomy) {
          this.autonomy.track(updated)
          // A revoked opening has its own message identity and original text.
          if (updated.pendingInstruction && replay) {
            updated = await this.wake.resumeOpening(updated, latest, replay)
          } else if (updated.pendingInstruction || !await this.native.resumeAutonomous(updated)) {
            updated = await this.store.update(updated.id, undefined, cur => {
              if (cur.status !== "running" || cur.sessionID !== updated.sessionID
                || activeRun(cur)?.id !== activeRun(updated)?.id
                || !cur.autonomy || cur.autonomy.since !== updated.autonomy?.since) return cur
              const restored = this.isAborted() && latest.autonomy
                ? preserveAccounting(cur.autonomy, latest.autonomy)
                : { ...cur.autonomy, phase: "error" as const }
              return {
                ...cur, status: "paused", autonomy: restored,
                calendarSuspended: latest.calendarSuspended, gracefulPause: latest.gracefulPause,
              }
            }, "retry")
          }
        }
        const synced = await this.native.syncAutomations(updated, liveRules)
        // A concurrent transfer publishes its own parent link and launch status.
        if (synced.sessionID !== updated.sessionID || movingCalendar(this.store.projectToken, updated)) {
          blocked.delete(latest.id)
          continue
        }
        await this.syncParentNode(synced, this.now())
        this.emit(synced)
        if (this.isAborted()) return
        if (synced.status === "paused") throw new MissionStoreError("conflict", `Mission ${synced.id} could not resume`)
        blocked.delete(latest.id)
      }
    } finally {
      if (!this.isAborted()) {
        const held = heldResumeNodes(tree, stopped, blocked)
        for (const doc of releasedWork(tree, openings)) {
          if (!held.has(doc.id)) this.wake.recheckBranch(doc, missionID)
        }
      }
    }
  }

  private async startMission(missionID: string, expectedRevision: number | undefined, ts: number) {
    const startResult = await this.native.withLaunchLock(missionID, async begin => {
      assertControlReady(this.store.projectToken, missionID)
      const stored = requireRevision(missionID, await this.store.get(missionID), expectedRevision)
      assertNoPendingStop(stored)
      if (stored.status === "running") {
        return { started: false as const, mission: stored }
      }
      if (stored.status === "paused" && stored.runs.some(run => run.status === "running")) {
        throw new MissionStoreError("conflict", `Mission ${missionID} has a paused pass; resume it instead`)
      }
      const checkBudget = (doc: MissionDocV3, at: number) => {
        if (launchBudgetSpent(doc, at)) throw new MissionStoreError("conflict", `Mission ${missionID} launch budget exhausted`)
      }
      checkBudget(stored, this.now())
      if (stored.parentID || stored.pendingGoalClear) await this.store.assertCoordinator(stored, "activate")
      const { mission: current } = await this.ensureRootCoordinator(await this.native.finishGoalClear(stored))
      const liveRules = current.sessionID && (current.status === "paused" || current.status === "stopped")
        ? await this.native.requireScheduleInventory(current) : undefined
      const sessionID = current.sessionID ?? await this.createMissionSession(
        current.id, current.rootID, current.parentID, current.title, undefined, current.profiles?.coordinator)
      const { doc, waiting } = await this.store.updateForStart(current.id, current.revision, cur => {
        const startedAt = this.now()
        checkBudget(cur, startedAt)
        const runID = makeId("run")
        return {
          ...cur,
          ...(cur.schedules.some(s => s.enabled) ? nextPassPlan(cur) : {}),
          status: "running", sessionID, reportedRunID: undefined,
          ...(cur.autonomy ? { autonomy: begin(runID, startedAt, cur.autonomy.tokenBudget) } : {}),
          schedules: launchBudgetSpent(cur, startedAt, 1) ? cur.schedules.map(s => ({ ...s, enabled: false }))
            : liveRules ? reactivatedSchedules(cur, liveRules) : cur.schedules,
          ...(cur.goal ? { goal: resetGoalForNextPass(cur.goal, startedAt) } : {}),
          runs: [...cur.runs, { id: runID, trigger: "manual", status: "running", startedAt }],
        }
      }).catch(async error => {
        // A move can win during native creation. Only a definite refusal
        // permits cleanup; an unacknowledged write may own the session.
        if (!current.sessionID && error instanceof MissionStoreError) {
          await this.store.cleanupUnclaimedSessions([sessionID], id => this.native.removeSession(id)).catch(() => undefined)
        }
        throw error
      })
      for (const descendant of waiting) this.wake.recheckBranch(descendant)
      const started = await this.native.syncAutomations(doc, liveRules)
      const armed = await this.native.armGoal(started, undefined, undefined, true)
      if (armed.armed && armed.mission.status === "running") this.armedInThisProcess.add(started.id)
      if (ownsParentPublication(started, armed.mission)) await this.syncParentNode(armed.mission, ts)
      this.emit(armed.mission)
      return { started: true as const, launch: armed }
    })
    if (!startResult.started) {
      return { affectedIDs: [], mission: startResult.mission }
    }
    return { affectedIDs: [missionID], mission: await this.deliverOpening(startResult.launch) }
  }


  private get controlContext() {
    return { ...this.passContext, disarm: (id: string) => { this.armedInThisProcess.delete(id) } }
  }

  private pauseAutonomousTree(paused: MissionDocV3) {
    const committed = this.store.withReadRetry()
    return pauseAutonomousTree({
      ...this.controlContext, store: committed,
      syncParentNode: (doc, ts) => this.syncParentNode(doc, ts, { committed: true, store: committed }),
    }, paused, this.now, () => this.isAborted())
  }

  private get passContext() {
    return {
      store: this.store, native: this.native, signal: this.signal,
      terminalDecision: (doc: MissionDocV3) => this.autonomy.terminalDecision(doc),
      emit: (doc: MissionDocV3, before?: MissionDocV3) => this.emit(doc, before),
      recheckInstruction: (doc: MissionDocV3) => this.wake.recheckInstruction(doc),
      syncParentNode: (doc: MissionDocV3, ts: number, summary?: string) => this.syncParentNode(doc, ts, { summary }),
      confirmIdle: (doc: MissionDocV3, goal: Goal.State | null, busyAt: number, startedAt: number) =>
        this.idlePublication.defer(doc, goal?.id, busyAt, startedAt),
    }
  }

  handleGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void> {
    return this.reconciler.handleGoalChanged(sessionID, goal)
  }

  reconcileStartup(options: ReconcileStartupOptions = {}): Promise<number> {
    return this.reconciler.reconcileStartup(options)
  }

  forgetSessionAncestry(sessionID: string): void { this.idleHandler.forgetSessionParent(sessionID) }

  resolveSessionContext(
    sessionID: string,
    step = false,
  ): Promise<{ readonly role: "coordinator" | "task" | "descendant" | "none"; readonly missionID?: string; readonly taskKey?: string; readonly taskID?: string; readonly workerOrder?: number; readonly snippet?: string }> {
    return this.idleHandler.resolveSessionContext(sessionID, step)
  }

  buildContextInjection(sessionID: string): Promise<string | undefined> {
    return this.idleHandler.buildContextInjection(sessionID)
  }

  handleSessionIdle(
    sessionID: string,
    backgroundCount: number,
    ownedBackground = backgroundCount,
    accounting?: Promise<void>,
  ): Promise<void> {
    return this.idleHandler.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting)
  }

  readDocument(missionID: string, compact = false): Promise<MissionDocV3 | undefined> {
    return this.idleHandler.readDocument(missionID, compact)
  }

  readTree(missionID?: string, callerSessionID?: string): Promise<{ mission?: MissionDocV3; tree: MissionDocV3[]; rollup?: MissionTreeRollup }> {
    return this.idleHandler.readTree(missionID, callerSessionID)
  }

  listWithRollups(): Promise<Array<{ mission: MissionDocV3; rollup: MissionTreeRollup }>> {
    return this.idleHandler.listWithRollups()
  }
}
