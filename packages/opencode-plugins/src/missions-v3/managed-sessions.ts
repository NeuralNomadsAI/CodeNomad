import type { Plugin } from "@opencode/plugin/effect"
import { Session } from "@opencode/schema/session"
import { DateTime, Predicate } from "effect"
import type { MissionNativeBridge } from "./runtime-helpers"
import { isTerminalMissionStatus, ownedByProject, stableToken, type MissionDocV3, type MissionTaskNodeV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

interface Target {
  mission: MissionDocV3
  task: MissionTaskNodeV3
  created?: number
  dispatch?: { at: number; directory: string; workspaceID?: string }
  dispatched?: number
}

function derivedID(id: string, missionID: string, taskID: string): boolean {
  const seed = `${missionID}\0task\0${taskID}`
  // Both v2 formats: a full digest, or a descending native timestamp and a task digest.
  return /^ses_[0-9a-f]{26}$/.test(id) && (id === `ses_${stableToken(seed, 26)}` || id.slice(16) === stableToken(seed, 14))
}

function excludeShared(targets: Map<string, Target>, docs: readonly MissionDocV3[]) {
  for (const doc of docs) {
    if (doc.sessionID) targets.delete(doc.sessionID)
    for (const node of doc.nodes) {
      if (!node.sessionID) continue
      const owner = targets.get(node.sessionID)
      if (owner && (owner.mission.id !== doc.id || node.kind !== "task"
        || owner.task.id !== node.id || owner.task.key !== node.key)) targets.delete(node.sessionID)
    }
    for (const report of doc.reports) {
      const owner = targets.get(report.sessionID)
      if (owner && (owner.mission.id !== doc.id || owner.task.key !== report.nodeKey)) targets.delete(report.sessionID)
    }
  }
}

const { isObject: isRecord } = Predicate
const text = (value: unknown): value is string => typeof value === "string" && !!value.trim()
const keyPart = (value: unknown): value is string => typeof value === "string" && /^[A-Za-z0-9_-]{3,100}$/.test(value)

/** Read the complete project journal, including memberships hidden by migration, truncation or deletion. */
async function proveDispatches(ctx: Plugin.Context, native: MissionNativeBridge, store: MissionStoreV3, targets: Map<string, Target>) {
  const prefix = `codenomad-missions/v2/${store.projectToken}/`
  const origins = new Map<string, { at: number; sessionID: string }>()
  const tasks = new Map([...targets.values()].map(t => [`${t.mission.id}\0${t.task.key}`, t]))
  let after: string | undefined
  do {
    const page = await native.run(ctx.storage.scan({ prefix, after, limit: 100 }))
    for (const { key, value: e } of page.entries) {
      if (!isRecord(e) || e.version !== 1 || e.projectID !== store.projectID || !keyPart(e.missionID) || !keyPart(e.id)
        || key !== `${prefix}${e.missionID}/${e.id}` || !text(e.type) || typeof e.createdAt !== "number"
        || !Number.isSafeInteger(e.createdAt) || e.createdAt < 1) return false
      const id = e.missionID
      if (e.type === "mission.created" || e.type === "mission.prepared") {
        if (!isRecord(e.coordinator) || !text(e.coordinator.sessionID) || !isRecord(e.coordinator.location)
          || !text(e.coordinator.location.directory) || e.projectCanonical !== store.projectCanonical) return false
        targets.delete(e.coordinator.sessionID)
        if (e.type === "mission.created") {
          if (origins.has(id)) return false
          origins.set(id, { at: e.createdAt, sessionID: e.coordinator.sessionID })
        }
      }
      if (e.type === "mission.deleted") {
        for (const [sid, target] of targets) if (target.mission.id === id) targets.delete(sid)
      }
      if (e.type === "task.created" || e.type === "mission.revised" || e.type === "mission.updated") {
        const added = e.type === "task.created" ? [e.task] : e.addedTasks ?? []
        if (!Array.isArray(added)) return false
        for (const task of added) {
          if (!isRecord(task) || !text(task.key) || !text(task.id) || !text(task.role)) return false
          const target = tasks.get(`${id}\0${task.key}`)
          if (!target) continue
          if (target.created !== undefined || task.id !== target.task.id || task.role !== target.task.role) return false
          target.created = e.createdAt
        }
      }
      if (e.type === "task.reported") {
        if (!isRecord(e.report) || !text(e.report.sessionId)) return false
        const owner = targets.get(e.report.sessionId)
        if (owner && (owner.mission.id !== id || owner.task.key !== e.report.taskKey)) targets.delete(e.report.sessionId)
      }
      const target = text(e.taskKey) ? tasks.get(`${id}\0${e.taskKey}`) : undefined
      if (e.type === "task.dispatched" && target) {
        if (target.dispatched !== undefined) return false
        target.dispatched = e.createdAt
      }
      if (e.type !== "task.dispatching" && e.type !== "task.native-bound") continue
      const actor = e.actor
      if (!isRecord(actor) || !text(actor.sessionID)) return false
      if (targets.get(actor.sessionID) !== target) targets.delete(actor.sessionID)
      if (!target) continue
      const location = actor.location
      if (target.dispatch || e.type !== "task.dispatching" || actor.managed !== true || actor.sessionID !== target.task.sessionID
        || !text(e.admissionID) || (e.delivery !== "queue" && e.delivery !== "steer")
        || !isRecord(location) || !text(location.directory) || (location.workspaceID !== undefined && !text(location.workspaceID))) {
        targets.delete(target.task.sessionID!)
        continue
      }
      target.dispatch = { at: e.createdAt, directory: location.directory, workspaceID: location.workspaceID }
    }
    if (page.next !== undefined && (!text(page.next) || page.next === after)) return false
    after = page.next
  } while (after)
  for (const [sid, t] of targets) {
    const origin = origins.get(t.mission.id)
    if (!origin || origin.sessionID !== t.mission.sessionID || !t.dispatch || t.created === undefined || t.dispatched === undefined
      || origin.at >= t.created || t.created >= t.dispatch.at || t.dispatch.at >= t.dispatched) targets.delete(sid)
  }
  return true
}

async function removeOwnedRoot(ctx: Plugin.Context, native: MissionNativeBridge, sid: string, target: Target) {
  const { mission, task, dispatch } = target
  if (!dispatch) return
  const sessionID = Session.ID.make(sid)
  const matches = async () => {
    const info = await native.run(ctx.session.get({ sessionID }))
    const marker = info.metadata?.["codenomad.mission"]
    return info.id === sid && info.parentID === undefined && info.fork === undefined && info.projectID === mission.projectID
      && info.location.directory === dispatch.directory && info.location.workspaceID === dispatch.workspaceID
      && ownedByProject(info.projectID, dispatch.directory, mission.projectID, mission.projectCanonical)
      && isRecord(marker) && marker.version === 1 && marker.kind === "actor" && marker.missionID === mission.id && marker.role === task.role
      && (info.time.busy === undefined || (info.time.idle !== undefined && DateTime.toEpochMillis(info.time.idle) >= DateTime.toEpochMillis(info.time.busy)))
  }
  if (!await matches()) return
  const rules = await native.run(ctx.experimental.automation.list({ sessionID }))
  if (!Array.isArray(rules) || rules.length) return
  // Native removal is recursive. Even an archived child or an incomplete inventory vetoes it.
  for (const archived of [false, true]) {
    const page = await native.run(ctx.session.list({ parentID: sessionID, archived, limit: 1 }))
    if (!Array.isArray(page.data) || page.data.length || page.cursor?.next !== undefined || page.cursor?.previous !== undefined) return
  }
  if (await matches()) await native.removeSession(sid)
}

export async function cleanupManagedSessions(
  ctx: Plugin.Context, native: MissionNativeBridge, store: MissionStoreV3,
  removed: readonly MissionDocV3[], before: readonly MissionDocV3[],
) {
  const targets = new Map<string, Target>()
  for (const mission of removed) {
    if (!isTerminalMissionStatus(mission.status) || mission.schedules.length || mission.runs.some(r => r.trigger === "schedule")
      || mission.projectID !== store.projectID || mission.projectCanonical !== store.projectCanonical) continue
    for (const task of mission.nodes) {
      const binding = mission.workerOrder?.[task.id]
      if (typeof binding === "object" && (!("history" in binding) || binding.tied)) continue
      if (task.kind === "task" && task.sessionID && task.status !== "running" && derivedID(task.sessionID, mission.id, task.id)) {
        targets.set(task.sessionID, { mission, task })
      }
    }
  }
  excludeShared(targets, before)
  excludeShared(targets, removed)
  if (!targets.size || !await proveDispatches(ctx, native, store, targets)) return
  if (!targets.size) return
  await store.cleanupUnclaimedSessions(targets.keys(), sid => removeOwnedRoot(ctx, native, sid, targets.get(sid)!).catch(() => undefined))
}
