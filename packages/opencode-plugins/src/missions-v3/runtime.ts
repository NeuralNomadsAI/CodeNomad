import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { AbsolutePath } from "@opencode/schema/schema"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { MissionAutonomy, activeRun, coordinatorView, newPass, openingInstruction, pendingText, withPendingUsage } from "./autonomy"
import {
  canCheckChildWake, confirmChildDelivery, matchesChildWait, pauseForChildren, pendingChildRepair, reserveChildWait, restartedChildWake, sameChildWake, wakeForChildren,
} from "./child-wait"
import type { EventEvaluatorDeps } from "./events"
import { beforeArming, confirmsCreation, contradictedReadback, lostRestartResume, matchesArming, pendingActivation, withoutOwnership } from "./goal-observation"
import { IdlePublication, type IdleCheck, type IdleResult } from "./idle-publication"
import { cleanupManagedSessions } from "./managed-sessions"
import { movingCalendar, withRegistrationMove } from "./registration-batches"
import {
  assertProfilesFit, assertSchedulesFit, isRestartResumable, isRunningShellPass, issuedGoal,
  MISSION_SESSION_PERMISSIONS, MissionNativeBridge, buildOpeningPrompt, coordinatorMarkerID, defaultRunShell, executionCreateFields,
  formatUpwardNotice, goalSnapshot, mapMissionStatusToNodeStatus, mapReportToNodeStatus, matchesRegistrationName, renderDescendantContext,
  firstLaunchStatus, lastPassOutcome, newScheduleGeneration, reactivatedSchedules, renderMissionContext, stripScheduleServerFields, type ArmGoalResult, type DueCaller, type MissionScheduleInput,
} from "./runtime-helpers"
import {
  assertAvailable, assertControlReady, assertNoPendingStop, assertNotPausing, childInterrupts, childWaitChanged,
  deferForTree, deferCoordinatorSignal, idleReads, nextObservation, observeIdle, pendingResume, readbackRevoked, replayPendingReports, revokeDuringControl,
  lifecycleBusy, markGoalControl, withGoalControl, withInstructionLock, withMissionDeletion, withMissionLifecycleLock,
  withMissionTreeChange, withMissionTreeControl, type IdleOrderHandle, type InstructionResult, type OpeningIdle, type TreeReplay,
} from "./runtime-locks"
import { getPlaybook } from "./playbooks"
import { pauseMissionTree } from "./runtime-pause"
import { stopMissionTree } from "./runtime-stop"
import {
  deliverLaunch, isScheduledPass, isShellPass, launchBudgetSpent, nextPassPlan,
  releaseDeferredTick, runScheduleTick, settleIdlePassLocked, settleUndeliveredLaunch,
  type ScheduleTickCaller, type ScheduleTickContext, type ScheduleTickResult,
} from "./runtime-schedule"
import {
  MISSION_OBJECTIVE_MAX, MISSION_SUMMARY_MAX, MISSION_TITLE_MAX, MISSION_V3_VERSION,
  beforeFirstPass, isTerminalMissionStatus, lastAdmittedRun, makeId, matchesDeferredTick, ownedByProject, passID, tickRuleKey, trimText,
  type MissionControlAction, type MissionDocV3, type MissionExecutionV3, type MissionNodeStatus, type MissionNodeV3,
  type MissionProfilesV3,
  type MissionReportOutcome, type MissionReportV3, type MissionRunV3, type MissionScheduleV3,
  type MissionStatus, type MissionTemplateId, type MissionTreeRollup,
} from "./schema"
import {
  MissionAncestorConflict, MissionStoreError, MissionStoreV3, allowsChildAdmission, assertChildAdmission, computeRollup, findOwnerInDocs,
  releasedWork, reportOrder, requireRevision, suspendedCalendar, uniqueSubMissionNodeKey, unlinkChild,
} from "./store"

export {
  MISSION_CONTEXT_MAX_BYTES, MISSION_GOAL_RESTART_REASON, MISSION_MAX_RESTART_RESUMES,
  MISSION_SESSION_PERMISSIONS, MISSION_TICK_CODE, buildGoalObjective,
} from "./runtime-helpers"
export type { ScheduleTickResult } from "./runtime-schedule"

export interface MissionChangedEvent {
  readonly missionID: string
  readonly rootID: string
  readonly revision: number
}

export interface CreateMissionInput {
  readonly tokenBudget?: number
  readonly parentID?: string | null
  readonly title: string
  readonly objective: string
  readonly notes?: string
  readonly template?: MissionTemplateId
  readonly schedules?: readonly (MissionScheduleV3 | MissionScheduleInput)[]
  readonly profiles?: MissionProfilesV3
  readonly sessionID?: string
  readonly start?: boolean
  readonly autoReport?: boolean
}

export interface UpdateMissionInput {
  readonly scheduleEnabled?: boolean
  readonly missionID: string
  readonly expectedRevision?: number
  readonly parentID?: string | null
  readonly title?: string
  readonly objective?: string
  readonly notes?: string
  readonly template?: MissionTemplateId
  readonly schedules?: readonly (MissionScheduleV3 | MissionScheduleInput)[]
  readonly profiles?: MissionProfilesV3
}

export interface TaskManageInput {
  readonly missionID: string
  readonly action: "create" | "update" | "interrupt"
  readonly key: string
  readonly title?: string
  readonly brief?: string
  readonly role?: string
  readonly blockedBy?: readonly string[]
  readonly status?: MissionNodeStatus
  readonly sessionID?: string
  readonly summary?: string
}

export interface ReportMissionInput {
  readonly callerSessionID: string
  readonly waitForChildren?: boolean
  readonly workerTaskID?: string
  readonly workerOrder?: number
  readonly missionID?: string
  readonly taskKey?: string
  readonly outcome: MissionReportOutcome
  readonly summary: string
  readonly evidence?: readonly string[]
  readonly next?: readonly string[]
  /** The role's structured deliverable (its playbook report contract). */
  readonly artifact?: unknown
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

export interface ReconcileStartupOptions {
  readonly missionIDs?: readonly string[]
  readonly retryDelayMs?: number
  readonly maxUnavailableRetries?: number
}

const DEFAULT_RECONCILE_RETRY_DELAY_MS = 200
const DEFAULT_RECONCILE_UNAVAILABLE_RETRIES = 2

interface ReportTarget {
  id: string
  waitRevision?: number
  runID?: string
  coordinator?: string
  task?: { id: string; sessionID?: string; order: number | "evidence" }
}

type Reconciliation = "reconciled" | "noop" | "unavailable"
type ReleasedPass = { wait: NonNullable<MissionDocV3["goal"]>["childWait"]; restart?: Goal.State }

// A refused command can replace the queued receipt before verification fails.
// Only advance the repair receipt; keep the original pass, goal and result.
function reconcileDelivery(
  delivery: Awaited<ReturnType<typeof wakeForChildren>>, released: ReleasedPass | undefined, settled: "noop" | "reconciled",
): Reconciliation {
  if (delivery.outcome !== "unavailable") return settled
  if (released && delivery.mission.goal?.childWait) {
    released.wait = delivery.mission.goal.childWait
    released.restart = undefined
  }
  return "unavailable"
}

/** Only publish the initiating operation while it still owns the parent link.
 * A replayed report can change that link without ending the pass (blocked). */
function ownsParentPublication(before: MissionDocV3, after: MissionDocV3) {
  return after.status === "running" && after.sessionID === before.sessionID && passID(after) === passID(before)
    && before.coordinatorReportID === after.coordinatorReportID
}

function awaitedChildren(doc: MissionDocV3) {
  return doc.status === "running" && doc.autonomy?.phase === "children" ? doc.autonomy.waiting : undefined
}

function sleepWithSignal(ms: number, signal?: AbortSignal): Promise<boolean> {
  if (signal?.aborted) return Promise.resolve(false)
  if (ms <= 0) return Promise.resolve(true)
  return new Promise<boolean>(resolve => {
    const onAbort = () => {
      clearTimeout(timer)
      resolve(false)
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort)
      resolve(!signal?.aborted)
    }, ms)
    timer.unref?.()
    signal?.addEventListener("abort", onAbort, { once: true })
  })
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
  private readonly wakeRetries = new Map<string, MissionDocV3["goal"]>()

  constructor(
    private readonly ctx: Plugin.Context,
    readonly store: MissionStoreV3,
    private readonly options: MissionRuntimeOptions = {},
  ) {
    this.now = options.now ?? Date.now
    this.runShell = options.runShell ?? defaultRunShell
    this.signal = options.signal
    this.idlePublication = new IdlePublication(check => this.confirmIdle(check), this.signal)
    this.native = new MissionNativeBridge(ctx, store, this.now, this.signal)
    const committed = store.withReadRetry()
    this.autonomy = new MissionAutonomy(ctx, committed, this.native, this.now, (doc, before) => this.emit(doc, before),
      (id, expectedRevision) => pauseMissionTree({
        ...this.controlContext, store: committed,
        syncParentNode: (doc, ts) => this.syncParentNode(doc, ts, { committed: true, store: committed }),
      }, id, expectedRevision, false, this.now()),
      (child, summary, check) => this.syncParentNode(child, this.now(), {
        committed: true, store: check ? committed.withReadRetry(2) : committed,
        summary, registered: check?.remaining, inline: check?.inline,
      }),
      (doc, busyAt) => this.idlePublication.defer(coordinatorView(doc), undefined, busyAt, activeRun(doc)?.startedAt ?? 0),
      this.signal, options.reconcileRetryDelayMs)
  }

  private isAborted(): boolean {
    return this.signal?.aborted === true
  }

  private emit(doc: MissionDocV3, before?: MissionDocV3): void {
    this.autonomy.track(doc)
    this.trackChildDelivery(doc)
    this.idlePublication.changed(coordinatorView(doc))
    // Acknowledgement, quota and settlement all lift the same child gate.
    // Explicit tree Resume drains its own snapshot on successful delivery.
    const opening = before?.pendingInstruction
    if (opening && doc.autonomy && !doc.pendingInstruction && allowsChildAdmission(doc)
      && doc.sessionID === opening.sessionID && passID(doc) === opening.runID
      && doc.nodes.some(n => n.kind === "mission")) {
      void this.retryReconciliation(() => this.recheckOpeningChildren(doc)).catch(() => undefined)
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
   * session and the cleared IDs land in one write. A restart in between leaves either the old child session (upgraded
   * again) or no Automation IDs (recreated by `syncAutomations`).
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
    const switched = await withRegistrationMove(this.store.projectToken, doc, withdrawals =>
      native.moveCoordinator(doc, sessionID, inventory, withdrawals, caller))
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
    const registered = child.status === "idle" && await this.native.hasFutureLaunch(child, async checked => {
      current = checked
    }, true)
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
    const parent = await this.updateParentNode(child, ts, change, options.committed, options.store, options.summary)
    // A scheduled pass can settle at idle without a coordinator report.
    // Release the child lock independently of the parent's lifecycle lock.
    if (parent?.autonomy && child.status !== "running") {
      // An inline availability check already owns the parent's decision.
      // Only a deferred check needs to queue another wake after publication.
      if (!options.inline) await this.checkAutonomousParent(parent)
    } else if (settled && parent?.goal?.childResult === child.id) {
      void this.wakeParent(parent).catch(() => undefined)
    } else if (parent && (child.status === "paused" || child.status === "stopped")) {
      // A retried control may be publishing an already committed departure.
      this.recheckChildWait(parent)
    }
  }

  private async updateParentNode(
    child: MissionDocV3, ts: number, change: { status?: MissionNodeStatus; summary?: string },
    replay = false, store = this.store, passSummary?: string,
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
      && (link.status === change.status || (link.status === "pending" && change.status === "ready"))) return
    const betweenPasses = (child.status === "idle" || child.status === "paused")
      && child.runs.at(-1)?.status !== "running" && change.summary === undefined && !settled
    const updated = await store.update(parent.id, undefined, cur => ({
      ...cur,
      ...((change.summary !== undefined || settled) && child.autoReport && cur.goal?.childWait
        ? { goal: { ...cur.goal, childResult: child.id } } : {}),
      nodes: cur.nodes.map(n =>
        n.kind === "mission" && n.childMissionID === child.id
          ? { ...n, title: child.title, brief: trimText(child.objective, 240), ...change,
              ...(betweenPasses && !first && (n.status === "completed" || n.status === "failed")
                ? { status: n.status } : {}),
              ...(settled && child.autoReport && change.summary === undefined
                && (cur.goal?.childWait || awaitedChildren(cur)?.includes(child.id)) ? { summary: passSummary } : {}),
              ...(child.sessionID ? { sessionID: child.sessionID } : {}), updatedAt: ts }
          : n,
      ),
    }), committed ? "retry" : change.status === "running" ? "confirm" : undefined)
    this.emit(updated)
    return updated
  }

  async createMission(input: CreateMissionInput): Promise<MissionDocV3> {
    const ts = this.now()
    const parentID = input.parentID ?? null
    const parent = parentID ? await this.store.get(parentID) : undefined
    if (parentID && !parent) throw new MissionStoreError("not-found", `Parent mission ${parentID} not found`)
    if (parent) assertNoPendingStop(parent)
    assertProfilesFit(input.profiles, input.template ?? "custom")
    assertSchedulesFit(input.schedules)
    if (input.tokenBudget !== undefined && (input.sessionID || !Number.isSafeInteger(input.tokenBudget) || input.tokenBudget <= 0)) {
      throw new MissionStoreError("invalid", "Expected a positive token budget")
    }
    let adoptedMarkerID: string | undefined
    if (input.sessionID !== undefined) {
      if (!input.sessionID.trim()) {
        throw new MissionStoreError("invalid", "Session ID cannot be empty")
      }
      // The Mission switches its coordinator's agent and model: only this project's conversations can be adopted.
      const info = await this.native.runSafe(
        this.ctx.session.get({ sessionID: Session.ID.make(input.sessionID) }).pipe(Effect.map(v => v as Session.Info | undefined)), undefined)
      if (!info || info.id !== input.sessionID || !ownedByProject(info.projectID, info.location?.directory, this.store.projectID, this.store.projectCanonical)) {
        throw new MissionStoreError("invalid", `Session ${input.sessionID} is not a conversation of this project`)
      }
      // A coordinator must be a root conversation: a subagent conversation could not delegate its tasks.
      if (info.parentID) throw new MissionStoreError("invalid", `Session ${input.sessionID} is a subagent conversation`)
      const existingOwner = await this.store.findOwnerBySessionID(input.sessionID)
      if (existingOwner) {
        throw new MissionStoreError(
          "conflict",
          existingOwner.node
            ? `Session ${input.sessionID} is already owned by ${existingOwner.node.kind} ${existingOwner.node.key} in mission ${existingOwner.mission.id}`
            : `Session ${input.sessionID} is already owned by mission ${existingOwner.mission.id}`,
        )
      }
      const marker = info.metadata?.["codenomad.mission"]
      if (marker !== undefined) {
        adoptedMarkerID = coordinatorMarkerID(marker)
        if (!adoptedMarkerID) throw new MissionStoreError("conflict", "Invalid Mission coordinator marker")
      }
    }

    const id = makeId("msn")
    const rootID = parent ? parent.rootID : id
    const title = trimText(input.title, MISSION_TITLE_MAX)
    const objective = trimText(input.objective, MISSION_OBJECTIVE_MAX)
    const schedules: MissionScheduleV3[] = (input.schedules ?? []).map(item => {
      const clean = stripScheduleServerFields(item)
      return { ...clean, id: clean.id || makeId("sch") }
    })
    const hasSchedules = schedules.some(s => s.enabled)
    const shouldStart = input.start ?? !hasSchedules
    const initialStatus: MissionStatus = shouldStart ? "running" : hasSchedules ? "idle" : "draft"
    if (parent && initialStatus !== "draft") assertChildAdmission(parent)

    const sessionID = input.sessionID
      ?? await this.createMissionSession(id, rootID, parentID, title, undefined, input.profiles?.coordinator)

    const runs: MissionRunV3[] = shouldStart
      ? [{ id: makeId("run"), trigger: parent ? "parent" : "manual", status: "running", startedAt: ts }]
      : []

    const created = await this.native.withLaunchLock(id, async begin => {
      let doc = await withMissionTreeChange(this.store, id, parentID, async () => {
        const child = await this.store.create({
          version: MISSION_V3_VERSION, id, projectID: this.store.projectID, projectCanonical: this.store.projectCanonical,
          parentID, rootID, title, objective, ...(input.notes ? { notes: input.notes } : {}),
          template: input.template ?? "custom", status: initialStatus, sessionID, adoptedMarkerID,
          ...(input.profiles ? { profiles: input.profiles } : {}),
          ...(!input.sessionID && this.options.driver !== "native" ? { autonomy: begin(runs[0]?.id, ts, input.tokenBudget) } : {}),
          autoReport: input.autoReport ?? (parentID !== null),
          nodes: [], schedules, runs, reports: [], revision: 1, createdAt: ts, updatedAt: ts,
        }).catch(async error => {
          if (error instanceof MissionStoreError) throw error
          const saved = await this.store.get(id)
          if (saved?.sessionID === sessionID && saved.parentID === parentID) return saved
          throw error
        })
        if (parent) {
          const linked = await this.store.update(parent.id, undefined, cur => ({
            ...cur,
            nodes: [...cur.nodes, {
              id: makeId("nod"), key: uniqueSubMissionNodeKey(cur.nodes, id), kind: "mission", title,
              brief: trimText(objective, 240), status: mapMissionStatusToNodeStatus(initialStatus), blockedBy: [],
              childMissionID: id, sessionID, createdAt: ts, updatedAt: ts,
            }],
          })).catch(async error => {
            // A rejected write may already have landed. Never undo a confirmed attachment.
            const saved = await this.store.get(parent.id)
            if (saved?.nodes.some(n => n.kind === "mission" && n.childMissionID === id)) return saved
            await this.store.remove(id)
            throw error
          })
          this.emit(linked)
        }
        return child
      }).catch(async error => {
        if (!input.sessionID && !await this.store.get(id)) await this.native.removeSession(sessionID)
        throw error
      })

      // This Mission ID has just been allocated: it cannot own any prior registrations.
      doc = await this.native.syncAutomations(doc, [])
      if (doc.status !== initialStatus || (doc.parentID && firstLaunchStatus(doc) === "failed")) {
        await this.syncParentNode(doc, this.now())
      }
      const launch = shouldStart ? await this.native.armGoal(doc) : { mission: doc, armed: false, changed: false }
      if (launch.armed && launch.mission.status === "running") this.armedInThisProcess.add(doc.id)
      this.emit(launch.mission)
      return launch
    })
    return shouldStart ? this.deliverOpening(created) : created.mission
  }

  private async deliverOpening(launch: ArmGoalResult): Promise<MissionDocV3> {
    const started = launch.mission
    if (!started.sessionID || started.status !== "running") return started
    const delivery = await deliverLaunch(this.passContext, launch, buildOpeningPrompt(started), this.now)
    if (delivery === "queued") return started
    return (await this.store.get(started.id)) ?? started
  }

  async updateMission(input: UpdateMissionInput): Promise<MissionDocV3> {
    return withMissionLifecycleLock(this.store.projectToken, input.missionID, async () => {
      const edit = (cur: MissionDocV3): MissionDocV3 => {
        if (input.profiles !== undefined || input.template !== undefined) {
          assertProfilesFit(input.profiles ?? cur.profiles, input.template ?? cur.template)
        }
        assertSchedulesFit(input.schedules)
        let schedules = cur.schedules
        if (input.schedules !== undefined) {
          const prevById = new Map(cur.schedules.map(s => [s.id, s]))
          schedules = input.schedules.map(raw => {
            const clean = stripScheduleServerFields(raw)
            const id = clean.id || makeId("sch")
            const prev = prevById.get(id)
            if (!prev) return { ...clean, id, generation: newScheduleGeneration() }
            const conditionsChanged = JSON.stringify(prev.conditions ?? []) !== JSON.stringify(clean.conditions ?? [])
            const triggerChanged = !isDeepStrictEqual(prev.trigger, clean.trigger)
            const retained = !triggerChanged && matchesRegistrationName(prev, clean.name) && prev.enabled === clean.enabled
            const newOneShot = clean.trigger.type === "at" && triggerChanged
            return {
              ...clean,
              id,
              generation: retained ? prev.generation : newScheduleGeneration(),
              ...(retained && prev.automationID ? { automationID: prev.automationID } : {}),
              ...(!triggerChanged && prev.oneShotDueAt !== undefined ? { oneShotDueAt: prev.oneShotDueAt } : {}),
              ...(!conditionsChanged && prev.checkpoints ? { checkpoints: prev.checkpoints } : {}),
              ...(!newOneShot && prev.lastTickAt !== undefined ? { lastTickAt: prev.lastTickAt } : {}),
              ...(!newOneShot && prev.lastRunID !== undefined ? { lastRunID: prev.lastRunID } : {}),
              ...(!newOneShot && prev.lastOutcome !== undefined ? { lastOutcome: prev.lastOutcome } : {}),
            }
          })
        }
        assertNoPendingStop(cur)
        let status = cur.status
        const inProgress = status === "running" || cur.runs.some(r => r.status === "running")
        if (input.scheduleEnabled !== undefined) {
          const removingPaused = !input.scheduleEnabled && status === "paused" && cur.schedules.length && !schedules.length
          if ((!removingPaused && !schedules.some(s => s.enabled)) || inProgress) {
            throw new MissionStoreError("invalid", "Use Mission controls during an active pass")
          }
          status = input.scheduleEnabled ? "idle" : "paused"
        } else if (cur.schedules.length && !schedules.length && !inProgress
          && (status === "idle" || status === "paused" || (status === "failed" && beforeFirstPass(cur)))) {
          const last = lastAdmittedRun(cur)?.status
          status = last === "completed" || last === "failed" || last === "stopped" ? last : "draft"
        }
        const parentID = input.parentID === undefined ? cur.parentID : input.parentID
        const autoReport = parentID === cur.parentID ? cur.autoReport : parentID !== null && (cur.parentID === null || cur.autoReport)
        // Existing receipts include the display name. Rebind only that field
        // on a verified receipt; pruning still checks the entire saved rule.
        const deferredTicks = cur.deferredTicks?.map(tick => {
          const old = cur.schedules.find(s => s.id === tick.scheduleID)
          const rule = schedules.find(s => s.id === tick.scheduleID)
          if (!old || !rule || old.name === rule.name || !matchesRegistrationName(old, rule.name)
            || !matchesDeferredTick(cur, old, tick)) return tick
          return { ...tick, ruleKey: tickRuleKey({ ...old, name: rule.name }) }
        })
        return {
          ...cur, status, schedules, parentID, autoReport, deferredTicks,
          // A failed registration can be the sole evidence of suspension.
          // Keep that evidence before replacing or disabling the rule.
          calendarSuspended: suspendedCalendar(cur) || (cur.status !== "paused" && input.scheduleEnabled === false) || undefined,
          ...(input.title !== undefined ? { title: trimText(input.title, MISSION_TITLE_MAX) } : {}),
          ...(input.objective !== undefined ? { objective: trimText(input.objective, MISSION_OBJECTIVE_MAX) } : {}),
          ...(input.notes !== undefined ? { notes: input.notes } : {}),
          ...(input.template !== undefined ? { template: input.template } : {}),
          ...(input.profiles !== undefined ? { profiles: input.profiles } : {}),
        }
      }
      let calendar: Awaited<ReturnType<MissionNativeBridge["planCalendarMove"]>>
      const commit = (mutate: (cur: MissionDocV3) => MissionDocV3, revision?: number, validateOnly = false) => this.store.updateWithReparent(
        input.missionID, revision, mutate,
        (child, existing, parent, ts) => ({
          id: existing?.id ?? makeId("nod"),
          key: existing?.key ?? uniqueSubMissionNodeKey(parent.nodes, child.id),
          kind: "mission",
          title: child.title,
          brief: trimText(child.objective, 240),
          status: firstLaunchStatus(child, calendar?.remaining) ?? mapMissionStatusToNodeStatus(child.status),
          blockedBy: existing ? [...existing.blockedBy] : [],
          childMissionID: child.id,
          ...(child.sessionID ? { sessionID: child.sessionID } : {}),
          summary: child.autoReport ? child.summary ?? existing?.summary : undefined,
          createdAt: existing?.createdAt ?? ts,
          updatedAt: ts,
        }),
        id => !!pendingResume(this.store.projectToken, id),
        validateOnly,
        calendar?.settle,
      )
      const save = (mutate: (cur: MissionDocV3) => MissionDocV3, revision?: number) => input.parentID === undefined
        ? commit(mutate, revision)
        : withMissionTreeChange(this.store, input.missionID, input.parentID, () => commit(mutate, revision))
      const persist = async () => {
        const calendarEdit = input.schedules !== undefined || input.scheduleEnabled !== undefined
        if (!calendarEdit && !input.parentID) return save(edit, input.expectedRevision)
        const current = requireRevision(input.missionID, await this.store.get(input.missionID), input.expectedRevision)
        if (!calendarEdit) {
          calendar = await this.native.planCalendarMove(current)
          return save(edit, current.revision)
        }
        const proposed = edit(current)
        const { doc: plan } = await commit(() => proposed, current.revision, true)
        const candidate = await this.resolveCalendarCoordinator({ ...proposed, rootID: plan.rootID }, current)
        return this.native.saveScheduleEdit(current, candidate, (doc, plan) => {
          calendar = plan
          return save(() => doc, current.revision)
        }, async restored => {
          this.emit(await this.reconcileCalendarLink(current, restored))
        })
      }
      const { doc, changedDocs, waiting } = await persist()
      for (const changed of changedDocs) {
        this.emit(changed)
        if (changed.id !== doc.parentID && !changed.autonomy) this.recheckChildWait(changed)
        if (changed.autonomy?.waiting?.includes(doc.id)) await this.checkAutonomousParent(changed)
      }
      if (doc.parentID && !changedDocs.some(d => d.id === doc.parentID)
        && (input.schedules !== undefined || input.scheduleEnabled !== undefined)) {
        const parent = await this.store.get(doc.parentID, true)
        if (parent?.autonomy) await this.checkAutonomousParent(parent)
      }
      for (const released of waiting) this.recheckBranch(released)
      this.emit(doc)
      return doc
    })
  }

  async manageTask(input: TaskManageInput): Promise<MissionDocV3> {
    const ts = this.now()
    const mission = await this.store.get(input.missionID)
    if (!mission) throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)
    assertAvailable(this.store.projectToken, mission.id)
    assertNotPausing(this.store.projectToken, mission.id)
    assertNoPendingStop(mission)
    if (mission.status === "stopped" && input.status === "running") {
      throw new MissionStoreError("conflict", `Mission ${mission.id} is stopped`)
    }

    if (input.action === "interrupt") {
      const target = mission.nodes.find(n => n.key === input.key && n.kind === "task")
      if (!target) throw new MissionStoreError("not-found", `Task ${input.key} not found`)
      const sid = target.sessionID
      const cancel = () => this.store.update(mission.id, undefined, cur => {
        const task = cur.nodes.find(n => n.kind === "task" && n.id === target.id)
        if (!task || task.sessionID !== target.sessionID || task.status !== target.status
          || cur.workerOrder?.[task.id] !== mission.workerOrder?.[task.id]) {
          throw new MissionStoreError("conflict", `Task ${input.key} changed during interruption`)
        }
        return { ...cur, nodes: cur.nodes.map(n => n === task ? { ...n, status: "cancelled", updatedAt: this.now() } : n) }
      })
      const updated = sid ? await this.store.withControlSessions([mission], async owns => {
        if (!owns(mission, sid) || !await this.native.interruptAssignedSession(sid, mission)) {
          throw new MissionStoreError("conflict", `Task ${input.key} changed or could not be interrupted`)
        }
        return cancel()
      }, target) : await cancel()
      this.emit(updated)
      return updated
    }

    const updated = await this.store.updateTask(mission.id, mission.revision, input, cur => {
      assertNotPausing(this.store.projectToken, mission.id)
      if (input.action === "create") {
        if (cur.nodes.some(n => n.key === input.key)) throw new MissionStoreError("already-exists", `Node key ${input.key} already exists`)
        const blockedBy = [...(input.blockedBy ?? [])]
        const status = input.status ?? (blockedBy.length > 0 ? "pending" : "ready")
        const nextNode: MissionNodeV3 = {
          id: makeId("nod"), key: input.key, kind: "task", title: trimText(input.title ?? input.key, MISSION_TITLE_MAX),
          brief: input.brief ?? "", role: input.role ?? getPlaybook(cur.template).roles[0]!, status,
          blockedBy, ...(input.sessionID ? { sessionID: input.sessionID } : {}),
          ...(input.summary ? { summary: trimText(input.summary, MISSION_SUMMARY_MAX), summaryStatus: status } : {}), createdAt: ts, updatedAt: ts,
        }
        return { ...cur, nodes: [...cur.nodes, nextNode] }
      }
      const task = cur.nodes.find(n => n.key === input.key && n.kind === "task")
      if (!task) throw new MissionStoreError("not-found", `Task ${input.key} not found`)
      // A cancelled task never comes back: its replacement is a new task.
      if (task.status === "cancelled" && input.status !== undefined && input.status !== "cancelled") {
        throw new MissionStoreError("invalid", `Task ${input.key} is cancelled; create a replacement task instead`)
      }
      return {
        ...cur,
        nodes: cur.nodes.map(n => n.key !== input.key || n.kind !== "task" ? n : {
          ...n,
          ...(input.title !== undefined ? { title: trimText(input.title, MISSION_TITLE_MAX) } : {}),
          ...(input.brief !== undefined ? { brief: input.brief } : {}),
          ...(input.role !== undefined ? { role: input.role } : {}),
          ...(input.blockedBy !== undefined ? { blockedBy: [...input.blockedBy] } : {}),
          ...(input.status !== undefined ? { status: input.status } : {}),
          ...(input.sessionID !== undefined ? { sessionID: input.sessionID } : {}),
          ...(input.summary !== undefined ? { summary: trimText(input.summary, MISSION_SUMMARY_MAX), summaryStatus: input.status ?? n.status } : {}),
          updatedAt: ts,
        }),
      }
    })
    this.emit(updated)
    return updated
  }

  async report(input: ReportMissionInput): Promise<{ mission: MissionDocV3; report: MissionReportV3; notifiedParent: boolean }> {
    const ts = this.now()
    let owner: { mission: MissionDocV3; node?: MissionNodeV3 } | undefined
    if (input.missionID !== undefined) {
      const mission = await this.store.get(input.missionID)
      if (mission) owner = findOwnerInDocs([mission], input.callerSessionID) ?? { mission }
    } else {
      owner = await this.store.findOwnerBySessionID(input.callerSessionID)
    }
    if (!owner?.mission) throw new MissionStoreError("not-found", "No Mission associated with caller session")

    const targetMission = owner.mission
    const taskKey = input.taskKey ?? (owner.node?.kind === "task" ? owner.node.key : undefined)
    if (input.waitForChildren && (input.outcome !== "progress" || taskKey !== undefined || targetMission.sessionID !== input.callerSessionID)) {
      throw new MissionStoreError("invalid", "Only the coordinator can wait on a Mission progress report")
    }
    if (taskKey === undefined && targetMission.sessionID && input.callerSessionID !== targetMission.sessionID) {
      const callerOwner = await this.store.findOwnerBySessionID(input.callerSessionID)
      if (callerOwner?.node?.kind === "task") {
        throw new MissionStoreError("invalid", "Task worker sessions cannot submit Mission-level reports")
      }
    }
    const task = taskKey === undefined ? undefined : targetMission.nodes.find(n => n.kind === "task" && n.key === taskKey)
    if (taskKey !== undefined && !task) {
      throw new MissionStoreError("not-found", `Task ${taskKey} not found in mission ${targetMission.id}`)
    }
    // The coordinator owns the record of a cancellation even after the worker moves on.
    const evidence = task?.status === "cancelled" && input.taskKey !== undefined
      && input.callerSessionID === targetMission.sessionID && input.workerTaskID === undefined
    const order = evidence ? "evidence" : task ? reportOrder(targetMission, task.id) : 0
    if (typeof order === "object" || (input.workerOrder !== undefined && input.workerOrder !== order)
      || (input.workerTaskID !== undefined && (task?.id !== input.workerTaskID || task.sessionID !== input.callerSessionID))) {
      throw new MissionStoreError("conflict", `Task ${taskKey} changed during reporting`)
    }
    const reportEntry: MissionReportV3 = {
      id: makeId("rpt"), ...(taskKey ? { nodeKey: taskKey } : {}), sessionID: input.callerSessionID,
      outcome: input.outcome, summary: trimText(input.summary, MISSION_SUMMARY_MAX),
      evidence: [...(input.evidence ?? [])], next: [...(input.next ?? [])], createdAt: ts,
      ...(input.artifact !== undefined ? { artifact: input.artifact } : {}),
    }

    // The pass is already settled. Cleanup may be waiting for this callback
    // while holding the lifecycle lock for the next launch.
    if (!task && targetMission.status !== "running" && !pendingResume(this.store.projectToken, targetMission.id)) {
      assertAvailable(this.store.projectToken, targetMission.id)
      if (targetMission.autonomy) throw new MissionStoreError("invalid", "Mission is not running")
      const mission = await this.store.update(targetMission.id, undefined, cur => ({
        ...cur, reports: [...cur.reports, reportEntry],
      }), "confirm")
      this.emit(mission)
      return { mission, report: reportEntry, notifiedParent: false }
    }

    return this.applyReport({
      id: targetMission.id, runID: passID(targetMission), coordinator: targetMission.sessionID,
      waitRevision: input.waitForChildren ? targetMission.revision : undefined,
      task: task && { id: task.id, sessionID: task.sessionID, order },
    }, reportEntry)
  }

  private async applyReport(
    target: ReportTarget, reportEntry: MissionReportV3,
    recovery?: TreeReplay,
  ): Promise<{ mission: MissionDocV3; report: MissionReportV3; notifiedParent: boolean }> {
    const { createdAt: ts, nodeKey: taskKey, outcome, sessionID: caller } = reportEntry
    const { projectToken } = this.store
    const { id } = target
    assertAvailable(projectToken, id)
    const isFinal = outcome === "completed" || outcome === "failed"
    const checkCompletion = (doc: MissionDocV3) => {
      if (doc.autonomy && outcome === "completed" && doc.nodes.some(n => !["completed", "cancelled", "failed"].includes(n.status))) {
        throw new MissionStoreError("invalid", "Resolve open tasks and sub-Missions before completing the Mission")
      }
    }
    const append = (cur: MissionDocV3) => recovery ? cur : { ...cur, reports: [...cur.reports, reportEntry] }
    const samePass = (doc: MissionDocV3) => doc.sessionID === target.coordinator && passID(doc) === target.runID
    const assigned = (doc: MissionDocV3) => doc.nodes.find(n => n.kind === "task" && n.key === taskKey
      && n.id === target.task?.id && n.sessionID === target.task.sessionID)
    const record = async () => {
      let deferred = false
      let recorded = false
      const worker = target.task?.sessionID && target.task.sessionID !== target.coordinator && target.task.order !== "evidence"
        ? { id: target.task.id, sessionID: target.task.sessionID, order: target.task.order, byCoordinator: caller === target.coordinator }
        : undefined
      const write = this.store.update(id, undefined, cur => {
        recorded = true
        const task = taskKey === undefined ? undefined : assigned(cur)
        if (taskKey !== undefined && (!task || !samePass(cur) || (target.task?.order === "evidence" && task.status !== "cancelled"))) {
          throw new MissionStoreError("conflict", `Task ${taskKey} changed during reporting`)
        }
        // Cleanup belongs to the coordinator. An assigned worker can still
        // finish its own task, but progress cannot restart a settled pass.
        // A V2 finish can survive without a run receipt.
        const run = activeRun(cur) ?? cur.runs.at(-1)
        const evidenceOnly = task?.status === "cancelled" || (task && typeof cur.workerOrder?.[task.id] === "object")
          || !!cur.pendingStopSessionIDs || cur.status === "stopped"
          || (outcome === "progress" && (run ? run.status !== "running" : isTerminalMissionStatus(cur.status)))
        if (!task && samePass(cur) && pendingResume(projectToken, id)) checkCompletion(cur)
        // Both kinds of report take their FIFO position inside the same storage lock.
        deferred = !evidenceOnly && !recovery && deferForTree(projectToken, id, async replay => {
          if (!await confirmed) return
          const current = await this.store.get(id, true)
          if (!current || current.pendingStopSessionIDs || current.status === "stopped" || !samePass(current)
            || (taskKey !== undefined && !assigned(current))) return
          await this.applyReport(target, reportEntry, replay)
        }, task ? "task" : isFinal && samePass(cur) ? "final" : undefined)
        if (!task) return append(cur)
        // Deferred evidence becomes a result only when its guarded replay updates the task.
        reportEntry = { ...reportEntry, late: evidenceOnly || deferred }
        if (reportEntry.late) return append(cur)
        const status = mapReportToNodeStatus(outcome)
        return {
          ...cur,
          reports: recovery
            ? cur.reports.map(r => r.id === reportEntry.id ? { ...r, late: false } : r)
            : [...cur.reports, reportEntry],
          nodes: cur.nodes.map(n => n === task && n.kind === "task"
            ? { ...n, status, summaryStatus: status, summary: reportEntry.summary, updatedAt: ts } : n),
        }
      }, recovery ? "retry" : "confirm", worker)
      const confirmed = write.then(() => true, () => false)
      const updated = await write
      // Stale replay skips the mutation under the project lock. Its evidence is already stored.
      if (recorded) this.emit(updated)
      return { updated, deferred: deferred || !recorded }
    }
    if (taskKey !== undefined) {
      const { updated, deferred } = await record()
      const task = updated.nodes.find(n => n.key === taskKey)!
      const notifiedParent = !deferred && !reportEntry.late && !isShellPass(updated) && caller !== updated.sessionID
        && await this.native.notifyMission(updated, formatUpwardNotice("Task", task.title, reportEntry), recovery)
      return { mission: updated, report: reportEntry, notifiedParent }
    }

    let blocked = false
    const { updated, parent } = await withMissionLifecycleLock(projectToken, id, async () => {
      const fresh = requireRevision(id, await this.store.get(id, !!recovery))
      // Keep late evidence without settling another pass or overriding a control action.
      if (fresh.status !== "running" || isShellPass(fresh) || !samePass(fresh)) {
        const updated = recovery ? fresh : await this.store.update(fresh.id, undefined, append, "confirm")
        this.emit(updated)
        return { updated, parent: undefined }
      }
      if (!this.autonomy.terminalDecision(fresh)) throw new MissionStoreError("conflict", "Mission token budget exhausted")
      const hasSchedules = fresh.schedules.some(s => s.enabled)
      // A programmed Mission's launch, completed or failed, returns it to idle for the next launch.
      const nextStatus: MissionStatus = !isFinal ? fresh.status : hasSchedules ? "idle" : outcome
      const pendingGoalClear = !fresh.autonomy && isFinal && recovery && this.native.pendingGoalClear(fresh, recovery)
      const requested = target.waitRevision === fresh.revision && !recovery
      const wait = requested && !fresh.autonomy ? await reserveChildWait(this.passContext, fresh) : undefined

      let next = await this.store.update(fresh.id, undefined, cur => {
        cur = withPendingUsage(projectToken, cur)
        checkCompletion(cur)
        return {
          ...append(cur), status: nextStatus, summary: reportEntry.summary, coordinatorReportID: reportEntry.id,
          ...(cur.autonomy && isFinal ? { autonomy: { ...cur.autonomy, phase: "finished" as const } } : {}),
          ...(cur.autonomy && outcome === "blocked" ? { status: "paused" as const, autonomy: { ...cur.autonomy, phase: "blocked" as const } } : {}),
          ...(isFinal ? { reportedRunID: target.runID } : {}),
          ...(wait && cur.revision === fresh.revision ? { goal: { ...cur.goal!, childWait: wait, childResult: undefined } } : {}),
          ...(isFinal && cur.goal?.childWait ? { goal: { ...cur.goal, childWait: undefined } } : {}),
          ...(pendingGoalClear ? { pendingGoalClear } : {}),
          runs: isFinal ? cur.runs.map(run =>
            run.id === target.runID && run.status === "running"
              ? { ...run, status: outcome, endedAt: ts, summary: reportEntry.summary }
              : run,
          ) : cur.runs,
        }
      }, recovery ? "retry" : "confirm")
      blocked = next.status === "paused" && next.autonomy?.phase === "blocked"
      if (next.autonomy && next.status === "paused") next = await this.autonomy.pauseWorkers(next)
      if (wait && next.goal?.childWait) {
        const waiting = next
        const paused = await pauseForChildren(this.passContext, next, this.now)
        next = (await this.wakeParentLocked(paused)).mission
        if (!ownsParentPublication(waiting, next)) return { updated: next, parent: undefined }
      }
      if (isFinal) {
        this.native.cancelPrompts(next.id)
        this.armedInThisProcess.delete(next.id)
        if (next.pendingGoalClear) next = await this.native.finishGoalClear(next).catch(() => next)
        else if (!recovery) next = await this.native.clearGoal(next, undefined, true)
        next = await this.native.reconcileAutomations(next)
      }
      this.emit(next, fresh)
      const checkingChildren = requested && !!next.autonomy
      if (checkingChildren) {
        // Verification publishes its own link repairs, even if nobody can
        // advance. Return the resulting plan without re-emitting the report.
        const reported = next
        next = await this.autonomy.reportWait(reported)
        if (!ownsParentPublication(reported, next)) return { updated: next, parent: undefined }
      }
      const parent = await this.updateParentNode(next, ts, {
        status: mapReportToNodeStatus(outcome), ...(next.autoReport ? { summary: reportEntry.summary } : {}),
      }, blocked || !!recovery || checkingChildren)
      return { updated: next, parent }
    }, { replay: recovery, duringControl: async () => {
      // Keep the reservation until the queued write can register its effect.
      const pending = record()
      const registered = pending.then(() => undefined, () => undefined)
      deferForTree(projectToken, id, () => registered)
      const { updated } = await pending
      return { updated, parent: undefined }
    } }).finally(async () => {
      // The committed block owns its cascade even if parent publication fails.
      if (!blocked) return
      if (!recovery) await this.controlMission(id, "pause")
      else {
        // A replay still owns the resume reservation. Wait outside it and
        // guard the cascade against a newer pass or a subsequent resume.
        const resume = pendingResume(projectToken, id)
        if (resume) void resume.then(async () => {
          const current = await this.store.get(id, true)
          if (this.isAborted() || current?.status !== "paused" || current.autonomy?.phase !== "blocked"
            || !samePass(current) || current.coordinatorReportID !== reportEntry.id) return
          await this.controlMission(id, "pause", { expectedRevision: current.revision })
        }).catch(error => console.warn("Mission pause cascade failed", error))
      }
    })
    if (parent?.autonomy) {
      const delivered = isFinal || blocked || !recovery ? await this.checkAutonomousParent(parent) : false
      return { mission: updated, report: reportEntry, notifiedParent: updated.autoReport && delivered }
    }
    const notifiedParent = updated.autoReport && !!parent && !isShellPass(parent)
      && (parent.goal?.childWait
        ? await this.wakeParent(parent, recovery).catch(() => false)
        : await this.native.notifyMission(parent, formatUpwardNotice("Sub-mission", updated.title, reportEntry), recovery))
    return { mission: updated, report: reportEntry, notifiedParent }
  }

  private async checkAutonomousParent(parent: MissionDocV3) {
    if (parent.status !== "running" || parent.autonomy?.phase !== "children" || this.isAborted()) return false
    // A tree reservation may be waiting for this child to return.
    if (deferForTree(this.store.projectToken, parent.id, async () => {
      setImmediate(() => void this.autonomy.childChanged(parent.id).catch(() => undefined))
    })) return false
    if (lifecycleBusy(this.store.projectToken, parent.id)) {
      void this.autonomy.childChanged(parent.id).catch(() => undefined)
      return false
    }
    return this.autonomy.childChanged(parent.id)
  }

  /** Let the child mutation return before taking the parent's lifecycle lock.
   * A removed link can never deliver a report or another tool event. */
  private recheckChildWait(parent: MissionDocV3) {
    if (parent.autonomy) {
      void this.checkAutonomousParent(parent).catch(() => undefined)
      return
    }
    if (!canCheckChildWake(parent.goal?.childWait)) return
    setImmediate(() => {
      if (!this.isAborted()) void this.wakeParent(parent).catch(() => undefined)
    })
  }

  private async recheckOpeningChildren(parent: MissionDocV3): Promise<Reconciliation> {
    // Only retry the inventory, never the confirmed delivery.
    const store = this.store.withReadRetry()
    const docs = await store.list().catch(() => undefined)
    if (!docs) return "unavailable"
    const current = docs.find(d => d.id === parent.id)
    if (this.isAborted() || !current || !allowsChildAdmission(current) || !this.native.sameCoordinator(parent, current)) return "noop"
    const samePass = passID(current) === passID(parent)
    // The inventory may only become readable after new links or passes
    // have been created. Follow the branches present at publication.
    const linked = new Set(parent.nodes.flatMap(node => node.kind === "mission" ? [node.childMissionID] : []))
    const descendants = await store.descendantsOf(parent.id, docs.filter(doc =>
      doc.createdAt <= parent.updatedAt && (doc.parentID !== parent.id || linked.has(doc.id))))
    for (const child of releasedWork(descendants)) {
      if ((activeRun(child)?.startedAt ?? 0) > parent.updatedAt) continue
      // Across a restart only the descendant's own receipts and waits
      // survive. An idle observation alone belongs to the old release.
      if (!samePass && child.autonomy && !child.pendingInstruction && !child.deferredTicks?.length
        && child.autonomy.phase !== "children" && child.autonomy.phase !== "quota") continue
      this.recheckBranch(child)
    }
    return "reconciled"
  }

  private recheckInstruction(doc: MissionDocV3, trigger?: Goal.State | "release" | "confirm") {
    const instruction = doc.pendingInstruction
    const activation = typeof trigger === "object" ? trigger : undefined
    if (!instruction || (activation && (activation.status !== "active" || !doc.goal || !matchesArming(activation, doc.goal)))) return
    const mode = typeof trigger === "string" ? trigger : "recover"
    const check = async (replay?: TreeReplay, deadline?: number, attempt = 0): Promise<InstructionResult> => {
      if (this.isAborted()) return
      const result = await this.native.restoreInstruction(doc, replay, saved => {
        if (!this.isAborted()) this.emit(saved, doc)
      }, restore, mode, "retry")
      if (!result) return
      if (deadline !== undefined && !result.delivered) return "waiting"
      if (result.unconfirmed) return "unconfirmed"
      // The retry and its delivery proof belong to the message, even if
      // this reader unloaded during the receipt write.
      if (result.unavailable && attempt < DEFAULT_RECONCILE_UNAVAILABLE_RETRIES) return "unavailable"
      if (this.isAborted()) return result.delivered ? { delivered: result.delivered } : undefined
      const blocked = result.blocked ?? result.unavailable
      if (blocked?.autonomy) {
        const ctx = result.readFailed ? { ...this.passContext, ...this.native.failedDelivery(doc.id) } : this.passContext
        await settleUndeliveredLaunch(ctx, blocked, this.now, replay, "blocked")
      }
      if (result.refused) await settleUndeliveredLaunch(this.passContext, result.refused, this.now, replay)
      if (result.delivered) this.recheckBranch(result.delivered)
    }
    const restore = (replay?: TreeReplay): Promise<void> => withInstructionLock(this.store.projectToken, doc.id, instruction,
      (deadline, attempt) => check(replay, deadline, attempt), {
        read: attempt => check(undefined, undefined, attempt), signal: this.signal, delay: DEFAULT_RECONCILE_RETRY_DELAY_MS,
        project: this.store.projectToken, mission: doc.id,
        takeOver: delivered => {
          if (delivered.id !== doc.id || !this.native.sameCoordinator(doc, delivered)
            || delivered.runs.at(-1)?.id !== instruction.runID || delivered.autonomy?.turns !== doc.autonomy?.turns) return false
          this.emit(delivered, doc)
          this.recheckBranch(delivered)
          return true
        },
      })
    // Resume can precede activation. The prompt may await the very signal
    // confirming the queued command, so keep it out of that signal's drain.
    if (!activation && deferForTree(this.store.projectToken, doc.id, restore)) return
    setImmediate(() => {
      if (!this.isAborted()) void restore().catch(() => undefined)
    })
  }

  /** Descendants can leave Pause only after the parent has accepted its
   * opening. Use the tree's replay token: an opening can itself await Resume. */
  private async resumeOpening(doc: MissionDocV3, before: MissionDocV3, replay: TreeReplay) {
    const instruction = doc.pendingInstruction!
    let settled = false
    let delivered: MissionDocV3 | undefined
    const restore = async (deadline?: number, attempt = 0) => {
      if (this.isAborted()) return
      const mode = before.status === "running" || before.gracefulPause ? "release" : "recover"
      for (;;) {
        const result = await this.native.restoreInstruction(doc, replay, saved => this.emit(saved),
          async () => this.recheckInstruction(doc), mode, "rollback")
        if (this.isAborted() && !result?.delivered) return
        // Take over the existing publication window while the tree waits.
        // An early read can confirm the opening but cannot shorten the wait.
        if (deadline !== undefined && result && !result.delivered) {
          if (!await sleepWithSignal(deadline - Date.now(), this.signal)) return
          deadline = undefined
          continue
        }
        if (result?.unconfirmed || (result?.unavailable && attempt++ < DEFAULT_RECONCILE_UNAVAILABLE_RETRIES)) {
          if (!await sleepWithSignal(DEFAULT_RECONCILE_RETRY_DELAY_MS, this.signal)) return
          continue
        }
        if (result?.delivered) {
          delivered = result.delivered
          this.recheckBranch(delivered)
        } else {
          settled = await settleUndeliveredLaunch(this.passContext, doc, this.now, replay, result?.refused ? undefined : "blocked")
        }
        return
      }
    }
    const rollback = async (store: MissionStoreV3) => {
      const restored = await store.update(doc.id, undefined, cur => {
        if (!this.native.sameOpeningTurn(doc, cur)) {
          throw new MissionStoreError("conflict", "Mission pass changed")
        }
        // A requeue can reach the session before Resume loses its reply.
        // Roll back the control state, retaining that new delivery boundary.
        const autonomy = before.autonomy && cur.autonomy!.openingSince !== doc.autonomy!.openingSince
          ? { ...before.autonomy, openingSince: cur.autonomy!.openingSince } : before.autonomy
        return { ...cur, status: "paused", autonomy, schedules: before.schedules,
          calendarSuspended: before.calendarSuspended, gracefulPause: before.gracefulPause }
      }, "retry")
      if (before.status !== "running") return this.emit(restored)
      // The pause is committed even if withdrawing a registration fails.
      let synced = restored
      try { synced = await this.native.syncAutomations(restored, undefined, "retry") }
      finally {
        this.emit(synced)
        await this.syncParentNode(synced, this.now(), { committed: true })
      }
    }
    // Pause while the message lock still owns the dispatch. The store
    // carries its boundary into the restored receipt on every pause path.
    let acquired = false
    await withInstructionLock(this.store.projectToken, doc.id, instruction, async (deadline, attempt) => {
      acquired = true
      let store = this.store
      try { await restore(deadline, attempt) }
      catch (error) {
        // Both point reads may have failed. The exact-key fallback is for rollback only.
        store = this.store.forFailedDelivery(doc.id)
        throw error
      } finally {
        if (!delivered && !settled) await rollback(store)
      }
    })
    if (!acquired) await rollback(this.store)
    if (!delivered) throw new MissionStoreError("conflict", `Mission ${doc.id} could not resume`)
    return delivered
  }

  private recheckDeferredTicks(doc: MissionDocV3, options?: ReconcileStartupOptions) {
    if (this.isAborted()) return
    for (const tick of doc.deferredTicks ?? []) {
      const ctx = this.scheduleContext(tick.scheduleID)
      void this.retryReconciliation(() => releaseDeferredTick(ctx, doc.id, tick), {
        retries: options?.maxUnavailableRetries, delay: options?.retryDelayMs,
      }).catch(() => undefined)
    }
  }

  private recheckBranch(doc: MissionDocV3, resumedRoot?: string) {
    // Take the tick lock only after releasing the branch's lifecycle lock.
    if (doc.deferredTicks?.length) setImmediate(() => this.recheckDeferredTicks(doc))
    this.recheckInstruction(doc, "release")
    if (doc.status !== "running" || doc.id === resumedRoot) return
    if (doc.autonomy) this.recheckAutonomousPass(doc)
    else this.recheckReleasedPass(doc)
  }

  private recheckAutonomousPass(doc: MissionDocV3, rejectedInterrupt = false) {
    if (!doc.autonomy || doc.pendingInstruction) return
    let expected = doc.autonomy
    const check = () => withMissionLifecycleLock<Reconciliation>(this.store.projectToken, doc.id, async () => {
      // Check the resolved event owner, but keep the stored pin for delivery and receipt repair.
      const current = rejectedInterrupt
        ? await this.store.eventCoordinator({ id: doc.id }, (owner, stored) => this.native.sameCoordinator(doc, owner) ? stored : undefined)
        : await this.store.get(doc.id, true)
      if (this.isAborted() || !current?.autonomy || current.status !== "running" || current.pendingInstruction
        || current.sessionID !== doc.sessionID || activeRun(current)?.id !== activeRun(doc)?.id || isShellPass(current)) return "noop"
      // Release or a peer interruption can observe the provisional turn
      // before a denied admission restores its receipt under this lock.
      const state = current.autonomy
      if (expected.phase === "working" && state.turns + 1 === expected.turns && state.since <= expected.since) expected = state
      if (state.since !== expected.since || state.turns !== expected.turns) return "noop"
      if (expected.phase === "children" && (state.phase !== "children" || !isDeepStrictEqual(state.waiting, expected.waiting))) return "noop"
      if (rejectedInterrupt && (state.phase !== "children" || expected.phase !== "children"
        || !isDeepStrictEqual(state.waiting, expected.waiting))) return "noop"
      const result = await this.autonomy.reconcile(current)
      return result === "unavailable" ? result : "noop"
    }, "after-control")
    setImmediate(() => void this.retryReconciliation(check).catch(() => undefined))
  }

  /** Recheck a released receipt or the exact restart event whose final
   * verification was invalidated before the ancestor move committed. */
  private recheckReleasedPass(doc: MissionDocV3, restart?: Goal.State) {
    const wait = doc.goal?.childWait
    if (!restart && wait && !wait.queuedIn && !wait.resumeWindow && wait.resumeAt === undefined) return this.recheckChildWait(doc)
    if (!doc.sessionID || !doc.goal || (!doc.goal.goalID && !doc.goal.blockedRestart && !restart)) return
    const { id, sessionID, goal } = doc
    if (wait ? !canCheckChildWake(wait) : !goal.childResult && !goal.blockedRestart && !restart) return
    const released: ReleasedPass = { wait, restart }
    const check = () => withMissionLifecycleLock<Reconciliation>(this.store.projectToken, id, async () => {
      const current = await this.store.get(id, true)
      if (this.isAborted() || current?.status !== "running" || current.sessionID !== sessionID
        || activeRun(current)?.id !== activeRun(doc)?.id || current.goal?.goalID !== goal.goalID
        || current.goal?.childResult !== goal.childResult
        || !(released.wait ? sameChildWake(released.wait, current.goal?.childWait) : isDeepStrictEqual(current.goal, goal))) return "noop"
      const { result } = await withGoalControl(this.store, current, () => this.reconcileGoalLocked(current, released))
      return result
    }, "after-control")
    setImmediate(() => {
      if (!this.isAborted()) void this.retryReconciliation(check, { attempted: !!restart }).catch(() => undefined)
    })
  }

  private async wakeParentLocked(parent: MissionDocV3, retries = DEFAULT_RECONCILE_UNAVAILABLE_RETRIES) {
    const wake = await wakeForChildren(this.passContext, parent, this.now)
    if (wake.outcome === "unavailable" && retries > 0 && canCheckChildWake(wake.mission.goal?.childWait)) {
      // A refused command may already have saved an activation or a readback window.
      void this.retryChildWake(wake.mission, retries - 1).catch(() => undefined)
    }
    return wake
  }

  // Release the lifecycle lock and any replay reservation between reads.
  // A report and its tool completion can encounter the same outage.
  private async retryChildWake({ id, goal }: MissionDocV3, retries: number) {
    if (!goal || isDeepStrictEqual(this.wakeRetries.get(id), goal)) return
    this.wakeRetries.set(id, goal)
    const ready = await sleepWithSignal(DEFAULT_RECONCILE_RETRY_DELAY_MS, this.signal)
    if (this.wakeRetries.get(id) !== goal) return
    this.wakeRetries.delete(id)
    if (ready) await this.wakeParent({ id, goal }, undefined, retries)
  }

  private wakeParent(parent: Pick<MissionDocV3, "id" | "goal">, recovery?: TreeReplay, retries?: number): Promise<boolean> {
    const wait = parent.goal?.childWait
    const { projectToken } = this.store
    if (this.isAborted() || !canCheckChildWake(wait)) return Promise.resolve(false)
    return withMissionLifecycleLock(projectToken, parent.id, async () => {
      const current = await this.store.get(parent.id, true)
      if (this.isAborted() || !current || current.goal?.goalID !== parent.goal?.goalID
        || !sameChildWake(wait, current.goal?.childWait)) return false
      if (parent.goal?.childResult !== current.goal?.childResult) return false
      const resumed = await this.wakeParentLocked(current, retries)
      if (resumed.mission.revision !== current.revision) this.emit(resumed.mission)
      return resumed.outcome === "queued" || resumed.outcome === "active"
    }, { replay: recovery, duringControl: async () => {
      deferForTree(projectToken, parent.id, replay => this.wakeParent(parent, replay, retries))
      return false
    } })
  }

  async interruptChildWait(sessionID: string, created: number, handled?: Promise<void>, directory?: string) {
    const event = { projectToken: this.store.projectToken, sessionID, created }
    childInterrupts.add(event)
    let rejected: MissionDocV3 | undefined
    try { rejected = await this.persistChildInterrupt(sessionID, created, directory) }
    finally {
      // The autonomous handler can be queued behind the very wake being revoked.
      await handled
      childInterrupts.delete(event)
    }
    // The provisional interruption could have suppressed the last link
    // change. Only the original wait may take over after verification fails.
    if (!rejected || this.isAborted()) return
    if (rejected.autonomy) return this.recheckAutonomousPass(rejected, true)
    const current = await this.store.eventCoordinator({ id: rejected.id })
    if (current?.status !== "running" || !this.native.sameCoordinator(rejected, current)
      || current.runs.at(-1)?.id !== rejected.runs.at(-1)?.id) return
    if (current.goal?.goalID !== rejected.goal?.goalID || !sameChildWake(rejected.goal?.childWait, current.goal?.childWait)) return
    this.recheckChildWait(current)
  }

  private async persistChildInterrupt(sessionID: string, created: number, directory?: string) {
    const owner = await this.store.eventCoordinator({ sessionID })
    const wait = owner?.goal?.childWait
    if (!owner || this.isAborted() || (!wait && !(directory && owner.autonomy))) return
    if (directory && !await this.native.ownsEventSession(sessionID, owner, directory)) return owner
    if (directory && owner.autonomy) {
      await this.autonomy.applyEvent(owner, created, "interrupt")
      return
    }
    if (!wait) return
    const parentID = await withMissionLifecycleLock(this.store.projectToken, owner.id, async () => {
      const doc = await this.store.eventCoordinator({ id: owner.id })
      const current = doc?.goal?.childWait
      if (!doc || this.isAborted() || current?.sessionID !== sessionID || current.runID !== wait.runID || current.interrupted
        || activeRun(doc)?.id !== wait.runID || doc.goal?.goalID !== owner.goal?.goalID
        || !this.native.sameCoordinator(owner, doc)
        || created < (current.pausedAt ?? current.pauseWindow?.from ?? 0)) return
      this.emit(await this.store.update(doc.id, undefined, cur => ({
        ...cur, goal: { ...cur.goal!, childWait: { ...current, interrupted: true } },
      }), "retry"))
      return doc.parentID
    }, "after-control")
    if (parentID) await this.recheckAutonomousParent(parentID)
  }

  private async recheckAutonomousParent(parentID: string) {
    const parent = await this.store.withReadRetry(2).get(parentID)
    if (parent?.autonomy) await this.checkAutonomousParent(parent)
  }

  /** An execution retaining its pre-reload tool table can still commit the
   * result after startup, but only the live Location can dispatch its wake. */
  async recoverChildDelivery(sessionID: string, directory?: string) {
    const id = this.deliveryParents.get(sessionID)
    if (!id || this.isAborted()) return
    const parent = await this.store.get(id, true)
    if (!parent || parent.status !== "running") return
    // Migrated launches can share a session. The current wait, rather
    // than link order, identifies the child whose delivery can be repaired.
    const waiting = parent.autonomy?.phase === "children" ? parent.autonomy.waiting : undefined
    const result = !parent.autonomy && canCheckChildWake(parent.goal?.childWait) ? parent.goal?.childResult : undefined
    const link = parent.nodes.find(n => n.kind === "mission" && n.sessionID === sessionID
      && (waiting ? waiting.includes(n.childMissionID) : n.childMissionID === result))
    if (link?.kind !== "mission") return
    const child = await this.store.eventCoordinator({ id: link.childMissionID })
    if (child?.sessionID !== sessionID || child.parentID !== id) return
    if (directory) {
      if (!await this.native.ownsEventSession(sessionID, child, directory)) return
      // The native read can outlive a move, a new pass or a different wait.
      const current = await this.store.eventCoordinator({ id: child.id })
      const latest = await this.store.get(id, true)
      if (this.isAborted() || current?.sessionID !== sessionID || current.parentID !== id
        || passID(current) !== passID(child) || !this.native.sameCoordinator(child, current)
        || current.coordinatorReportID !== child.coordinatorReportID
        || latest?.status !== "running" || latest.sessionID !== parent.sessionID || activeRun(latest)?.id !== activeRun(parent)?.id
        || !latest.nodes.some(n => n.kind === "mission" && n.id === link.id && n.childMissionID === child.id && n.sessionID === sessionID)) return
      if (parent.autonomy) {
        if (latest.autonomy?.phase !== "children" || latest.autonomy.turns !== parent.autonomy.turns
          || latest.autonomy.since !== parent.autonomy.since || !latest.autonomy.waiting?.includes(child.id)) return
      } else if (latest.goal?.childResult !== child.id || latest.goal.goalID !== parent.goal?.goalID
        || !sameChildWake(parent.goal?.childWait, latest.goal.childWait)) return
    }
    if (child.goal?.issued && !child.goal.openingOnly && child.goal.goalID && !activeRun(child)) {
      await withMissionLifecycleLock(this.store.projectToken, child.id, async () => {
        const fresh = await this.store.get(child.id)
        if (fresh?.revision === child.revision) await this.native.clearGoal(child, child.goal?.goalID)
      }).catch(() => undefined)
    }
    if (parent.autonomy) await this.checkAutonomousParent(parent)
    else await this.wakeParent(parent)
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
              void this.retryChildWake(doc, DEFAULT_RECONCILE_UNAVAILABLE_RETRIES - 1).catch(() => undefined)
            }
            return
          }
          if (matchesChildWait(doc, live) || (pendingChildRepair(doc, live) && !beforeArming(coordinatorView(doc), live))) {
            const resumed = await this.wakeParentLocked(doc)
            if (resumed.mission.revision !== doc.revision) this.emit(resumed.mission)
          } else if (live && isRestartResumable(doc, live)) {
            await this.applyGoalChangeLocked(doc, live)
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
        this.autonomy.track({ ...latest, status: "stopped" })
        this.armedInThisProcess.delete(latest.id)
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
          this.recheckChildWait(updated)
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
        const branch = new Set<string>(), openings = new Set<string>()
        for (const doc of [...tree].reverse()) {
          if (doc.status === "stopped") continue
          const waking = doc.status === "paused" || branch.has(doc.id)
          if (doc.parentID && (waking || doc.pendingInstruction)) branch.add(doc.parentID)
          if (waking && doc.autonomy && (doc.pendingInstruction || (doc.status === "paused" && pendingText(doc) !== undefined))) openings.add(doc.id)
        }
        const [pending] = openings
        if (pending && deferForTree(this.store.projectToken, pending, replay => this.resumeTree(tree, missionID, ts, openings, replay))) return
        await this.resumeTree(tree, missionID, ts, openings)
      })
    }

    return this.startMission(missionID, expectedRevision, ts)
  }

  private async resumeTree(tree: MissionDocV3[], missionID: string, ts: number, openings: Set<string>, replay?: TreeReplay) {
    const stopped = new Set<string>()
    for (const latest of tree) {
      if (this.isAborted()) return
      if (latest.status === "stopped" || (latest.parentID && stopped.has(latest.parentID))) {
        stopped.add(latest.id)
        continue
      }
      if (latest.status !== "paused") {
        if (replay && openings.has(latest.id)) await this.resumeOpening(latest, latest, replay)
        continue
      }
      if (isShellPass(latest) && !isRunningShellPass(latest)) {
        await this.failOrphanedShell(latest, true)
        continue
      }
      const nextStatus: MissionStatus = latest.runs.some(r => r.status === "running") ? "running"
        : latest.schedules.some(s => s.enabled) ? "idle" : lastPassOutcome(latest) ?? "draft"
      let updated = await this.ensureCalendarCoordinator(latest, nextStatus)
      if (updated.sessionID) await this.store.assertCoordinator(updated, nextStatus === "draft" ? undefined : "activate")
      const liveRules = await this.native.requireScheduleInventory(updated)
      if (this.isAborted()) return
      const waking = nextStatus === "running" && !isShellPass(updated)
      if (waking && !updated.autonomy) {
        const live = updated.sessionID ? await this.native.readGoal(updated.sessionID) : "unavailable"
        const armed = await this.native.armGoal(updated, live)
        if (!armed.armed && (live === "unavailable" || live?.status !== "active")) {
          throw new MissionStoreError("conflict", `Mission ${updated.id} could not resume`)
        }
        this.armedInThisProcess.add(updated.id)
      }
      updated = await this.store.update(latest.id, undefined, cur => ({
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
          budgetBase: cur.autonomy.phase === "budget" ? cur.autonomy.tokens : cur.autonomy.budgetBase ?? 0,
        } } : {}),
      }))
      if (waking && updated.autonomy) {
        this.autonomy.track(updated)
        // A revoked opening has its own message identity and original text.
        if (updated.pendingInstruction && replay) {
          updated = await this.resumeOpening(updated, latest, replay)
        } else if (!updated.pendingInstruction && !await this.native.resumeAutonomous(updated)) {
          updated = await this.store.update(updated.id, undefined, cur => ({
            ...cur, status: "paused", autonomy: this.isAborted() ? latest.autonomy : { ...cur.autonomy!, phase: "error" },
            calendarSuspended: latest.calendarSuspended, gracefulPause: latest.gracefulPause,
          }), "retry")
        }
      }
      const synced = await this.native.syncAutomations(updated, liveRules)
      // A concurrent transfer publishes its own parent link and launch status.
      if (synced.sessionID !== updated.sessionID || movingCalendar(this.store.projectToken, updated)) continue
      await this.syncParentNode(synced, this.now())
      this.emit(synced)
      if (this.isAborted()) return
      if (synced.status === "paused") throw new MissionStoreError("conflict", `Mission ${synced.id} could not resume`)
    }
    // An earlier attempt may already have reactivated the calendar
    // before a sibling failed. Inspect the reserved branch on success.
    for (const doc of releasedWork(tree, openings)) {
      if (!stopped.has(doc.id)) this.recheckBranch(doc, missionID)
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
          status: "running", sessionID,
          ...(cur.autonomy ? { autonomy: begin(runID, startedAt, cur.autonomy.tokenBudget) } : {}),
          schedules: launchBudgetSpent(cur, startedAt, 1) ? cur.schedules.map(s => ({ ...s, enabled: false }))
            : liveRules ? reactivatedSchedules(cur, liveRules) : cur.schedules,
          ...(cur.goal ? { goal: { ...cur.goal, restartResumes: 0, updatedAt: startedAt } } : {}),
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
      for (const descendant of waiting) this.recheckBranch(descendant)
      const started = await this.native.syncAutomations(doc, liveRules)
      const armed = await this.native.armGoal(started)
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

  private async revokeReadback(id: string, event: Goal.State) {
    const updated = await this.store.update(id, undefined, cur => {
      const goalID = contradictedReadback(cur, event)
      if (!goalID || !cur.goal) return cur
      return { ...cur, pendingGoalClear: undefined, goal: withoutOwnership(cur.goal, goalID) }
    }, "retry")
    this.emit(updated)
  }

  async handleGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void> {
    if (this.isAborted()) return
    // A clear may be the only event. Retry individual reads, never the
    // lifecycle transition or any command it dispatches.
    const store = this.store.withReadRetry()
    const owner = await store.findOwnerBySessionID(sessionID)
    if (!owner || owner.node || owner.mission.autonomy || this.isAborted()) return
    await withMissionLifecycleLock(store.projectToken, owner.mission.id, async () => {
      const current = await store.get(owner.mission.id)
      if (!current || current.sessionID !== sessionID || passID(current) !== passID(owner.mission)) return
      if (goal && contradictedReadback(current, goal)) return this.revokeReadback(current.id, goal)
      // An absent goal alone cannot confirm a queued command has run.
      if (!goal && current.goal?.armingAt !== undefined) return
      await withGoalControl(store, current, async () => {
        // Other delayed events must match the live identity before retiring a proof.
        const saved = current.goal
        if (saved?.creation && goal && confirmsCreation(current, goal)) {
          await this.recordGoalState(current, goal, goal)
          return
        }
        // A scheduled clear with a waiting parent needs the same idle evidence
        // and report priority whether it arrived inside a command or on its own.
        const independent = !saved?.childWait && !saved?.childResult && !saved?.restartPending
        if (!goal && independent && current.status === "running" && current.parentID && isScheduledPass(current)) {
          return this.deferCoordinatorSignal(current, null, true)
        }
        const identity = saved?.goalID ?? saved?.armingID ?? saved?.observedID
        if (independent && identity && goal?.id !== identity) {
          const live = !goal ? await this.readClearGoal(sessionID) : await this.native.readGoal(sessionID)
          // A replacement may already have cleared. Its activation still
          // invalidates idle evidence from the preceding execution.
          if (live === "unavailable" || (live && live.id !== goal?.id)) return
          if (!goal) {
            const latest = await store.get(current.id)
            if (this.isAborted() || !latest || !this.sameGoalReceipt(current, latest)) return
            return this.publishGoalSignal(latest, null)
          }
        }
        await this.publishGoalSignal(current, goal)
      })
    }, { duringControl: async () => {
      const conflict = goal && contradictedReadback(owner.mission, goal)
      if (goal && conflict) return revokeDuringControl(this.store.projectToken, owner.mission.id, conflict,
        () => this.revokeReadback(owner.mission.id, goal))
      this.deferCoordinatorSignal(owner.mission, goal)
    } })
  }

  private deferCoordinatorSignal(observed: MissionDocV3, goal?: Goal.State | null, directClear = false) {
    const { id, sessionID } = observed
    if (!sessionID || isShellPass(observed)) return
    if (goal === undefined && (!activeRun(observed) || !isScheduledPass(observed))) return
    deferCoordinatorSignal(this.store.projectToken, observed, goal,
      async ({ idle, binding, change }, command, current, dispatch) => {
        if (this.isAborted()) return
        // Bind the first authentic activation before an unavailable or newer
        // live observation can consume the signal. Cleanup verifies live state.
        if (binding.event && pendingActivation(observed)) {
          const latest = await this.store.get(id, true)
          if (!current() || this.isAborted() || latest?.sessionID !== sessionID
            || latest.runs.at(-1)?.id !== observed.runs.at(-1)?.id) return
          // A passive read can bind a different ID while this event is queued.
          if (contradictedReadback(latest, binding.event)) return this.revokeReadback(id, binding.event)
          const closed = latest.runs.at(-1)?.status !== "running"
          if (confirmsCreation(latest, binding.event) && issuedGoal(latest, binding.event, "activation")) {
            await this.recordGoalState(latest, binding.event, binding.event)
            if (!closed) this.recheckInstruction(latest, binding.event)
          }
          if (closed) return
        }
        if (!change && !idle) return
        const clear = change === "cleared"
        const live = clear ? await this.readClearGoal(sessionID, current) : await this.native.readGoal(sessionID)
        if (!current() || this.isAborted() || live === "unavailable") return
        if ((command === "pause" || command === "interrupt") && live?.status !== "complete") return
        const doc = await this.store.get(id, true)
        if (this.isAborted() || !current() || doc?.sessionID !== sessionID
          || passID(doc) !== passID(observed)) return
        const { goalID, activation, cleared } = binding
        if (directClear && !cleared && ((!idle && live) || !this.sameGoalReceipt(observed, doc))) return
        // A final report has already settled the pass. A confirmed clear
        // updates the goal snapshot only, never the outcome.
        if (command === "clear" && !live) {
          if (change === "cleared" && !activeRun(doc) && goalID === doc.goal?.goalID) {
            await this.recordGoalState(doc, null)
          }
          return
        }
        if (doc.status !== "running" || !activeRun(doc)) return
        const evidence = live ?? activation
        const arming = doc.goal?.armingAt !== undefined
        // Idle carries no goal identity. Check its live read against the
        // dispatch too, even when a refusal left the previous receipt in place.
        if (dispatch && !cleared && (evidence ? !matchesArming(evidence, dispatch)
          : doc.goal?.dispatchedAt !== dispatch.armingAt)) return
        if (cleared) {
          if (live || arming || doc.goal?.goalID) return
        } else {
          if (goalID && goalID !== (evidence?.id ?? doc.goal?.goalID)) return
          if (arming ? !evidence : evidence && evidence.id !== doc.goal?.goalID) return
          if (evidence && beforeArming(coordinatorView(doc), evidence)) return
        }
        if (command === "clear" && live?.status === "active") return
        // A hook echoed by a refused resume must not dispatch the command again.
        if ((command === "clear" || command === "resume") && isRestartResumable(doc, live)) return
        if (!isScheduledPass(doc)) {
          if (change) await this.applyGoalChangeLocked(doc, live, { activation: binding.event })
          return
        }
        await this.publishGoalSignal(doc, live, {
          idle, current, binding,
          // A replacement during the session read must neither supply the
          // outcome nor release the waiting parent.
          confirmClear: !clear ? undefined : async () => {
            if (await this.readClearGoal(sessionID, current) !== null || !current()) return false
            const latest = await this.store.get(id, true)
            return !this.isAborted() && !!latest && this.sameGoalReceipt(doc, latest)
          },
        })
      })
  }

  private sameGoalReceipt(before: MissionDocV3, after: MissionDocV3) {
    return this.native.sameCoordinator(before, after) && before.status === after.status
      && passID(before) === passID(after) && isDeepStrictEqual(before.goal, after.goal)
  }

  private async readClearGoal(sessionID: string, current: () => boolean = () => true) {
    const live = await this.native.readGoal(sessionID)
    if (live === "unavailable" && current() && !this.isAborted()) return this.native.readGoal(sessionID)
    return live
  }

  /** A pause can be the only indication that a scheduled execution ended.
   * Settlement publishes its own link and wake. Only a non-closing change
   * needs a separate recheck of the autonomous parent's wait. */
  private async publishGoalSignal(doc: MissionDocV3, goal: Goal.State | null, deferred?: {
    idle: boolean; current: (check?: "activity" | "clear") => boolean; confirmClear?: () => Promise<boolean>
    binding: { activation?: Goal.State; event?: Goal.State; cleared?: boolean }
  }) {
    const activation = deferred ? deferred.binding.event : goal?.status === "active" ? goal : undefined
    let parentID: string | undefined
    const apply = () => this.applyGoalChangeLocked(doc, goal, { activation, notifyParent: id => { parentID = id } })
    if (!deferred || goal) {
      const resumed = await apply()
      if (!deferred && resumed === "unavailable" && goal && isRestartResumable(doc, goal)) this.recheckReleasedPass(doc, goal)
      if (resumed !== "noop" || this.isAborted()) return
    }
    const checkEnd = isScheduledPass(doc) && (goal?.status === "paused" || (parentID && !doc.goal?.childWait))
    if (deferred || checkEnd) {
      const latest = deferred && !goal ? doc : await this.store.get(doc.id, true)
      if (!latest || (deferred && !deferred.current("activity"))) return
      let confirmed = true
      const settled = await this.settleIdlePass(latest, deferred && {
        goal, idle: deferred.idle, current: () => confirmed && deferred.current(), activatedAt: deferred.binding.activation?.updatedAt,
        recordClear: goal || deferred.binding.cleared ? undefined : async () => {
          if (deferred.confirmClear) confirmed = await deferred.confirmClear()
          if (confirmed && deferred.current("clear") && await apply() !== "unavailable") deferred.binding.cleared = true
        },
      })
      if (settled || !confirmed || (deferred && !deferred.current())) return
    }
    if (parentID) await this.recheckAutonomousParent(parentID)
  }

  private async settleIdlePass(mission: MissionDocV3, observation?: Parameters<typeof settleIdlePassLocked>[3]): Promise<boolean> {
    const settled = await settleIdlePassLocked({ ...this.passContext, store: this.store.withReadRetry() }, mission, this.now(), observation)
    if (settled) this.armedInThisProcess.delete(settled.id)
    return settled !== undefined
  }

  private confirmIdle(check: IdleCheck): Promise<IdleResult> {
    const { id, matches, current } = check
    return withMissionLifecycleLock<IdleResult>(this.store.projectToken, id, async () => {
      if (!current()) return "done"
      const mission = await this.store.get(id, true)
      if (!current() || !mission || !matches(coordinatorView(mission))) return "done"
      if (mission.autonomy) {
        if (mission.pendingInstruction || isShellPass(mission)) return "done"
        // A cooldown waits for availability, even if the busy execution
        // predates the opening or follows an earlier background wait.
        if (mission.autonomy.phase !== "quota" && (mission.autonomy.backgroundAt !== undefined
          || this.native.openingStart(mission, check.busyAt) > check.busyAt)) return "done"
        return this.autonomy.confirmIdle(mission, check.busyAt, current)
      }
      if (!isScheduledPass(mission)) return "done"
      idleReads.set(`${this.store.projectToken}:${id}`, check)
      // Native reads may await reports. Replay those before committing an
      // implicit outcome. A replayed notice can itself start another execution,
      // so discard that sample and use the bounded read retry.
      const { result, mission: replayed } = await withGoalControl(this.store, mission, () => this.readIdleConfirmation(check, mission))
      if (typeof result === "string") return result
      if (replayed) return matches(coordinatorView(replayed)) ? "unavailable" : "done"
      const latest = await this.store.get(id, true)
      if (check.renewed) return "pending"
      if (current() && latest && matches(coordinatorView(latest))) {
        await this.settleIdlePass(latest, {
          ...result, idle: false, current,
          outcome: result.outcome ?? ((check.abnormalAt ?? -1) >= check.busyAt ? "failed" : undefined),
        })
      }
      return "done"
    }, "after-control").finally(() => {
      const key = `${this.store.projectToken}:${id}`
      if (idleReads.get(key) === check) idleReads.delete(key)
    }).catch(error => {
      // Lost exclusivity invalidates the observation even if that claim
      // disappears before the next terminal event.
      if (error instanceof MissionStoreError && error.code === "conflict") return "done"
      throw error
    })
  }

  private async readIdleConfirmation(check: IdleCheck, mission: MissionDocV3): Promise<
    IdleResult | { goal: Goal.State | null; confirmedIdleAt: number; outcome?: Session.Info["outcome"] }
  > {
    const { sessionID, current, renewed } = check
    check.renewed = false
    // Session and goal are separate native reads. Verify a closing
    // observation twice: either may have changed while reading the other.
    for (const verify of [false, true]) {
      const activity = await this.native.sessionActivity(sessionID, mission)
      if (activity === "unavailable") {
        check.renewed ||= !verify && renewed
        return "unavailable"
      }
      if (!current()) return "done"
      if (check.renewed) return "pending"
      // Only a new hook can bind this pass to a later native execution.
      if (!verify && renewed && activity.busyAt !== undefined && activity.busyAt > check.busyAt) {
        await this.store.assertCoordinator(mission)
        if (!current() || check.renewed) return "pending"
        check.busyAt = activity.busyAt
      }
      if (activity.busyAt !== check.busyAt) return "done"
      const goal = await this.native.readGoal(sessionID)
      if (goal === "unavailable") return "unavailable"
      if (!current() || (goal && (goal.status === "active" || goal.id !== check.goalID))) return "done"
      if (check.renewed || activity.busy || activity.idleAt === undefined) return "pending"
      if (verify) return { goal, confirmedIdleAt: activity.idleAt, outcome: activity.outcome }
    }
    return "done"
  }

  private get controlContext() {
    return { ...this.passContext, disarm: (id: string) => { this.armedInThisProcess.delete(id) } }
  }

  private get passContext() {
    return {
      store: this.store, native: this.native, signal: this.signal,
      terminalDecision: (doc: MissionDocV3) => this.autonomy.terminalDecision(doc),
      emit: (doc: MissionDocV3, before?: MissionDocV3) => this.emit(doc, before),
      recheckInstruction: (doc: MissionDocV3) => this.recheckInstruction(doc),
      syncParentNode: (doc: MissionDocV3, ts: number, summary?: string) => this.syncParentNode(doc, ts, { summary }),
      confirmIdle: (doc: MissionDocV3, goal: Goal.State | null, busyAt: number, startedAt: number) =>
        this.idlePublication.defer(coordinatorView(doc), goal?.id, busyAt, startedAt),
    }
  }

  /** Startup and restart events can both lose admission before dispatch.
   * Bind the deferred command to the native pause or the still unseen arm. */
  private async rememberBlockedRestart(mission: MissionDocV3, live: Goal.State | null) {
    const run = activeRun(mission)
    const saved = mission.goal
    if (!mission.sessionID || run?.status !== "running" || !saved || saved.childWait || saved.childResult) return
    const pass = { sessionID: mission.sessionID, runID: run.id }
    let blockedRestart: NonNullable<typeof saved.blockedRestart>
    if (live === null) {
      if (saved.goalID || !saved.armingObjective || saved.armingAt === undefined
        || saved.armingAt !== saved.dispatchedAt || saved.armingAt < run.startedAt) return
      blockedRestart = { ...pass, armingAt: saved.armingAt, armingObjective: saved.armingObjective }
    } else {
      if (live.status !== "paused" || (saved.goalID ? saved.goalID !== live.id : !issuedGoal(mission, live))) return
      blockedRestart = { ...pass, boot: live.boot, pausedAt: live.updatedAt }
    }
    if (isDeepStrictEqual(saved.blockedRestart, blockedRestart)) return
    this.emit(await this.store.update(mission.id, undefined, cur => {
      const confirmed = live && !saved.goalID ? { ...goalSnapshot(cur, live, this.now()), dispatchedAt: saved.dispatchedAt } : cur.goal!
      return { ...cur, goal: { ...confirmed, blockedRestart } }
    }, "retry"))
  }

  private async recoverArm(mission: MissionDocV3, live: Goal.State | null) {
    if (!mission.sessionID) return
    try {
      await this.store.assertCoordinator(mission, "activate")
    } catch (error) {
      if (!(error instanceof MissionAncestorConflict) || error.stopping) throw error
      await this.rememberBlockedRestart(mission, live)
      return
    }
    const saved = mission.goal
    if ((saved?.childWait || saved?.childResult || saved?.restartPending || saved?.blockedRestart)
      && await this.native.sessionActivity(mission.sessionID, mission) === "unavailable") return "unavailable"
    const result = await this.native.armGoal(mission, live, { boot: live?.status === "paused" ? live.boot : undefined })
    if (this.isAborted() || result.verification === "changed") return
    if (result.verification === "blocked") {
      await this.rememberBlockedRestart(mission, live)
      return
    }
    return result.verification === "unavailable" ? result.verification : result
  }

  private async applyGoalChangeLocked(
    mission: MissionDocV3,
    goal: Goal.State | null,
    { activation, released, notifyParent = id => this.recheckAutonomousParent(id) }: {
      activation?: Goal.State; released?: ReleasedPass; notifyParent?: (id: string) => void | Promise<void>
    } = {},
  ): Promise<Reconciliation> {
    const { id: missionID, sessionID } = mission
    if (!sessionID || this.isAborted()) return "noop"
    const coordinator = coordinatorView(mission)
    if (beforeArming(coordinator, goal) && !(mission.goal?.childWait && goal?.id !== mission.goal.goalID)) return "noop"
    if (mission.goal?.childWait || mission.goal?.childResult || mission.goal?.restartPending) {
      // Retain the delivery fence on a clear, another pause or a replacement.
      // Otherwise a late child would send a normal queued prompt into that session.
      const wait = mission.goal.childWait
      let current = await this.native.readGoal(sessionID)
      if (current === "unavailable" && wait && !wait.interrupted && !released && !isRestartResumable(mission, goal)) {
        // A manual change may be the only event. Repeat just the read, then
        // fence its result against the same pass and native pause receipt.
        current = await this.native.readGoal(sessionID)
        const latest = await this.store.get(missionID, true)
        if (this.isAborted() || latest?.sessionID !== sessionID || latest.status !== "running"
          || activeRun(latest)?.id !== activeRun(mission)?.id || !isDeepStrictEqual(latest.goal, mission.goal)) return "noop"
      }
      if (current === "unavailable") return current
      // Only a live read can revoke a wait. Never adopt the status or
      // identity of a replacement Goal; keep the fence against late reports.
      const replaced = current?.id !== mission.goal.goalID
      if (wait && !wait.interrupted && (current === null || replaced || (current.status === "paused"
        && current.reason === "Paused by the user" && current.updatedAt > (wait.pausedAt ?? wait.pauseWindow?.to ?? Infinity)))) {
        this.emit(await this.store.update(mission.id, undefined, cur => ({
          ...cur, goal: { ...cur.goal!, status: replaced ? undefined : current?.status, childWait: { ...wait, interrupted: true } },
        }), "retry"))
        if (mission.parentID) await notifyParent(mission.parentID)
        return "noop"
      }
      if (beforeArming(coordinator, current)) return "noop"
      if (mission.goal.childResult && isRestartResumable(mission, current) && replaced) return "noop"
      if (wait && (current?.status !== "active" || current.id !== mission.goal.goalID) && !restartedChildWake(mission, current)) return "noop"
      if (pendingChildRepair(mission, current)) {
        const repaired = await wakeForChildren(this.passContext, mission, this.now)
        if (repaired.mission.revision !== mission.revision) this.emit(repaired.mission)
        return reconcileDelivery(repaired, released, "noop")
      }
      goal = current
    }
    if (goal && !isShellPass(mission) && isRestartResumable(mission, goal)) {
      const paused = goal
      const { result: outcome } = await withGoalControl<Reconciliation>(this.store, mission, async () => {
        // Hooks echoed during verification must leave retries to the startup
        // budget. Dispatch supplies the arming proof after the last live read.
        markGoalControl(this.store.projectToken, mission.id, "resume")
        const result = await this.recoverArm(mission, paused)
        if (!result || result === "unavailable") return result ?? "noop"
        if (result.refusedWake) {
          const { from, to, active } = result.refusedWake
          const restart = { boot: paused.boot, pausedAt: paused.updatedAt }
          const delivery = await confirmChildDelivery(this.passContext, mission, this.now, active, { from, to, restart })
          this.emit(delivery.mission)
          return reconcileDelivery(delivery, released, "reconciled")
        }
        if (result.changed) this.emit(result.mission)
        // A refusal leaves the native pause in place. Keep its exact receipt
        // for the next tick without charging another restart attempt.
        else if (lostRestartResume(coordinator, paused) || (mission.goal?.childResult && mission.goal.goalID === paused.id)) {
          if (mission.goal?.status !== "paused") this.emit(await this.store.update(mission.id, undefined, cur => ({
            ...cur, goal: { ...cur.goal!, status: "paused", updatedAt: this.now() },
          }), "retry"))
        } else if (!mission.goal?.childWait) await this.recordGoalState(mission, paused, activation, notifyParent)
        return result.armed ? "reconciled" : "noop"
      })
      return outcome
    }
    await this.recordGoalState(mission, goal, activation, notifyParent)
    if (goal) this.recheckInstruction(mission, goal)
    return "noop"
  }

  private async recordGoalState(
    mission: MissionDocV3, goal: Goal.State | null, activation?: Goal.State,
    notifyParent: (id: string) => void | Promise<void> = id => this.recheckAutonomousParent(id),
  ) {
    if (goal?.status === "active" && !activation && mission.goal?.armingObjective && !mission.goal.armingID) {
      const observed = await this.native.observeActivation(mission, goal)
      if (observed.changed) this.emit(observed.mission)
      return
    }
    const activatedAt = Math.max(mission.goal?.activatedAt ?? 0, activation?.updatedAt ?? 0, goal?.status === "active" ? goal.updatedAt : 0) || undefined
    if (
      mission.goal
      && !mission.goal.childWait
      && mission.goal.armingAt === undefined && !mission.goal.creation
      && mission.goal.activatedAt === activatedAt
      && mission.goal.goalID === goal?.id
      && mission.goal.status === goal?.status
    ) {
      return
    }
    if (this.isAborted()) return
    const updated = await this.store.withReadRetry().update(mission.id, undefined, cur => {
      // A delayed activation may be the first native identity after a lost readback.
      const newlyBound = activation && confirmsCreation(cur, activation) && issuedGoal(cur, activation, "activation")
      if (newlyBound && cur.goal && readbackRevoked(this.store.projectToken, cur.id, activation.id)) {
        return { ...cur, pendingGoalClear: undefined, goal: withoutOwnership(cur.goal, activation.id) }
      }
      // A late creation event confirms identity, not a transition out of a
      // more recent pause, nor the completion of a subsequent resume.
      const snapshot = newlyBound && cur.goal?.creation
        ? { ...cur.goal, creation: undefined, openingOnly: undefined, issued: true }
        : goalSnapshot(cur, goal, this.now(), activation)
      const reported = cur.reportedRunID && cur.reportedRunID === cur.runs.at(-1)?.id
      const settled = reported || (cur.goal?.creation?.release && cur.runs.at(-1)?.status === "failed")
      return {
        ...cur, goal: { ...snapshot, dispatchedAt: cur.goal?.dispatchedAt, activatedAt },
        ...(settled && newlyBound && cur.sessionID && snapshot.issued && !snapshot.openingOnly && goal
          ? { pendingGoalClear: { sessionID: cur.sessionID, goalID: goal.id } } : {}),
      }
    })
    if (updated.pendingGoalClear && "goalID" in updated.pendingGoalClear
      && !isDeepStrictEqual(updated.pendingGoalClear, mission.pendingGoalClear)) {
      // The first proof after closure is also the first safe opportunity to
      // release the goal. Keep the receipt on failure for normal recovery.
      const repaired = await this.reconcileGoalClear(updated).catch(() => undefined)
      if (repaired) return
    }
    this.emit(updated)
    if (updated.parentID && goal?.status !== "active") await notifyParent(updated.parentID)
  }

  private async reconcileGoalClear(doc: MissionDocV3) {
    const { current } = await this.store.assertCoordinator(doc)
    if (!isDeepStrictEqual(current.pendingGoalClear, doc.pendingGoalClear)) return
    const repaired = await this.native.finishGoalClear(current).catch(() => undefined)
    if (repaired) this.emit(repaired)
    return repaired
  }

  private async retryReconciliation(
    check: () => Promise<Reconciliation>,
    { retries = DEFAULT_RECONCILE_UNAVAILABLE_RETRIES, delay = DEFAULT_RECONCILE_RETRY_DELAY_MS, attempted = false } = {},
  ) {
    let result = attempted ? "unavailable" : await check()
    while (result === "unavailable" && retries-- > 0) {
      if (!await sleepWithSignal(delay, this.signal)) return
      result = await check()
    }
  }

  /**
   * Reconciles stored Missions (all stored Missions by default) until aborted.
   * Each Mission is isolated and reconciled under `withMissionLifecycleLock`, with bounded retries
   * when storage listing or `opencode.goal` RPC is transiently unavailable during startup.
   */
  async reconcileStartup(options: ReconcileStartupOptions = {}): Promise<number> {
    const retryDelayMs = options.retryDelayMs ?? DEFAULT_RECONCILE_RETRY_DELAY_MS
    const maxUnavailableRetries = options.maxUnavailableRetries ?? DEFAULT_RECONCILE_UNAVAILABLE_RETRIES

    let pending: readonly string[] = []
    for (let attempt = 0; attempt <= 1; attempt++) {
      if (this.isAborted()) return 0
      try {
        const { ids, waiting } = await this.store.startupInventory(options.missionIDs)
        pending = ids
        for (const doc of waiting) this.trackChildDelivery(doc)
        break
      } catch {
        if (attempt === 1 || !(await sleepWithSignal(retryDelayMs, this.signal))) return 0
      }
    }

    let reconciled = 0
    const queued: Promise<void>[] = []
    const reconcile = async (id: string) => {
      try {
        const { result: outcome, mission } = await withMissionLifecycleLock(this.store.projectToken, id, () => this.reconcileMissionLocked(id))
        if (mission?.status === "running" && mission.autonomy?.phase === "budget") {
          await this.controlMission(id, "pause", { expectedRevision: mission.revision })
        }
        if (mission?.deferredTicks?.length && outcome !== "unavailable") this.recheckDeferredTicks(mission, options)
        if (outcome === "reconciled") reconciled++
        return outcome
      } catch {
        // Isolate per-Mission failures so remaining Missions still reconcile.
        return "noop"
      }
    }
    // A peer can hold this queue through a native command. Keep both the
    // first wake and the bounded retries of unrelated Missions independent.
    for (let pass = 0; pass <= maxUnavailableRetries && pending.length > 0; pass++) {
      if (pass > 0 && !(await sleepWithSignal(retryDelayMs, this.signal))) break
      const unavailable: string[] = []
      for (const id of pending) {
        if (this.isAborted()) return reconciled
        if (lifecycleBusy(this.store.projectToken, id)) {
          queued.push(this.retryReconciliation(() => reconcile(id), { retries: maxUnavailableRetries - pass, delay: retryDelayMs }))
        } else if (await reconcile(id) === "unavailable") unavailable.push(id)
      }
      pending = unavailable
    }
    await Promise.all(queued)
    return reconciled
  }

  private async reconcileMissionLocked(missionID: string): Promise<{ result: Reconciliation; mission?: MissionDocV3 }> {
    if (this.isAborted()) return { result: "noop" }
    let doc = await this.store.get(missionID, true).catch(() => "unavailable" as const)
    if (doc === "unavailable") return { result: "unavailable" }
    if (!doc || this.isAborted()) return { result: "noop" }
    doc = await this.autonomy.recoverUsage(doc)
    if (doc.status === "running" && doc.autonomy?.phase === "budget") return { result: "reconciled", mission: doc }
    const cleanup = doc.pendingGoalClear
    if (cleanup) {
      const repaired = await this.reconcileGoalClear(doc)
      if (!repaired) return { result: "unavailable" }
      if (repaired.status !== "idle") return { result: "reconciled", mission: repaired }
      doc = repaired
    }
    if (isShellPass(doc) && !isRunningShellPass(doc)) {
      await this.failOrphanedShell(doc, false)
      return { result: "reconciled" }
    }
    const calendar = await this.ensureCalendarCoordinator(doc)
    // Let a pending one-shot move its own coordinator. Its only tick may already be in flight.
    const pending = calendar.status === "idle" && calendar.schedules.some(s =>
      s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined)
    const synced = await this.native.reconcileAutomations(pending ? calendar : (await this.ensureRootCoordinator(calendar)).mission)
    const current = await this.reconcileCalendarLink(doc, synced)
    if (current.revision !== doc.revision) this.emit(current)
    // A peer may have created the receipt after our startup inventory.
    else if (current.goal?.childWait || current.autonomy?.phase === "children") this.trackChildDelivery(current)
    if (cleanup) return { result: "reconciled", mission: current }
    if (this.isAborted() || isShellPass(current)) return { result: "noop" }
    if (current.autonomy) {
      if (current.status === "running" && current.pendingInstruction && current.autonomy.phase !== "quota") {
        this.autonomy.track(current)
        this.recheckInstruction(current)
        return { result: "noop", mission: current }
      }
      const result = await this.autonomy.reconcile(current)
      return { result: result === "unavailable" ? result : "noop", mission: current }
    }

    // The very first read can await a report or idle hook in another Location.
    // Keep the reservation through verification, dispatch and its receipt.
    const { result } = await withGoalControl(this.store, current, () => this.reconcileGoalLocked(current))
    return { result, mission: current }
  }

  private async reconcileGoalLocked(current: MissionDocV3, released?: ReleasedPass): Promise<Reconciliation> {
    // A scheduled pass that ended while the server was down closes instead of being re-armed.
    if (!released && await this.settleIdlePass(current)) return "reconciled"
    if (current.status === "running" && current.sessionID) {
      const live = await this.native.readGoal(current.sessionID)
      if (this.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      const blocked = current.goal?.blockedRestart
      const unseen = blocked && "armingAt" in blocked
      if (released?.restart) {
        if (!isDeepStrictEqual(live, released.restart) || !live || live.rounds >= live.maxRounds
          || (current.goal?.goalID ? current.goal.goalID !== live.id : !issuedGoal(current, live))) return "noop"
      } else if (released) {
        if (blocked && (blocked.sessionID !== current.sessionID || blocked.runID !== activeRun(current)?.id)) return "noop"
        if (unseen) {
          if (live !== null || blocked.armingAt !== current.goal?.armingAt
            || blocked.armingObjective !== current.goal.armingObjective) return "noop"
        } else {
          if (!live || live.id !== current.goal?.goalID || live.rounds >= live.maxRounds
            || !(matchesChildWait(current, live) || pendingChildRepair(current, live) || isRestartResumable(current, live))) return "noop"
          if (blocked && (blocked.boot !== live.boot || blocked.pausedAt !== live.updatedAt)) return "noop"
        }
      }
      if (current.goal?.childWait) {
        if (!matchesChildWait(current, live) && !pendingChildRepair(current, live)) {
          return this.applyGoalChangeLocked(current, live, { released })
        }
        const resumed = await wakeForChildren(this.passContext, current, this.now)
        if (resumed.mission.revision !== current.revision) this.emit(resumed.mission)
        return reconcileDelivery(resumed, released, resumed.outcome === "skipped" ? "noop" : "reconciled")
      }
      if (live === null || live.status === "complete") {
        // A launch racing startup may already have completed before its idle hook.
        if (this.armedInThisProcess.has(current.id) && !(released && unseen)) return "noop"
        const result = await this.recoverArm(current, live)
        if (!result || result === "unavailable") return result ?? "noop"
        if (result.changed) this.emit(result.mission)
        if (result.armed && result.mission.status === "running") {
          this.armedInThisProcess.add(current.id)
          return "reconciled"
        }
        return "noop"
      }
      if (live.status === "paused") return this.applyGoalChangeLocked(current, live, { released })
      // A final report accepted during the read owns settlement before a
      // passive snapshot can retire the still-unidentified dispatch.
      const pending = replayPendingReports(this.store, current, "wake")
      if (pending && !(await pending).samePass) return "reconciled"
      const synced = await this.native.armGoal(current, live)
      if (synced.changed) this.emit(synced.mission)
      if (synced.mission.pendingInstruction) this.recheckInstruction(synced.mission)
      return "noop"
    }

    if (current.status === "idle" && current.sessionID) {
      const live = await this.native.readGoal(current.sessionID)
      if (this.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      if (live !== null && live.status !== "complete" && issuedGoal(current, live)) {
        await this.store.assertCoordinator(current)
        const { result: cleared } = await this.native.clearGoalCommand(current, live.id)
        if (cleared === "unavailable") return cleared
        return cleared === true ? "reconciled" : "noop"
      }
    }
    return "noop"
  }

  /** After a restart a shell result is unknown. Only a new scheduled pass may run its command again. */
  private async failOrphanedShell(mission: MissionDocV3, resume: boolean): Promise<void> {
    const inventory = resume ? await this.native.requireScheduleInventory(mission) : undefined
    const ts = this.now()
    const id = mission.runs.at(-1)!.id
    const settled = await this.store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== mission.sessionID || cur.runs.at(-1)?.id !== id || !isShellPass(cur) || isRunningShellPass(cur)) {
        throw new MissionStoreError("conflict", "Mission pass changed")
      }
      return {
        ...cur,
        status: !resume && cur.status === "paused" ? "paused" : cur.schedules.some(s => s.enabled) ? "idle" : "failed",
        runs: cur.runs.map(r => r.id === id ? { ...r, status: "failed", endedAt: ts } : r),
        schedules: (inventory ? reactivatedSchedules(cur, inventory) : cur.schedules)
          .map(s => s.lastRunID === id ? { ...s, lastOutcome: "failed" } : s),
      }
    }, "retry")
    const closed = await this.native.syncAutomations(settled, inventory)
    await this.syncParentNode({ ...closed, status: "failed" }, ts)
    this.emit(closed)
  }

  async resolveSessionContext(
    sessionID: string, step = false,
  ): Promise<{ readonly role: "coordinator" | "task" | "descendant" | "none"; readonly missionID?: string; readonly taskKey?: string; readonly taskID?: string; readonly workerOrder?: number; readonly snippet?: string }> {
    if (this.isAborted()) throw new Error("Mission plugin aborted")
    const docs = await this.store.list()
    if (this.isAborted()) throw new Error("Mission plugin aborted")
    if (docs.length === 0) return { role: "none" }
    const direct = findOwnerInDocs(docs, sessionID)
    if (direct) {
      this.autonomy.bindUsage(sessionID, direct.mission, docs, step)
      return !direct.node
        ? { role: "coordinator", missionID: direct.mission.id, snippet: renderMissionContext(direct.mission) }
        : { role: "task", missionID: direct.mission.id, taskKey: direct.node.key, taskID: direct.node.id,
          workerOrder: direct.order, snippet: renderMissionContext(direct.mission, direct.node) }
    }
    if (typeof this.ctx.session?.get !== "function") return { role: "none" }
    const isNotFound = (error: unknown) =>
      typeof error === "object"
      && error !== null
      && "_tag" in error
      && (error._tag === "Session.NotFoundError" || error._tag === "SessionNotFoundError")
    const seen = new Set<string>([sessionID])
    let cursor = sessionID
    for (let depth = 0; depth < 32; depth += 1) {
      if (this.isAborted()) throw new Error("Mission plugin aborted")
      const info = await this.native.run(
        this.ctx.session
          .get({ sessionID: Session.ID.make(cursor) })
          .pipe(Effect.catch(error => (isNotFound(error) ? Effect.succeed(undefined) : Effect.fail(error)))),
      )
      const parentID = info && (!info.projectID
        || ownedByProject(info.projectID, info.location?.directory, this.store.projectID, this.store.projectCanonical))
        ? info.parentID : undefined
      if (!parentID || seen.has(parentID)) return { role: "none" }
      seen.add(parentID)
      const ancestor = findOwnerInDocs(docs, parentID)
      if (ancestor) {
        this.autonomy.bindUsage(sessionID, ancestor.mission, docs, step)
        return { role: "descendant", missionID: ancestor.mission.id, snippet: renderDescendantContext(ancestor.mission) }
      }
      cursor = parentID
    }
    throw new Error("Mission ancestry depth exceeded")
  }

  async buildContextInjection(sessionID: string): Promise<string | undefined> {
    try {
      return (await this.resolveSessionContext(sessionID)).snippet
    } catch {
      return undefined
    }
  }

  async handleSessionIdle(sessionID: string, backgroundCount: number, ownedBackground = backgroundCount, accounting?: Promise<void>): Promise<void> {
    if (this.isAborted()) return
    const observed = nextObservation()
    const at = this.now()
    if (backgroundCount > 0) this.idlePublication.cancel(sessionID)
    const store = this.store.withReadRetry()
    const owner = await store.findOwnerBySessionID(sessionID)
    if (!owner || this.isAborted()) return
    // A task's subagent going idle is its normal end: it returned its result to the coordinator, which records it.
    if (!owner.node) {
      // Reentrant hooks can run in a different Location from the native call.
      const key = `${this.store.projectToken}:${owner.mission.id}`
      const read = idleReads.get(key)
      if (read) {
        read.renewed = true
        read.onIdle?.(ownedBackground > 0, at, () => void this.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting).catch(() => undefined))
        return
      }
      const { projectToken } = this.store
      const owned = ownedBackground > 0
      const activity = pendingText(owner.mission) !== undefined && !ownedBackground
        ? await this.native.sessionActivity(sessionID, owner.mission) : undefined
      const turn = JSON.stringify([key, sessionID, activeRun(owner.mission)?.id, owner.mission.autonomy?.turns])
      const order = observeIdle(turn, observed)
      const finishCheck = owner.mission.autonomy ? order.beginCheck() : undefined
      let adopted = false, replaying = false
      const settle = async (
        opening: boolean | { busyAt: number } | "recorded" | "unavailable" | undefined,
        verifiedStart?: number, replay?: { wait?: number; allowCleared?: boolean },
      ): Promise<void | "unavailable" | "deferred" | "clear-unavailable"> => {
        const sharedBusyAt = typeof opening === "object" ? opening.busyAt
          : activity && activity !== "unavailable" && activity.busy ? activity.busyAt : undefined
        if (this.isAborted()) return
        const mission = await store.get(owner.mission.id).catch(error => {
          if (replay) return "unavailable" as const
          throw error
        })
        if (mission === "unavailable") return mission
        if (this.isAborted()) return
        if (!mission || mission.sessionID !== sessionID || mission.status !== "running" || isShellPass(mission)
          || activeRun(owner.mission)?.id !== activeRun(mission)?.id) return
        if (mission.autonomy) {
          if (!order.current() || mission.autonomy.turns !== owner.mission.autonomy?.turns) return
          if (verifiedStart !== undefined) {
            if (!this.native.matchesOpeningCompletion(owner.mission, mission, verifiedStart, {
              owned, wait: replay?.wait, allowCleared: replay?.allowCleared,
            })) return
            if (order.later().length) return "deferred"
            order.accept()
          } else if (mission.autonomy.since !== owner.mission.autonomy.since) return
          // A hook can observe admission before the lifecycle lock is released.
          const start = this.native.openingStart(mission)
          if (start === Infinity) return
          this.idlePublication.cancel(sessionID, mission.id)
          if (opening !== "recorded") {
            const unavailable = opening === "unavailable" || activity === "unavailable"
            const result = await this.autonomy.idle(mission, owned, unavailable, sharedBusyAt, Boolean(replay))
            if (result === "unavailable" || result === "clear-unavailable") return result
          }
          if (mission.pendingInstruction) this.recheckInstruction(mission, "confirm")
          return
        }
        if (backgroundCount > 0 || !isScheduledPass(mission)) return
        await withGoalControl(store, mission, async () => {
          let live = await this.native.readGoal(sessionID)
          if (live === "unavailable" && !this.isAborted()) live = await this.native.readGoal(sessionID)
          if (this.isAborted() || live === "unavailable") return
          await this.settleIdlePass(mission, { goal: live, idle: true })
          if (live) this.recheckInstruction(mission, live)
        })
      }
      const idle: OpeningIdle = {
        at, observed, owned,
        adopt: () => {
          if (adopted) return
          adopted = true
          order.retain()
        },
        discard: (accepted = false) => {
          if (!adopted) return
          adopted = false
          if (!replaying) finishCheck?.(accepted)
          order.release()
        },
        record: async pausedWait => {
          const current = await this.autonomy.recordOpeningBackground(owner.mission, owned, pausedWait)
          // Confirmation can beat the owner scan as well as the session read.
          if (current && !current.pendingInstruction) void idle.replay(current, false).catch(() => undefined)
          return !current
        },
        replay: (confirmed, fromConfirmed) => {
          replaying = true
          order.retain()
          const wait = fromConfirmed ? confirmed.autonomy?.backgroundAt : owner.mission.autonomy?.backgroundAt
          return this.replayOpeningIdle(
            order, idle, confirmed,
            (start, allowCleared) => settle(true, start, { wait, allowCleared }),
            { owned, wait, finishCheck: valid => finishCheck?.(valid) },
          )
        },
        takeOver: () => {
          if (!this.isAborted()) {
            void this.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting).catch(() => undefined)
          }
        },
      }
      try {
        const opening = owner.mission.autonomy && await this.native.acceptsOpeningSignal(owner.mission, undefined, idle)
        if (!adopted && !replaying) finishCheck?.(opening !== false && opening !== undefined)
        if (opening === false) return
        if (opening === "confirm" || (opening === "recorded" && !order.current())) {
          return this.recheckInstruction(owner.mission, "confirm")
        }
        await withMissionLifecycleLock(projectToken, owner.mission.id, () => settle(opening), { duringControl: async () => {
          if (!owner.mission.autonomy) {
            if (!backgroundCount) this.deferCoordinatorSignal(owner.mission)
            return
          }
          // The native Resume may await this hook. Let it return, then honor
          // usage already received before admitting another turn of this pass.
          const resume = pendingResume(projectToken, owner.mission.id)
          if (resume && owner.mission.status === "running") {
            if (owner.mission.pendingInstruction) {
              if (opening === true) await this.autonomy.recordOpeningBackground(owner.mission, owned)
              return
            }
            order.retain()
            void Promise.all([resume, accounting]).then(() =>
              withMissionLifecycleLock(projectToken, owner.mission.id, () => settle(opening), "after-control"))
              .catch(() => undefined).finally(order.release)
          }
        } })
      } finally {
        if (!adopted && !replaying) finishCheck?.(false)
        order.release()
      }
    }
  }

  private replayOpeningIdle(
    order: IdleOrderHandle, idle: OpeningIdle, target: MissionDocV3,
    settle: (start: number, allowCleared: boolean) => Promise<void | "unavailable" | "deferred" | "clear-unavailable">,
    options: { owned: boolean; wait?: number; finishCheck: (accepted: boolean) => void },
  ) {
    let first = true, allowCleared = false, outcome: "accepted" | "rejected" | "unavailable" = "rejected"
    return this.retryReconciliation(async () => {
      if (!order.current() || this.isAborted()) { outcome = "rejected"; return "noop" }
      // A delayed storage retry needs fresh evidence of the same execution.
      const start = first && typeof idle.start === "number"
        ? idle.start
        : await this.native.retryOpeningStart(target, { owned: options.owned, wait: options.wait, allowCleared })
      first = false
      if (start === "unavailable") { outcome = "unavailable"; return start }
      if (typeof start !== "number" || start > idle.at || (typeof idle.start === "number" && start !== idle.start)) {
        outcome = "rejected"
        return "noop"
      }
      idle.start = start
      while (true) {
        // Only the detached replay waits for a later hook's verdict. Either
        // native read can itself be awaiting the other hook's return.
        const pending = order.later()
        if (pending.length) {
          await Promise.all(pending)
          if (!order.current() || this.isAborted()) { outcome = "rejected"; return "noop" }
          continue
        }
        const result = await withMissionLifecycleLock(this.store.projectToken, target.id, () => settle(start, allowCleared), "after-control")
        if (result === "deferred") continue
        if (result === "clear-unavailable") {
          allowCleared = true
          outcome = "unavailable"
          return "unavailable"
        }
        if (result === "unavailable") {
          outcome = "unavailable"
          return "unavailable"
        }
        outcome = order.accepted() ? "accepted" : "rejected"
        return "reconciled"
      }
    }, { attempted: idle.start === "unavailable" }).finally(() => {
      options.finishCheck(outcome === "accepted" || (outcome === "unavailable" && !this.isAborted()))
      order.release()
    })
  }

  async readTree(missionID?: string, callerSessionID?: string): Promise<{ mission?: MissionDocV3; tree: MissionDocV3[]; rollup?: MissionTreeRollup }> {
    const all = await this.store.list()
    const targetID = missionID ?? (callerSessionID ? (await this.store.findBySessionID(callerSessionID))?.id : undefined)
    if (!targetID) return { tree: all }
    const found = await this.store.treeOf(targetID)
    if (!found) throw new MissionStoreError("not-found", `Mission ${targetID} not found`)
    return { mission: found.root, tree: found.docs, rollup: found.rollup }
  }

  async listWithRollups(): Promise<Array<{ mission: MissionDocV3; rollup: MissionTreeRollup }>> {
    const all = await this.store.list()
    return all.map(mission => ({ mission, rollup: computeRollup(mission.id, all) }))
  }
}
