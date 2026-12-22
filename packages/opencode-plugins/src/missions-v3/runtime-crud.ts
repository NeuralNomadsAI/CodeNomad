import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { MissionAutonomy, activeRun, withPendingUsage } from "./autonomy"
import { pauseForChildren, reserveChildWait } from "./child-wait"
import { getPlaybook } from "./playbooks"
import {
  assertProfilesFit, assertSchedulesFit, coordinatorMarkerID, firstLaunchStatus, formatUpwardNotice,
  mapMissionStatusToNodeStatus, mapReportToNodeStatus, matchesRegistrationName, MissionNativeBridge,
  newScheduleGeneration, stripScheduleServerFields, type ArmGoalResult, type MissionScheduleInput,
} from "./runtime-helpers"
import {
  assertAvailable, assertNoPendingStop, assertNotPausing, deferForTree, pendingResume,
  withMissionLifecycleLock, withMissionTreeChange, type TreeReplay,
} from "./runtime-locks"
import { isShellPass } from "./runtime-schedule"
import type { MissionWakeCoordinator } from "./runtime-wake"
import {
  MISSION_OBJECTIVE_MAX, MISSION_SUMMARY_MAX, MISSION_TITLE_MAX, MISSION_V3_VERSION,
  beforeFirstPass, isTerminalMissionStatus, lastAdmittedRun, makeId, matchesDeferredTick, ownedByProject,
  passID, tickRuleKey, trimText,
  type MissionControlAction, type MissionDocV3, type MissionExecutionV3, type MissionNodeStatus,
  type MissionNodeV3, type MissionProfilesV3, type MissionReportOutcome, type MissionReportV3,
  type MissionRunV3, type MissionScheduleV3, type MissionStatus, type MissionTemplateId,
} from "./schema"
import {
  MissionStoreError, MissionStoreV3, assertChildAdmission, findOwnerInDocs,
  reportOrder, requireRevision, suspendedCalendar, uniqueSubMissionNodeKey,
} from "./store"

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

interface ReportTarget {
  id: string
  waitRevision?: number
  runID?: string
  coordinator?: string
  task?: { id: string; sessionID?: string; order: number | "evidence" }
}

/** Only publish the initiating operation while it still owns the parent link.
 * A replayed report can change that link without ending the pass (blocked). */
export function ownsParentPublication(before: MissionDocV3, after: MissionDocV3) {
  return after.status === "running" && after.sessionID === before.sessionID && passID(after) === passID(before)
    && before.coordinatorReportID === after.coordinatorReportID
}

export interface MissionCrudHost {
  readonly ctx: Plugin.Context
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly autonomy: MissionAutonomy
  readonly wake: MissionWakeCoordinator
  readonly armedInThisProcess: Set<string>
  readonly driver?: "native" | "mission"
  readonly now: () => number
  readonly passContext: Parameters<typeof reserveChildWait>[0]
  isAborted(): boolean
  emit(doc: MissionDocV3, before?: MissionDocV3): void
  createMissionSession(
    id: string, rootID: string, parentID: string | null, title: string,
    directory?: string, execution?: MissionExecutionV3,
  ): Promise<string>
  resolveCalendarCoordinator(doc: MissionDocV3, previous?: MissionDocV3): Promise<MissionDocV3>
  reconcileCalendarLink(before: MissionDocV3, child: MissionDocV3): Promise<MissionDocV3>
  syncParentNode(child: MissionDocV3, ts: number, options?: {
    committed?: boolean; store?: MissionStoreV3; summary?: string; registered?: boolean; inline?: boolean; reconcileResult?: boolean
  }): Promise<void>
  updateParentNode(
    child: MissionDocV3, ts: number, change: { status?: MissionNodeStatus; summary?: string },
    replay?: boolean, store?: MissionStoreV3, passSummary?: string,
  ): Promise<MissionDocV3 | undefined>
  deliverOpening(launch: ArmGoalResult): Promise<MissionDocV3>
  controlMission(
    missionID: string, action: MissionControlAction,
    options?: { expectedRevision?: number; graceful?: boolean; deleteSessions?: boolean; deleteManagedSessions?: boolean },
  ): Promise<{ affectedIDs: string[]; mission?: MissionDocV3 }>
  pauseAutonomousTree(paused: MissionDocV3): Promise<void>
}

export class MissionCrudHandler {
  constructor(private readonly host: MissionCrudHost) {}

  async createMission(input: CreateMissionInput): Promise<MissionDocV3> {
    const ts = this.host.now()
    const parentID = input.parentID ?? null
    const parent = parentID ? await this.host.store.get(parentID) : undefined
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
      const info = await this.host.native.runSafe(
        this.host.ctx.session.get({ sessionID: Session.ID.make(input.sessionID) }).pipe(Effect.map(v => v as Session.Info | undefined)), undefined)
      if (!info || info.id !== input.sessionID || !ownedByProject(info.projectID, info.location?.directory, this.host.store.projectID, this.host.store.projectCanonical)) {
        throw new MissionStoreError("invalid", `Session ${input.sessionID} is not a conversation of this project`)
      }
      // A coordinator must be a root conversation: a subagent conversation could not delegate its tasks.
      if (info.parentID) throw new MissionStoreError("invalid", `Session ${input.sessionID} is a subagent conversation`)
      const existingOwner = await this.host.store.findOwnerBySessionID(input.sessionID, false, true)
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
      ?? await this.host.createMissionSession(id, rootID, parentID, title, undefined, input.profiles?.coordinator)

    const runs: MissionRunV3[] = shouldStart
      ? [{ id: makeId("run"), trigger: parent ? "parent" : "manual", status: "running", startedAt: ts }]
      : []

    const created = await this.host.native.withLaunchLock(id, async begin => {
      let doc = await withMissionTreeChange(this.host.store, id, parentID, async () => {
        const child = await this.host.store.create({
          version: MISSION_V3_VERSION, id, projectID: this.host.store.projectID, projectCanonical: this.host.store.projectCanonical,
          parentID, rootID, title, objective, ...(input.notes ? { notes: input.notes } : {}),
          template: input.template ?? "custom", status: initialStatus, sessionID, adoptedMarkerID,
          ...(input.profiles ? { profiles: input.profiles } : {}),
          ...(!input.sessionID && this.host.driver !== "native" ? { autonomy: begin(runs[0]?.id, ts, input.tokenBudget) } : {}),
          autoReport: input.autoReport ?? (parentID !== null),
          nodes: [], schedules, runs, reports: [], revision: 1, createdAt: ts, updatedAt: ts,
        }).catch(async error => {
          if (error instanceof MissionStoreError) throw error
          const saved = await this.host.store.get(id)
          if (saved?.sessionID === sessionID && saved.parentID === parentID) return saved
          throw error
        })
        if (parent) {
          const linked = await this.host.store.update(parent.id, undefined, cur => ({
            ...cur,
            nodes: [...cur.nodes, {
              id: makeId("nod"), key: uniqueSubMissionNodeKey(cur.nodes, id), kind: "mission", title,
              brief: trimText(objective, 240), status: mapMissionStatusToNodeStatus(initialStatus), blockedBy: [],
              childMissionID: id, sessionID, createdAt: ts, updatedAt: ts,
            }],
          })).catch(async error => {
            // A rejected write may already have landed. Never undo a confirmed attachment.
            const saved = await this.host.store.get(parent.id)
            if (saved?.nodes.some(n => n.kind === "mission" && n.childMissionID === id)) return saved
            await this.host.store.remove(id)
            throw error
          })
          this.host.emit(linked)
        }
        return child
      }).catch(async error => {
        if (!input.sessionID && !await this.host.store.get(id)) await this.host.native.removeSession(sessionID)
        throw error
      })

      // This Mission ID has just been allocated: it cannot own any prior registrations.
      doc = await this.host.native.syncAutomations(doc, [])
      if (doc.status !== initialStatus || (doc.parentID && firstLaunchStatus(doc) === "failed")) {
        await this.host.syncParentNode(doc, this.host.now())
      }
      const launch = shouldStart
        ? await this.host.native.armGoal(doc, undefined, undefined, Boolean(input.sessionID))
        : { mission: doc, armed: false, changed: false }
      if (launch.armed && launch.mission.status === "running") this.host.armedInThisProcess.add(doc.id)
      this.host.emit(launch.mission)
      return launch
    })
    return shouldStart ? this.host.deliverOpening(created) : created.mission
  }

  async updateMission(input: UpdateMissionInput): Promise<MissionDocV3> {
    return withMissionLifecycleLock(this.host.store.projectToken, input.missionID, async () => {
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
      const commit = (mutate: (cur: MissionDocV3) => MissionDocV3, revision?: number, validateOnly = false) => this.host.store.updateWithReparent(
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
        id => !!pendingResume(this.host.store.projectToken, id),
        validateOnly,
        calendar?.settle,
      )
      const save = (mutate: (cur: MissionDocV3) => MissionDocV3, revision?: number) => input.parentID === undefined
        ? commit(mutate, revision)
        : withMissionTreeChange(this.host.store, input.missionID, input.parentID, () => commit(mutate, revision))
      const persist = async () => {
        const calendarEdit = input.schedules !== undefined || input.scheduleEnabled !== undefined
        if (!calendarEdit && !input.parentID) return save(edit, input.expectedRevision)
        const current = requireRevision(input.missionID, await this.host.store.get(input.missionID), input.expectedRevision)
        if (!calendarEdit) {
          calendar = await this.host.native.planCalendarMove(current)
          return save(edit, current.revision)
        }
        const proposed = edit(current)
        const { doc: plan } = await commit(() => proposed, current.revision, true)
        const candidate = await this.host.resolveCalendarCoordinator({ ...proposed, rootID: plan.rootID }, current)
        return this.host.native.saveScheduleEdit(current, candidate, (doc, plan) => {
          calendar = plan
          return save(() => doc, current.revision)
        }, async restored => {
          this.host.emit(await this.host.reconcileCalendarLink(current, restored))
        })
      }
      const { doc, changedDocs, waiting } = await persist()
      for (const changed of changedDocs) {
        this.host.emit(changed)
        if (changed.id !== doc.parentID && !changed.autonomy) this.host.wake.recheckChildWait(changed)
        if (changed.autonomy?.waiting?.includes(doc.id)) await this.host.wake.checkAutonomousParent(changed)
      }
      if (doc.parentID && !changedDocs.some(d => d.id === doc.parentID)
        && (input.schedules !== undefined || input.scheduleEnabled !== undefined)) {
        const parent = await this.host.store.get(doc.parentID, true)
        if (parent?.autonomy) await this.host.wake.checkAutonomousParent(parent)
      }
      for (const released of waiting) this.host.wake.recheckBranch(released)
      this.host.emit(doc)
      return doc
    })
  }

  async manageTask(input: TaskManageInput): Promise<MissionDocV3> {
    const ts = this.host.now()
    const mission = await this.host.store.get(input.missionID)
    if (!mission) throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)
    assertAvailable(this.host.store.projectToken, mission.id)
    assertNotPausing(this.host.store.projectToken, mission.id)
    assertNoPendingStop(mission)
    if (mission.status === "stopped" && input.status === "running") {
      throw new MissionStoreError("conflict", `Mission ${mission.id} is stopped`)
    }

    if (input.action === "interrupt") {
      const target = mission.nodes.find(n => n.key === input.key && n.kind === "task")
      if (!target) throw new MissionStoreError("not-found", `Task ${input.key} not found`)
      const sid = target.sessionID
      const cancel = () => this.host.store.update(mission.id, undefined, cur => {
        const task = cur.nodes.find(n => n.kind === "task" && n.id === target.id)
        if (!task || task.sessionID !== target.sessionID || task.status !== target.status
          || cur.workerOrder?.[task.id] !== mission.workerOrder?.[task.id]) {
          throw new MissionStoreError("conflict", `Task ${input.key} changed during interruption`)
        }
        return { ...cur, nodes: cur.nodes.map(n => n === task ? { ...n, status: "cancelled", updatedAt: this.host.now() } : n) }
      })
      const updated = sid ? await this.host.store.withControlSessions([mission], async owns => {
        if (!owns(mission, sid) || !await this.host.native.interruptAssignedSession(sid, mission)) {
          throw new MissionStoreError("conflict", `Task ${input.key} changed or could not be interrupted`)
        }
        return cancel()
      }, target) : await cancel()
      this.host.emit(updated)
      return updated
    }

    const updated = await this.host.store.updateTask(mission.id, mission.revision, input, cur => {
      assertNotPausing(this.host.store.projectToken, mission.id)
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
    this.host.emit(updated)
    return updated
  }

  async report(input: ReportMissionInput): Promise<{ mission: MissionDocV3; report: MissionReportV3; notifiedParent: boolean }> {
    const ts = this.host.now()
    let owner: { mission: MissionDocV3; node?: MissionNodeV3 } | undefined
    if (input.missionID !== undefined) {
      const mission = await this.host.store.get(input.missionID)
      if (mission) owner = findOwnerInDocs([mission], input.callerSessionID) ?? { mission }
    } else {
      owner = await this.host.store.findOwnerBySessionID(input.callerSessionID, false, true)
    }
    if (!owner?.mission) throw new MissionStoreError("not-found", "No Mission associated with caller session")

    const targetMission = owner.mission
    const taskKey = input.taskKey ?? (owner.node?.kind === "task" ? owner.node.key : undefined)
    if (input.waitForChildren && (input.outcome !== "progress" || taskKey !== undefined || targetMission.sessionID !== input.callerSessionID)) {
      throw new MissionStoreError("invalid", "Only the coordinator can wait on a Mission progress report")
    }
    if (taskKey === undefined && targetMission.sessionID && input.callerSessionID !== targetMission.sessionID) {
      const callerOwner = await this.host.store.findOwnerBySessionID(input.callerSessionID, false, true)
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
    if (!task && targetMission.status !== "running" && !pendingResume(this.host.store.projectToken, targetMission.id)) {
      assertAvailable(this.host.store.projectToken, targetMission.id)
      if (targetMission.autonomy) throw new MissionStoreError("invalid", "Mission is not running")
      const mission = await this.host.store.update(targetMission.id, undefined, cur => ({
        ...cur, reports: [...cur.reports, reportEntry],
      }), "confirm")
      this.host.emit(mission)
      return { mission, report: reportEntry, notifiedParent: false }
    }

    return this.applyReport({
      id: targetMission.id, runID: passID(targetMission), coordinator: targetMission.sessionID,
      waitRevision: input.waitForChildren ? targetMission.revision : undefined,
      task: task && { id: task.id, sessionID: task.sessionID, order },
    }, reportEntry)
  }

  private async recordReportUpdate(
    target: ReportTarget, reportEntry: MissionReportV3, recovery: TreeReplay | undefined,
  ): Promise<{ updated: MissionDocV3; reportEntry: MissionReportV3; deferred: boolean }> {
    const { createdAt: ts, nodeKey: taskKey, outcome, sessionID: caller } = reportEntry
    const { projectToken } = this.host.store
    const { id } = target
    const isFinal = outcome === "completed" || outcome === "failed"
    const append = (cur: MissionDocV3) =>
      recovery || cur.reports.some(r => r.id === reportEntry.id) ? cur : { ...cur, reports: [...cur.reports, reportEntry] }
    const samePass = (doc: MissionDocV3) => doc.sessionID === target.coordinator && passID(doc) === target.runID
    const assigned = (doc: MissionDocV3) => doc.nodes.find(n => n.kind === "task" && n.key === taskKey
      && n.id === target.task?.id && n.sessionID === target.task.sessionID)
    let deferred = false
    let recorded = false
    const worker = target.task?.sessionID && target.task.sessionID !== target.coordinator && target.task.order !== "evidence"
      ? { id: target.task.id, sessionID: target.task.sessionID, order: target.task.order, byCoordinator: caller === target.coordinator }
      : undefined
    const write = this.host.store.update(id, undefined, cur => {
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
      if (!task && samePass(cur) && pendingResume(projectToken, id)) checkReportCompletion(cur, outcome)
      // Both kinds of report take their FIFO position inside the same storage lock.
      deferred = !evidenceOnly && !recovery && deferForTree(projectToken, id, async replay => {
        if (!await confirmed) return
        const current = await this.host.store.get(id, true)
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
    if (recorded) this.host.emit(updated)
    return { updated, reportEntry, deferred: deferred || !recorded }
  }

  private async applyMissionReport(
    target: ReportTarget, reportEntry: MissionReportV3, recovery: TreeReplay | undefined,
  ): Promise<{ updated: MissionDocV3; parent: MissionDocV3 | undefined }> {
    const { createdAt: ts, outcome } = reportEntry
    const { projectToken } = this.host.store
    const { id } = target
    const isFinal = outcome === "completed" || outcome === "failed"
    const append = (cur: MissionDocV3) =>
      recovery || cur.reports.some(r => r.id === reportEntry.id) ? cur : { ...cur, reports: [...cur.reports, reportEntry] }
    const samePass = (doc: MissionDocV3) => doc.sessionID === target.coordinator && passID(doc) === target.runID
    let blocked: MissionDocV3 | undefined
    return withMissionLifecycleLock(projectToken, id, async () => {
      const fresh = requireRevision(id, await this.host.store.get(id, !!recovery))
      // Keep late evidence without settling another pass or overriding a control action.
      if (fresh.status !== "running" || isShellPass(fresh) || !samePass(fresh)) {
        if (fresh.autonomy && !recovery && (fresh.status !== "running" || !samePass(fresh))) {
          throw new MissionStoreError("invalid", "Mission is not running")
        }
        const updated = recovery ? fresh : await this.host.store.update(fresh.id, undefined, append, "confirm")
        this.host.emit(updated)
        return { updated, parent: undefined }
      }
      if (!this.host.autonomy.terminalDecision(fresh)) throw new MissionStoreError("conflict", "Mission token budget exhausted")
      const pendingGoalClear = !fresh.autonomy && isFinal && recovery && this.host.native.pendingGoalClear(fresh, recovery)
      const requested = target.waitRevision === fresh.revision && !recovery
      const wait = requested && !fresh.autonomy ? await reserveChildWait(this.host.passContext, fresh) : undefined

      let reserved = false
      let lateOnly = false
      let budgetExhausted: MissionDocV3 | undefined
      let next = await this.host.store.update(fresh.id, undefined, cur => {
        reserved = false
        if (cur.status !== "running" || isShellPass(cur) || !samePass(cur)) {
          if (cur.autonomy && !recovery && (cur.status !== "running" || !samePass(cur))) {
            throw new MissionStoreError("invalid", "Mission is not running")
          }
          lateOnly = true
          return append(cur)
        }
        cur = withPendingUsage(projectToken, cur)
        if (cur.autonomy?.phase === "budget") {
          budgetExhausted = cur
          throw new MissionStoreError("conflict", "Mission token budget exhausted")
        }
        checkReportCompletion(cur, outcome)
        const reserve = !!wait && cur.revision === fresh.revision && !!cur.goal
        reserved = reserve
        return applyMissionReportPatch(append(cur), reportEntry, target.runID, reserve ? wait : undefined, pendingGoalClear)
      }, recovery ? "retry" : "confirm").catch(error => {
        if (budgetExhausted) this.host.autonomy.terminalDecision(budgetExhausted)
        throw error
      })
      if (lateOnly) {
        this.host.emit(next)
        return { updated: next, parent: undefined }
      }
      if (next.status === "paused" && next.autonomy?.phase === "blocked") blocked = next
      if (next.autonomy && next.status === "paused") {
        next = await this.host.autonomy.pauseWorkers(next)
        if (blocked) blocked = next
      }
      if (reserved && next.goal?.childWait) {
        const waiting = next
        const paused = await pauseForChildren(this.host.passContext, next, this.host.now)
        next = (await this.host.wake.wakeParentLocked(paused)).mission
        if (!ownsParentPublication(waiting, next)) return { updated: next, parent: undefined }
      }
      if (isFinal) {
        this.host.native.cancelPrompts(next.id)
        this.host.armedInThisProcess.delete(next.id)
        if (next.pendingGoalClear) next = await this.host.native.finishGoalClear(next).catch(() => next)
        else if (!recovery) next = await this.host.native.clearGoal(next, undefined, true)
        next = await this.host.native.reconcileAutomations(next)
      }
      this.host.emit(next, fresh)
      const checkingChildren = requested && !!next.autonomy
      if (checkingChildren) {
        // Verification publishes its own link repairs, even if nobody can
        // advance. Return the resulting plan without re-emitting the report.
        const reported = next
        next = await this.host.autonomy.reportWait(reported)
        if (!ownsParentPublication(reported, next)) return { updated: next, parent: undefined }
      }
      const parent = await this.host.updateParentNode(next, ts, {
        status: mapReportToNodeStatus(outcome), ...(next.autoReport ? { summary: reportEntry.summary } : {}),
      }, !!blocked || !!recovery || checkingChildren)
      return { updated: next, parent }
    }, { replay: recovery, duringControl: async () => {
      // Keep the reservation until the queued write can register its effect.
      const pending = this.recordReportUpdate(target, reportEntry, recovery)
      const registered = pending.then(() => undefined, () => undefined)
      deferForTree(projectToken, id, () => registered)
      const { updated } = await pending
      return { updated, parent: undefined }
    } }).finally(async () => {
      // The committed block owns its cascade even if parent publication fails.
      if (!blocked) return
      const cascade = blocked
      const run = () => this.host.pauseAutonomousTree(cascade)
        .catch(error => console.warn("Mission pause cascade failed", error))
      if (!recovery) await run()
      else {
        // A replay still owns the resume reservation. Wait outside it and
        // guard the cascade against a newer pass or a subsequent resume.
        const resume = pendingResume(projectToken, id)
        if (resume) void resume.then(run)
      }
    })
  }

  private async applyReport(
    target: ReportTarget, reportEntry: MissionReportV3,
    recovery?: TreeReplay,
  ): Promise<{ mission: MissionDocV3; report: MissionReportV3; notifiedParent: boolean }> {
    const { nodeKey: taskKey, outcome, sessionID: caller } = reportEntry
    assertAvailable(this.host.store.projectToken, target.id)
    if (taskKey !== undefined) {
      const { updated, reportEntry: recorded, deferred } = await this.recordReportUpdate(target, reportEntry, recovery)
      const task = updated.nodes.find(n => n.key === taskKey)!
      const notifiedParent = !deferred && !recorded.late && !isShellPass(updated) && caller !== updated.sessionID
        && await this.host.native.notifyMission(updated, formatUpwardNotice("Task", task.title, recorded), recovery)
      return { mission: updated, report: recorded, notifiedParent }
    }
    const { updated, parent } = await this.applyMissionReport(target, reportEntry, recovery)
    const isFinal = outcome === "completed" || outcome === "failed"
    if (parent?.autonomy) {
      const delivered = isFinal || outcome === "blocked" || !recovery ? await this.host.wake.checkAutonomousParent(parent) : false
      return { mission: updated, report: reportEntry, notifiedParent: updated.autoReport && delivered }
    }
    const notifiedParent = updated.autoReport && !!parent && !isShellPass(parent)
      && (parent.goal?.childWait
        ? await this.host.wake.wakeParent(parent, recovery).catch(() => false)
        : await this.host.native.notifyMission(parent, formatUpwardNotice("Sub-mission", updated.title, reportEntry), recovery))
    return { mission: updated, report: reportEntry, notifiedParent }
  }
}

function checkReportCompletion(doc: MissionDocV3, outcome: MissionReportV3["outcome"]) {
  if (doc.autonomy && outcome === "completed" && doc.nodes.some(n => !["completed", "cancelled", "failed"].includes(n.status))) {
    throw new MissionStoreError("invalid", "Resolve open tasks and sub-Missions before completing the Mission")
  }
}

function applyMissionReportPatch(
  cur: MissionDocV3,
  reportEntry: MissionReportV3,
  runID: string | undefined,
  wait: NonNullable<MissionDocV3["goal"]>["childWait"] | undefined,
  pendingGoalClear: MissionDocV3["pendingGoalClear"] | false | undefined,
): MissionDocV3 {
  const { createdAt: ts, outcome } = reportEntry
  const isFinal = outcome === "completed" || outcome === "failed"
  // A programmed Mission's launch, completed or failed, returns it to idle for the next launch.
  const nextStatus: MissionStatus = !isFinal ? cur.status : cur.schedules.some(s => s.enabled) ? "idle" : outcome
  return {
    ...cur, status: nextStatus, summary: reportEntry.summary, coordinatorReportID: reportEntry.id,
    ...(cur.autonomy && isFinal ? { autonomy: { ...cur.autonomy, phase: "finished" as const } } : {}),
    ...(cur.autonomy && outcome === "blocked" ? { status: "paused" as const, autonomy: { ...cur.autonomy, phase: "blocked" as const } } : {}),
    ...(isFinal ? { reportedRunID: runID } : {}),
    ...(wait && cur.goal ? { goal: { ...cur.goal, childWait: wait, childResult: undefined } } : {}),
    ...(isFinal && (cur.goal?.childWait || cur.goal?.childResult) ? { goal: { ...cur.goal, childWait: undefined, childResult: undefined } } : {}),
    ...(pendingGoalClear ? { pendingGoalClear } : {}),
    runs: isFinal ? cur.runs.map(run =>
      run.id === runID && run.status === "running"
        ? { ...run, status: outcome, endedAt: ts, summary: reportEntry.summary }
        : run,
    ) : cur.runs,
  }
}
