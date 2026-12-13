import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import type { Goal } from "@opencode/schema/goal"
import { AbsolutePath } from "@opencode/schema/schema"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import type { EventEvaluatorDeps } from "./events"
import {
  MISSION_GOAL_ARMING_GRACE_MS, assertProfilesFit, assertSchedulesFit, isRestartResumable,
  MISSION_SESSION_PERMISSIONS, MissionNativeBridge, buildOpeningPrompt, defaultRunShell, executionCreateFields,
  formatUpwardNotice, mapMissionStatusToNodeStatus, mapReportToNodeStatus, renderDescendantContext,
  renderMissionContext, stripScheduleServerFields, type MissionScheduleInput,
} from "./runtime-helpers"
import { withMissionLifecycleLock } from "./runtime-locks"
import { MissionAutonomy, activeRun, newPass } from "./autonomy"
import { getPlaybook } from "./playbooks"
import {
  closeIdlePass, failUndeliveredLaunch, idlePassEnd, isScheduledPass, markLaunchPending, runScheduleTick, settleIdlePassLocked, type ScheduleTickResult,
} from "./runtime-schedule"
import {
  MISSION_OBJECTIVE_MAX, MISSION_SUMMARY_MAX, MISSION_TITLE_MAX, MISSION_V3_VERSION,
  isTerminalMissionStatus, makeId, ownedByProject, trimText,
  type MissionControlAction, type MissionDocV3, type MissionExecutionV3, type MissionNodeStatus, type MissionNodeV3,
  type MissionProfilesV3,
  type MissionReportOutcome, type MissionReportV3, type MissionRunV3, type MissionScheduleV3,
  type MissionStatus, type MissionTemplateId, type MissionTreeRollup,
} from "./schema"
import { MissionStoreError, MissionStoreV3, computeRollup, nodeForSession, uniqueSubMissionNodeKey } from "./store"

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
  readonly waitForChildren?: boolean
  readonly callerSessionID: string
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
}

export interface ReconcileStartupOptions {
  readonly missionIDs?: readonly string[]
  readonly retryDelayMs?: number
  readonly maxUnavailableRetries?: number
}

const DEFAULT_RECONCILE_RETRY_DELAY_MS = 200
const DEFAULT_RECONCILE_UNAVAILABLE_RETRIES = 2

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
  private readonly now: () => number
  private readonly runShell: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
  private readonly native: MissionNativeBridge
  private readonly signal?: AbortSignal
  private readonly armedInThisProcess = new Set<string>()
  readonly autonomy: MissionAutonomy

  constructor(
    private readonly ctx: Plugin.Context,
    readonly store: MissionStoreV3,
    private readonly options: MissionRuntimeOptions = {},
  ) {
    this.now = options.now ?? Date.now
    this.runShell = options.runShell ?? defaultRunShell
    this.signal = options.signal
    this.native = new MissionNativeBridge(ctx, store, this.now, this.signal)
    this.autonomy = new MissionAutonomy(ctx, store, this.native, this.now, doc => this.emit(doc),
      id => this.controlMission(id, "pause", { suspended: true }), child => this.syncParentNode(child, this.now()), this.signal)
  }

  private isAborted(): boolean {
    return this.signal?.aborted === true
  }

  private emit(doc: Pick<MissionDocV3, "id" | "rootID" | "revision">): void {
    if ("autonomy" in doc) this.autonomy.track(doc as MissionDocV3)
    this.options.onChanged?.({ missionID: doc.id, rootID: doc.rootID, revision: doc.revision })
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
  private async ensureRootCoordinator(doc: MissionDocV3): Promise<MissionDocV3> {
    if (!doc.parentID || !doc.sessionID || (doc.status !== "idle" && doc.status !== "draft")) return doc
    const info = await this.native.runSafe(
      this.ctx.session.get({ sessionID: Session.ID.make(doc.sessionID) }).pipe(Effect.map(v => v as Session.Info | undefined)), undefined)
    if (!info?.parentID) return doc
    // The replacement keeps the old conversation's checkout, whichever worktree runs this reconciliation.
    const sessionID = await this.createMissionSession(
      doc.id, doc.rootID, doc.parentID, doc.title, info.location?.directory, doc.profiles?.coordinator)
    await this.native.deleteAutomations(doc)
    const switched = await this.store.update(doc.id, undefined, cur => ({
      ...cur, sessionID, schedules: cur.schedules.map(({ automationID: _moved, ...schedule }) => schedule),
    }))
    const updated = await this.native.syncAutomations(switched)
    await this.syncParentNode(updated, this.now())
    this.emit(updated)
    return updated
  }

  private async resolveCalendarCoordinator(doc: MissionDocV3): Promise<MissionDocV3> {
    const directory = doc.migrationCalendarDirectory ??
      (!doc.sessionID && doc.schedules.some(s => s.enabled) ? this.ctx.location.directory : undefined)
    if (!directory || (doc.status !== "idle" && doc.status !== "running")) return doc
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

  private async ensureCalendarCoordinator(doc: MissionDocV3): Promise<MissionDocV3> {
    const resolved = await this.resolveCalendarCoordinator(doc)
    return resolved === doc ? doc : this.store.update(doc.id, doc.revision, () => resolved)
  }

  private async syncParentNode(child: MissionDocV3, ts: number): Promise<void> {
    if (!child.parentID) return
    const parent = await this.store.get(child.parentID)
    if (!parent || !parent.nodes.some(n => n.kind === "mission" && n.childMissionID === child.id)) return
    const nodeStatus = mapMissionStatusToNodeStatus(child.status)
    this.emit(await this.store.update(parent.id, undefined, cur => ({
      ...cur,
      nodes: cur.nodes.map(n =>
        n.kind === "mission" && n.childMissionID === child.id
          ? { ...n, status: nodeStatus, ...(child.sessionID ? { sessionID: child.sessionID } : {}), updatedAt: ts }
          : n,
      ),
    })))
    if (parent.autonomy && child.status !== "running") await this.autonomy.childChanged(parent.id)
  }

  async createMission(input: CreateMissionInput): Promise<MissionDocV3> {
    const ts = this.now()
    const parentID = input.parentID ?? null
    const parent = parentID ? await this.store.get(parentID) : undefined
    if (parentID && !parent) throw new MissionStoreError("not-found", `Parent mission ${parentID} not found`)
    assertProfilesFit(input.profiles, input.template ?? "custom")
    assertSchedulesFit(input.schedules)
    if (input.tokenBudget !== undefined && (input.sessionID || !Number.isSafeInteger(input.tokenBudget) || input.tokenBudget <= 0)) {
      throw new MissionStoreError("invalid", "Expected a positive token budget")
    }
    if (input.sessionID !== undefined) {
      if (!input.sessionID.trim()) {
        throw new MissionStoreError("invalid", "Session ID cannot be empty")
      }
      // The Mission switches its coordinator's agent and model: only this project's conversations can be adopted.
      const info = await this.native.runSafe(
        this.ctx.session.get({ sessionID: Session.ID.make(input.sessionID) }).pipe(Effect.map(v => v as Session.Info | undefined)), undefined)
      if (!info || !ownedByProject(info.projectID, info.location?.directory, this.store.projectID, this.store.projectCanonical)) {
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

    const sessionID = input.sessionID
      ?? await this.createMissionSession(id, rootID, parentID, title, undefined, input.profiles?.coordinator)

    const runs: MissionRunV3[] = shouldStart
      ? [{ id: makeId("run"), trigger: parent ? "parent" : "manual", status: "running", startedAt: ts }]
      : []

    let goalQueued = false
    const created = await withMissionLifecycleLock(this.store.projectToken, id, async () => {
      let doc = await this.store.create({
        version: MISSION_V3_VERSION, id, projectID: this.store.projectID, projectCanonical: this.store.projectCanonical,
        parentID, rootID, title, objective, ...(input.notes ? { notes: input.notes } : {}),
        template: input.template ?? "custom", status: initialStatus, sessionID,
        ...(!input.sessionID && this.options.driver !== "native" ? { autonomy: newPass(ts, input.tokenBudget) } : {}),
        ...(input.profiles ? { profiles: input.profiles } : {}),
        autoReport: input.autoReport ?? (parentID !== null),
        nodes: [], schedules, runs, reports: [], revision: 1, createdAt: ts, updatedAt: ts,
      })

      if (parent) {
        this.emit(await this.store.update(parent.id, undefined, cur => ({
          ...cur,
          nodes: [...cur.nodes, {
            id: makeId("nod"), key: uniqueSubMissionNodeKey(cur.nodes, doc.id), kind: "mission", title: doc.title,
            brief: trimText(doc.objective, 240), status: shouldStart ? "running" : "pending", blockedBy: [],
            childMissionID: doc.id, ...(doc.sessionID ? { sessionID: doc.sessionID } : {}), createdAt: ts, updatedAt: ts,
          }],
        })))
      }

      doc = await this.native.syncAutomations(doc)
      if (shouldStart) {
        const armed = await this.native.armGoal(doc)
        doc = armed.mission
        goalQueued = armed.armed
        if (armed.armed) this.armedInThisProcess.add(doc.id)
      }
      this.emit(doc)
      return doc
    })
    if (shouldStart && created.sessionID) {
      // A given conversation with an already active goal was not switched by armGoal.
      await this.native.applyExecution(created.sessionID, created.profiles?.coordinator)
      // A queued goal runs the Mission even without its brief: only a start with nothing delivered fails.
      const opening = buildOpeningPrompt(created)
      if (!(await this.native.promptSession(created.sessionID, opening)) && !goalQueued) {
        if (this.isAborted()) {
          await markLaunchPending(this.passContext, created.id, created.runs.at(-1)?.id, opening)
          return (await this.store.get(created.id)) ?? created
        }
        await failUndeliveredLaunch(this.passContext, created.id, created.runs.at(-1)?.id, this.now())
        return (await this.store.get(created.id)) ?? created
      }
    }
    return created
  }

  async updateMission(input: UpdateMissionInput): Promise<MissionDocV3> {
    return withMissionLifecycleLock(this.store.projectToken, input.missionID, async () => {
      const edit = (cur: MissionDocV3): MissionDocV3 => {
        if (input.profiles !== undefined || input.template !== undefined) {
          assertProfilesFit(input.profiles ?? cur.profiles, input.template ?? cur.template)
        }
        assertSchedulesFit(input.schedules)
        const schedules = input.schedules?.map(raw => {
          const clean = stripScheduleServerFields(raw)
          const id = clean.id || makeId("sch")
          const prev = cur.schedules.find(s => s.id === id)
          if (!prev) return { ...clean, id }
          const conditionsChanged = JSON.stringify(prev.conditions ?? []) !== JSON.stringify(clean.conditions ?? [])
          return {
            ...clean, id,
            ...(prev.automationID ? { automationID: prev.automationID } : {}),
            ...(!conditionsChanged && prev.checkpoints ? { checkpoints: prev.checkpoints } : {}),
            ...(prev.lastTickAt !== undefined && JSON.stringify(prev.trigger) === JSON.stringify(clean.trigger)
              ? { lastTickAt: prev.lastTickAt } : {}),
            ...(prev.lastRunID !== undefined ? { lastRunID: prev.lastRunID } : {}),
            ...(prev.lastOutcome !== undefined ? { lastOutcome: prev.lastOutcome } : {}),
          }
        }) ?? cur.schedules
        let status = cur.status
        const inProgress = status === "running" || cur.runs.some(r => r.status === "running")
        if (input.scheduleEnabled !== undefined) {
          if (!schedules.some(s => s.enabled) || inProgress) {
            throw new MissionStoreError("invalid", "Use Mission controls during an active pass")
          }
          status = input.scheduleEnabled ? "idle" : "paused"
        } else if (cur.schedules.length && !schedules.length && !inProgress && (status === "idle" || status === "paused")) {
          const last = [...cur.runs].reverse().find(run => run.status !== "skipped")?.status
          status = last === "completed" || last === "failed" || last === "stopped" ? last : "draft"
        }
        const parentID = input.parentID === undefined ? cur.parentID : input.parentID
        const autoReport = parentID === cur.parentID ? cur.autoReport : parentID !== null && (cur.parentID === null || cur.autoReport)
        return {
          ...cur, status, schedules, parentID, autoReport,
          ...(input.title !== undefined ? { title: trimText(input.title, MISSION_TITLE_MAX) } : {}),
          ...(input.objective !== undefined ? { objective: trimText(input.objective, MISSION_OBJECTIVE_MAX) } : {}),
          ...(input.notes !== undefined ? { notes: input.notes } : {}),
          ...(input.template !== undefined ? { template: input.template } : {}),
          ...(input.profiles !== undefined ? { profiles: input.profiles } : {}),
        }
      }
      const save = (mutate: (cur: MissionDocV3) => MissionDocV3, revision?: number) => this.store.updateWithReparent(
        input.missionID, revision, mutate,
        (child, existing, parent, ts) => ({
          id: existing?.id ?? makeId("nod"),
          key: existing?.key ?? uniqueSubMissionNodeKey(parent.nodes, child.id),
          kind: "mission",
          title: child.title,
          brief: trimText(child.objective, 240),
          status: mapMissionStatusToNodeStatus(child.status),
          blockedBy: existing ? [...existing.blockedBy] : [],
          childMissionID: child.id,
          ...(child.sessionID ? { sessionID: child.sessionID } : {}),
          ...(child.summary ? { summary: child.summary } : existing?.summary ? { summary: existing.summary } : {}),
          createdAt: existing?.createdAt ?? ts,
          updatedAt: ts,
        }),
      )
      const persist = async () => {
        if (input.schedules === undefined && input.scheduleEnabled === undefined) return save(edit, input.expectedRevision)
        const current = await this.store.get(input.missionID)
        if (!current) throw new MissionStoreError("not-found", "Mission not found")
        if (input.expectedRevision !== undefined && current.revision !== input.expectedRevision) {
          throw new MissionStoreError("conflict", "Mission revision changed")
        }
        const candidate = await this.resolveCalendarCoordinator(edit(current))
        return this.native.saveScheduleEdit(current, candidate, doc => save(() => doc, current.revision))
      }
      const { doc, changedDocs } = await persist()
      for (const changed of changedDocs) {
        this.emit(changed)
        if (changed.id !== doc.parentID && changed.autonomy?.waiting?.includes(doc.id)) {
          await this.autonomy.childChanged(changed.id)
        }
      }
      this.emit(doc)
      if (doc.parentID && (input.schedules !== undefined || input.scheduleEnabled !== undefined)) {
        await this.autonomy.childChanged(doc.parentID)
      }
      return doc
    })
  }

  async manageTask(input: TaskManageInput): Promise<MissionDocV3> {
    const ts = this.now()
    const mission = await this.store.get(input.missionID)
    if (!mission) throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)

    if (input.action === "interrupt") {
      const target = mission.nodes.find(n => n.key === input.key && n.kind === "task")
      if (!target) throw new MissionStoreError("not-found", `Task ${input.key} not found`)
      if (target.sessionID) await this.native.interruptSession(target.sessionID)
      const updated = await this.store.update(mission.id, mission.revision, cur => ({
        ...cur, nodes: cur.nodes.map(n => (n.key === input.key ? { ...n, status: "cancelled" as const, updatedAt: ts } : n)),
      }))
      this.emit(updated)
      return updated
    }

    const updated = await this.store.update(mission.id, mission.revision, cur => {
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
    if (input.missionID) {
      const mission = await this.store.get(input.missionID)
      if (mission) {
        const matchedNode = mission.sessionID === input.callerSessionID
          ? undefined
          : nodeForSession(mission.nodes, input.callerSessionID, "task")
        owner = { mission, ...(matchedNode ? { node: matchedNode } : {}) }
      }
    } else {
      owner = await this.store.findOwnerBySessionID(input.callerSessionID)
    }
    if (!owner?.mission) throw new MissionStoreError("not-found", "No Mission associated with caller session")

    const targetMission = owner.mission
    const taskKey = input.taskKey ?? (owner.node?.kind === "task" ? owner.node.key : undefined)
    if (input.waitForChildren && (taskKey || input.outcome !== "progress" || targetMission.sessionID !== input.callerSessionID)) {
      throw new MissionStoreError("invalid", "Only the coordinator can request a wait in a Mission progress report")
    }
    if (!taskKey && targetMission.sessionID && input.callerSessionID !== targetMission.sessionID) {
      const callerOwner = await this.store.findOwnerBySessionID(input.callerSessionID)
      if (callerOwner?.node?.kind === "task") {
        throw new MissionStoreError("invalid", "Task worker sessions cannot submit Mission-level reports")
      }
    }
    const reportEntry: MissionReportV3 = {
      id: makeId("rpt"), ...(taskKey ? { nodeKey: taskKey } : {}), sessionID: input.callerSessionID,
      outcome: input.outcome, summary: trimText(input.summary, MISSION_SUMMARY_MAX),
      evidence: [...(input.evidence ?? [])], next: [...(input.next ?? [])], createdAt: ts,
      ...(input.artifact !== undefined ? { artifact: input.artifact } : {}),
    }

    if (taskKey) {
      const targetNode = targetMission.nodes.find(n => n.key === taskKey)
      if (!targetNode) throw new MissionStoreError("not-found", `Task ${taskKey} not found in mission ${targetMission.id}`)
      // A result arriving after the task was cancelled stays in the reports; the task stays cancelled.
      const status = mapReportToNodeStatus(input.outcome)
      let storedReport = reportEntry
      const updated = await this.store.update(targetMission.id, undefined, cur => {
        const late = cur.nodes.some(n => n.key === taskKey && n.status === "cancelled")
        storedReport = late ? { ...reportEntry, late: true } : reportEntry
        return {
          ...cur,
          nodes: cur.nodes.map(n => n.key === taskKey && n.status !== "cancelled"
            ? { ...n, status, ...(n.kind === "task" ? { summaryStatus: status } : {}), summary: reportEntry.summary, updatedAt: ts } : n),
          reports: [...cur.reports, storedReport],
        }
      })
      this.emit(updated)
      const notify = Boolean(updated.sessionID && input.callerSessionID !== updated.sessionID)
      if (notify && updated.sessionID && updated.status === "running") await this.native.promptSession(updated.sessionID, formatUpwardNotice("Task", targetNode.title, storedReport))
      return { mission: updated, report: storedReport, notifiedParent: notify }
    }

    const updated = await withMissionLifecycleLock(this.store.projectToken, targetMission.id, async () => {
      const fresh = await this.store.get(targetMission.id)
      if (!fresh) throw new MissionStoreError("not-found", `Mission ${targetMission.id} not found`)
      const isFinal = input.outcome === "completed" || input.outcome === "failed"
      if (fresh.autonomy && fresh.status !== "running") throw new MissionStoreError("invalid", "Mission is not running")
      if (fresh.autonomy && input.outcome === "completed" && fresh.nodes.some(n => !["completed","cancelled","failed"].includes(n.status))) {
        throw new MissionStoreError("invalid", "Resolve open tasks and sub-Missions before completing the Mission")
      }
      const hasSchedules = fresh.schedules.some(s => s.enabled)
      // A programmed Mission's launch, completed or failed, returns it to idle for the next launch.
      const nextStatus: MissionStatus = !isFinal ? fresh.status : hasSchedules ? "idle" : input.outcome

      let next = await this.store.update(fresh.id, fresh.revision, cur => {
        const runID = activeRun(cur)?.id
        return {
          ...cur, status: nextStatus, summary: reportEntry.summary,
          ...(cur.autonomy && isFinal ? { autonomy: { ...cur.autonomy, phase: "finished" as const } } : {}),
          ...(cur.autonomy && input.outcome === "blocked" ? { status: "paused" as const, autonomy: { ...cur.autonomy, phase: "blocked" as const } } : {}),
          runs: isFinal ? cur.runs.map(run =>
            run.status === "running" && (runID === undefined || run.id === runID)
              ? { ...run, status: input.outcome === "completed" ? "completed" : "failed", endedAt: ts, summary: reportEntry.summary }
              : run,
          ) : cur.runs,
          reports: [...cur.reports, reportEntry],
        }
      })
      if (input.waitForChildren && next.autonomy) next = await this.autonomy.waitForChildren(next) ?? next
      if (next.autonomy && next.status === "paused") next = await this.autonomy.pauseWorkers(next)
      if (isFinal) {
        this.armedInThisProcess.delete(next.id)
        await this.native.clearGoal(next)
        if (isTerminalMissionStatus(nextStatus)) next = await this.native.syncAutomations(next)
      }
      this.emit(next)
      return next
    })

    let notifiedParent = false
    if (updated.autonomy && updated.status === "paused") await this.controlMission(updated.id, "pause", { suspended: true })
    if (updated.parentID && !updated.autoReport && input.outcome !== "progress") {
      await this.syncParentNode({ ...updated, status: input.outcome === "blocked" ? "paused" : input.outcome }, ts)
    }
    if (updated.parentID && updated.autoReport) {
      const parent = await this.store.get(updated.parentID)
      if (parent) {
        // Applied to the latest parent: sibling sub-missions can finish at the same time.
        const parentUpdated = await this.store.update(parent.id, undefined, cur => ({
          ...cur,
          nodes: cur.nodes.map(n => n.kind === "mission" && n.childMissionID === updated.id
            ? { ...n, status: mapReportToNodeStatus(input.outcome), summary: reportEntry.summary, updatedAt: ts }
            : n),
        }))
        this.emit(parentUpdated)
        if (parentUpdated.autonomy) {
          await this.autonomy.childChanged(parentUpdated.id)
          notifiedParent = true
        } else if (parentUpdated.sessionID && parentUpdated.status === "running") {
          await this.native.promptSession(parentUpdated.sessionID, formatUpwardNotice("Sub-mission", updated.title, reportEntry))
          notifiedParent = true
        }
      }
    }
    return { mission: updated, report: reportEntry, notifiedParent }
  }

  handleScheduleTick(missionID: string, scheduleID: string): Promise<ScheduleTickResult> {
    return runScheduleTick({
      directory: this.ctx.location.directory, ...this.passContext,
      now: this.now,
      onGoalArmed: id => { this.armedInThisProcess.add(id) },
      prepareLaunch: doc => withMissionLifecycleLock(this.store.projectToken, doc.id, async () => {
        const latest = await this.store.get(doc.id)
        return latest ? this.ensureRootCoordinator(latest) : doc
      }).catch(() => doc),
      eventDeps: this.options.eventDeps, runShell: this.runShell,
    }, missionID, scheduleID)
  }

  async controlMission(
    missionID: string,
    action: MissionControlAction,
    options: { deleteSessions?: boolean; suspended?: boolean } = {},
  ): Promise<{ affectedIDs: string[]; mission?: MissionDocV3 }> {
    const target = await this.store.get(missionID)
    if (!target) throw new MissionStoreError("not-found", `Mission ${missionID} not found`)
    const treeTopDown = [target, ...(await this.store.descendantsOf(missionID))]
    const ts = this.now()

    if (action === "delete") {
      const bottomUp = [...treeTopDown].reverse(), deleteSessions = options.deleteSessions ?? true
      const deletingIDs = new Set(bottomUp.map(d => d.id))
      const survivingSessions = new Set(
        (await this.store.list())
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
      let targetParentID: string | null = null
      for (const node of bottomUp) {
        await withMissionLifecycleLock(this.store.projectToken, node.id, async () => {
          const latest = await this.store.get(node.id)
          if (!latest) return
          if (latest.id === target.id) targetParentID = latest.parentID
          for (const sch of latest.schedules) {
            if (sch.automationID) await this.native.runSafe(this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(sch.automationID) }), undefined)
          }
          if (latest.sessionID && !survivingSessions.has(latest.sessionID) && !cleanedSessions.has(latest.sessionID)) {
            cleanedSessions.add(latest.sessionID)
            await this.native.clearGoal(latest)
            await this.native.interruptSession(latest.sessionID)
            if (deleteSessions) await this.native.removeSession(latest.sessionID)
          }
          await this.store.remove(latest.id)
          this.autonomy.track({ ...latest, status: "stopped" })
          this.armedInThisProcess.delete(latest.id)
          this.emit({ id: latest.id, rootID: latest.rootID, revision: latest.revision + 1 })
        })
      }
      if (targetParentID) {
        const parent = await this.store.get(targetParentID)
        if (parent && parent.nodes.some(n => n.kind === "mission" && n.childMissionID === target.id)) {
          this.emit(await this.store.update(parent.id, undefined, cur => ({
            ...cur, nodes: cur.nodes.filter(n => !(n.kind === "mission" && n.childMissionID === target.id)),
          })))
          if (parent.autonomy) await this.autonomy.childChanged(parent.id)
        }
      }
      return { affectedIDs: bottomUp.map(d => d.id) }
    }

    if (action === "pause" || action === "stop") {
      for (const node of treeTopDown) {
        await withMissionLifecycleLock(this.store.projectToken, node.id, async () => {
          if (options.suspended && (this.isAborted() || (await this.store.get(missionID))?.status !== "paused")) return
          const latest = await this.store.get(node.id)
          if (!latest || isTerminalMissionStatus(latest.status) || (action === "pause" && latest.status === "paused")) return
          const runningTaskSessions = latest.nodes
            .filter(n => n.kind === "task" && n.status === "running" && n.sessionID)
            .map(n => n.sessionID!)
          let updated = await this.store.update(latest.id, undefined, cur => ({
            ...cur,
            status: action === "pause" ? "paused" : "stopped",
            ...(cur.autonomy ? { autonomy: { ...cur.autonomy,
              phase: action === "stop" ? "finished" as const : cur.autonomy.phase === "budget" ? "budget" as const : "interrupted" as const } } : {}),
            ...(action === "stop"
              ? {
                  runs: cur.runs.map(r => (r.status === "running" ? { ...r, status: "stopped" as const, endedAt: ts } : r)),
                  nodes: cur.nodes.map(n => (n.kind === "task" && n.status === "running" ? { ...n, status: "cancelled" as const, updatedAt: ts } : n)),
                }
              : {}),
          }))
          this.armedInThisProcess.delete(updated.id)
          updated = await this.native.syncAutomations(updated)
          if (action === "pause") await this.native.pauseGoal(updated)
          else await this.native.clearGoal(updated)
          for (const sid of runningTaskSessions) await this.native.interruptSession(sid)
          if (updated.sessionID) await this.native.interruptSession(updated.sessionID)
          await this.syncParentNode(updated, ts)
          this.emit(updated)
        })
      }
      return { affectedIDs: treeTopDown.map(d => d.id), mission: await this.store.get(missionID) }
    }

    if (action === "resume") {
      for (const node of treeTopDown) {
        if (this.isAborted()) break
        await withMissionLifecycleLock(this.store.projectToken, node.id, async () => {
          if (this.isAborted()) return
          const latest = await this.store.get(node.id)
          if (!latest || latest.status !== "paused") return
          if (node.id !== missionID && latest.parentID && (await this.store.get(latest.parentID))?.status === "paused") return
          if (this.isAborted()) return
          const nextStatus: MissionStatus = !latest.runs.some(r => r.status === "running") && latest.schedules.some(s => s.enabled) ? "idle" : "running"
          let updated = await this.store.update(latest.id, undefined, cur => ({ ...cur, status: nextStatus,
            ...(cur.autonomy ? { autonomy: { ...newPass(ts, cur.autonomy.tokenBudget), turns: cur.autonomy.turns,
              cost: cur.autonomy.cost, tokens: cur.autonomy.tokens,
              budgetBase: cur.autonomy.phase === "budget" ? cur.autonomy.tokens : cur.autonomy.budgetBase ?? 0 } } : {}),
          }))
          updated = await this.ensureCalendarCoordinator(updated)
          if (nextStatus === "running") {
            const armed = await this.native.armGoal(updated)
            updated = armed.mission
            if (armed.armed) this.armedInThisProcess.add(updated.id)
            if (updated.autonomy) {
              this.autonomy.track(updated)
              await this.native.applyExecution(updated.sessionID!, updated.profiles?.coordinator)
              if (!await this.native.promptSession(updated.sessionID!, buildOpeningPrompt(updated, "Resume"))) {
                if (this.isAborted()) {
                  updated = await this.store.update(updated.id, undefined, cur => ({
                    ...cur, status: "paused", ...(latest.autonomy ? { autonomy: latest.autonomy } : {}),
                  }))
                  await this.syncParentNode(updated, ts)
                  return
                }
                updated = await this.store.update(updated.id, undefined, cur => ({
                  ...cur, status: "paused", autonomy: { ...cur.autonomy!, phase: "error" },
                }))
              }
            }
          }
          updated = await this.native.syncAutomations(updated)
          await this.syncParentNode(updated, ts)
          this.emit(updated)
          if (updated.status === "paused") throw new MissionStoreError("invalid", "Coordinator resume was not delivered")
        })
      }
      return { affectedIDs: treeTopDown.map(d => d.id), mission: await this.store.get(missionID) }
    }

    let startGoalQueued = false
    const startResult = await withMissionLifecycleLock(this.store.projectToken, missionID, async () => {
      const stored = await this.store.get(missionID)
      if (!stored) throw new MissionStoreError("not-found", `Mission ${missionID} not found`)
      if (stored.status === "running") {
        return { started: false as const, mission: stored }
      }
      const current = await this.ensureRootCoordinator(stored)
      let sessionID = current.sessionID
      if (!sessionID) {
        sessionID = await this.createMissionSession(
          current.id, current.rootID, current.parentID, current.title, undefined, current.profiles?.coordinator)
      }
      let started = await this.store.update(current.id, current.revision, cur => ({
        ...cur,
        status: "running",
        sessionID,
        ...(cur.goal ? { goal: { ...cur.goal, restartResumes: 0, updatedAt: ts } } : {}),
        runs: [...cur.runs, { id: makeId("run"), trigger: "manual", status: "running", startedAt: ts }],
        ...(cur.autonomy ? { autonomy: newPass(ts, cur.autonomy.tokenBudget) } : {}),
      }))
      started = await this.native.syncAutomations(started)
      const armed = await this.native.armGoal(started)
      started = armed.mission
      startGoalQueued = armed.armed
      if (armed.armed) this.armedInThisProcess.add(started.id)
      await this.syncParentNode(started, ts)
      this.emit(started)
      return { started: true as const, mission: started }
    })
    if (!startResult.started) {
      return { affectedIDs: [], mission: startResult.mission }
    }
    if (startResult.mission.sessionID) {
      await this.native.applyExecution(startResult.mission.sessionID, startResult.mission.profiles?.coordinator)
      const opening = buildOpeningPrompt(startResult.mission)
      if (!(await this.native.promptSession(startResult.mission.sessionID, opening)) && !startGoalQueued) {
        if (this.isAborted()) {
          await markLaunchPending(this.passContext, startResult.mission.id, startResult.mission.runs.at(-1)?.id, opening)
          return { affectedIDs: [startResult.mission.id], mission: (await this.store.get(startResult.mission.id)) ?? startResult.mission }
        }
        await failUndeliveredLaunch(this.passContext, startResult.mission.id, startResult.mission.runs.at(-1)?.id, this.now())
        return { affectedIDs: [startResult.mission.id], mission: (await this.store.get(startResult.mission.id)) ?? startResult.mission }
      }
    }
    return { affectedIDs: [startResult.mission.id], mission: startResult.mission }
  }

  async handleGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void> {
    if (this.isAborted()) return
    const owner = await this.store.findOwnerBySessionID(sessionID)
    if (!owner || owner.node || owner.mission.autonomy || this.isAborted()) return
    await withMissionLifecycleLock(this.store.projectToken, owner.mission.id, async () => {
      const resumed = await this.applyGoalChangeLocked(owner.mission.id, sessionID, goal)
      // A failed execution pauses the goal and may skip the idle event: the pass ends here once the coordinator is idle.
      if (resumed || goal?.status === "active" || this.isAborted()) return
      const current = await this.store.get(owner.mission.id)
      if (current) {
        if (goal?.status === "paused") await this.settleIdlePass(current)
        if (current.parentID) await this.autonomy.childChanged(current.parentID)
      }
    })
  }

  private async settleIdlePass(mission: MissionDocV3): Promise<boolean> {
    const settled = await settleIdlePassLocked(this.passContext, mission, this.now())
    if (settled) this.armedInThisProcess.delete(settled.id)
    return settled !== undefined
  }

  private get passContext() {
    return { store: this.store, native: this.native, emit: (doc: Pick<MissionDocV3, "id" | "rootID" | "revision">) => this.emit(doc),
      syncParent: (child: MissionDocV3) => this.syncParentNode(child, this.now()) }
  }

  private async applyGoalChangeLocked(
    missionID: string,
    sessionID: string,
    goal: Goal.State | null,
    prefetchedMission?: MissionDocV3,
  ): Promise<boolean> {
    if (this.isAborted()) return false
    const mission = prefetchedMission ?? await this.store.get(missionID)
    if (!mission || mission.sessionID !== sessionID || this.isAborted()) return false
    const ts = this.now()
    if (goal && isRestartResumable(mission, goal)) {
      await this.native.applyExecution(sessionID, mission.profiles?.coordinator)
      const sent = await this.native.sendGoalCommand(sessionID, "resume")
      if (this.isAborted()) return false
      if (sent) {
        this.emit(await this.store.update(mission.id, undefined, cur => ({
          ...cur,
          goal: {
            goalID: goal.id, status: "active", restartResumes: (cur.goal?.restartResumes ?? 0) + 1,
            lastResumedBoot: goal.boot, updatedAt: ts,
          },
        })))
        return true
      }
    }
    if (
      mission.goal
      && mission.goal.armingAt === undefined
      && mission.goal.goalID === goal?.id
      && mission.goal.status === goal?.status
    ) {
      return false
    }
    if (this.isAborted()) return false
    this.emit(await this.store.update(mission.id, undefined, cur => ({
      ...cur,
      goal: {
        ...(goal?.id ? { goalID: goal.id } : {}), ...(goal?.status ? { status: goal.status } : {}),
        restartResumes: cur.goal?.restartResumes ?? 0,
        ...(cur.goal?.lastResumedBoot ? { lastResumedBoot: cur.goal.lastResumedBoot } : {}), updatedAt: ts,
      },
    })))
    return false
  }

  /**
   * Reconciles stored Missions (all stored Missions by default) until aborted.
   * Each Mission is isolated and reconciled under `withMissionLifecycleLock`, with bounded retries
   * when storage listing or `opencode.goal` RPC is transiently unavailable during startup.
   */
  async reconcileStartup(options: ReconcileStartupOptions = {}): Promise<number> {
    const retryDelayMs = options.retryDelayMs ?? DEFAULT_RECONCILE_RETRY_DELAY_MS
    const maxUnavailableRetries = options.maxUnavailableRetries ?? DEFAULT_RECONCILE_UNAVAILABLE_RETRIES

    let ids: readonly string[]
    if (options.missionIDs) {
      ids = options.missionIDs
    } else {
      let listed: MissionDocV3[] | undefined
      for (let attempt = 0; attempt <= 1; attempt++) {
        if (this.isAborted()) return 0
        try {
          listed = await this.store.list()
          break
        } catch {
          if (attempt === 1 || !(await sleepWithSignal(retryDelayMs, this.signal))) return 0
        }
      }
      ids = (listed ?? []).map(doc => doc.id)
    }

    let reconciled = 0
    let pending: readonly string[] = ids
    for (let pass = 0; pass <= maxUnavailableRetries && pending.length > 0; pass++) {
      if (pass > 0 && !(await sleepWithSignal(retryDelayMs, this.signal))) break
      const unavailable: string[] = []
      for (const id of pending) {
        if (this.isAborted()) return reconciled
        try {
          const outcome = await withMissionLifecycleLock(this.store.projectToken, id, () =>
            this.reconcileMissionLocked(id),
          )
          if (outcome === "budget") await this.controlMission(id, "pause")
          if (outcome === "reconciled") reconciled++
          else if (outcome === "unavailable") unavailable.push(id)
        } catch {
          // Isolate per-Mission failures so remaining Missions still reconcile.
        }
      }
      pending = unavailable
    }
    return reconciled
  }

  private async reconcileMissionLocked(missionID: string): Promise<"reconciled" | "noop" | "unavailable" | "budget"> {
    if (this.isAborted()) return "noop"
    const doc = await this.store.get(missionID)
    if (!doc || this.isAborted()) return "noop"
    if (doc.status === "running" && doc.autonomy?.phase === "budget") return "budget"
    const current = await this.native.syncAutomations(await this.ensureRootCoordinator(await this.ensureCalendarCoordinator(doc)))
    if (current.revision !== doc.revision) this.emit(current)
    if (this.isAborted()) return "noop"
    if (current.autonomy) {
      if (await this.autonomy.reconcile(current) === "unavailable") return "unavailable"
      return "reconciled"
    }

    // A scheduled pass that ended while the server was down closes instead of being re-armed.
    if (await this.settleIdlePass(current)) return "reconciled"
    if (current.status === "running" && current.sessionID) {
      const live = await this.native.readGoal(current.sessionID)
      if (this.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      if (live === null || live.status === "complete") {
        if (live === null && this.armedInThisProcess.has(current.id)) return "noop"
        const result = await this.native.armGoal(current, live)
        if (result.changed) this.emit(result.mission)
        if (result.armed) {
          this.armedInThisProcess.add(current.id)
          return "reconciled"
        }
        return "noop"
      }
      if (live.status === "paused") {
        const resumed = await this.applyGoalChangeLocked(current.id, current.sessionID, live, current)
        return resumed ? "reconciled" : "noop"
      }
      const synced = await this.native.armGoal(current, live)
      if (synced.changed) this.emit(synced.mission)
      return "noop"
    }

    if (current.status === "idle" && current.sessionID) {
      const live = await this.native.readGoal(current.sessionID)
      if (this.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      if (live !== null && live.status !== "complete") {
        const cleared = await this.native.sendGoalCommand(current.sessionID, "clear")
        return cleared ? "reconciled" : "noop"
      }
    }
    return "noop"
  }

  async resolveSessionContext(
    sessionID: string,
  ): Promise<{ readonly role: "coordinator" | "task" | "descendant" | "none"; readonly missionID?: string; readonly taskKey?: string; readonly snippet?: string }> {
    if (this.isAborted()) throw new Error("Mission plugin aborted")
    const docs = await this.store.list()
    if (this.isAborted()) throw new Error("Mission plugin aborted")
    if (docs.length === 0) return { role: "none" }
    const findDirectOwner = (id: string): { role: "coordinator"; mission: MissionDocV3 } | { role: "task"; mission: MissionDocV3; node: MissionNodeV3 } | undefined => {
      for (const doc of docs) if (doc.sessionID === id) return { role: "coordinator", mission: doc }
      for (const doc of docs) {
        const node = nodeForSession(doc.nodes, id, "task")
        if (node) return { role: "task", mission: doc, node }
      }
      return undefined
    }
    const direct = findDirectOwner(sessionID)
    if (direct) {
      this.autonomy.bindUsage(sessionID, direct.mission, docs)
      return direct.role === "coordinator"
        ? { role: "coordinator", missionID: direct.mission.id, snippet: renderMissionContext(direct.mission) }
        : { role: "task", missionID: direct.mission.id, taskKey: direct.node.key, snippet: renderMissionContext(direct.mission, direct.node) }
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
      const ancestor = findDirectOwner(parentID)
      if (ancestor) {
        this.autonomy.bindUsage(sessionID, ancestor.mission, docs)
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

  async handleSessionIdle(sessionID: string, backgroundCount: number): Promise<void> {
    if (this.isAborted()) return
    const owner = await this.store.findOwnerBySessionID(sessionID)
    if (!owner || this.isAborted()) return
    const ts = this.now()
    // A task's subagent going idle is its normal end: it returned its result to the coordinator, which records it.
    if (!owner.node) {
      await withMissionLifecycleLock(this.store.projectToken, owner.mission.id, async () => {
        if (this.isAborted()) return
        const mission = await this.store.get(owner.mission.id)
        if (!mission || mission.sessionID !== sessionID || mission.status !== "running") return
        if (mission.autonomy) {
          await this.autonomy.idle(mission, backgroundCount > 0)
          return
        }
        if (backgroundCount > 0 || !isScheduledPass(mission)) return
        const armingAt = mission.goal?.armingAt
        const live = await this.native.readGoal(sessionID)
        if (this.isAborted()) return
        if (live === null && armingAt !== undefined && ts - armingAt < MISSION_GOAL_ARMING_GRACE_MS) return
        const end = live === "unavailable" ? undefined : idlePassEnd(mission, live)
        if (end) {
          this.armedInThisProcess.delete(mission.id)
          await closeIdlePass(this.passContext, mission, end, ts)
        }
      })
    }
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
