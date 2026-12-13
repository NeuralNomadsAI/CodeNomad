import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import type { Plugin } from "@opencode/plugin/effect"
import type { MissionNativeBridge } from "./runtime-helpers"
import { withMissionLifecycleLock } from "./runtime-locks"
import { MISSION_SUMMARY_MAX, trimText, type Autonomy, type MissionDocV3, type MissionRunV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

const STALLED_PASS_SUMMARY = "Stopped after five turns without task progress"
const ERROR_PASS_SUMMARY = "Coordinator execution failed"
const DELIVERY_PASS_SUMMARY = "The continuation could not be delivered to the coordinator conversation"
const QUOTA_PASS_SUMMARY = "Provider quota retries exhausted"
const INACTIVITY_PASS_SUMMARY = "Coordinator execution timed out for inactivity"

export function newPass(now: number, tokenBudget?: number): Autonomy {
  return { phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: now,
    ...(tokenBudget === undefined ? {} : { tokenBudget }) }
}

/** The latest running run record, even if a completed shell schedule appended after it. */
export function activeRun(doc: MissionDocV3): MissionRunV3 | undefined {
  for (let i = doc.runs.length - 1; i >= 0; i--) {
    if (doc.runs[i]!.status === "running") return doc.runs[i]
  }
  return undefined
}

/** A running scheduled pass, by its record, even when its last schedule was disabled meanwhile. */
export function isScheduledPass(mission: MissionDocV3): boolean {
  const run = activeRun(mission)
  return mission.schedules.some(s => s.enabled) || run?.trigger === "schedule"
}

// Neither a new timestamp nor a differently worded progress message proves progress.
function progress(doc: MissionDocV3) {
  const resolved = doc.nodes.filter(n => n.status === "completed").length
  const started = doc.nodes.filter(n => n.status === "running" || n.status === "completed").length
  return { resolved, started }
}

export function hasFutureLaunch(child: MissionDocV3) {
  return child.schedules.some(s => s.enabled && s.automationID && s.kind !== "shell" &&
    (s.trigger.type !== "at" || s.lastTickAt === undefined))
}

function canAdvance(child: MissionDocV3, status: string) {
  if (!["pending", "ready", "running"].includes(status)) return false
  if (child.status === "idle") return hasFutureLaunch(child)
  return child.status === "running" && (child.autonomy !== undefined || child.goal?.status === "active")
}

export class MissionBudgetExhausted extends Error {}

export class MissionAutonomy {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>()
  private readonly owners = new Map<string, string>()
  private readonly accounts = new Map<string, Map<string, string | undefined>>()

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly native: MissionNativeBridge,
    private readonly now: () => number,
    private readonly emit: (doc: MissionDocV3) => void,
    private readonly pauseTree: (id: string) => Promise<unknown>,
    private readonly syncParent: (child: MissionDocV3) => Promise<void>,
    private readonly signal?: AbortSignal,
  ) {
    signal?.addEventListener("abort", () => {
      for (const timer of this.timers.values()) clearTimeout(timer)
      this.timers.clear()
      this.owners.clear()
      this.accounts.clear()
    }, { once: true })
  }

  // The context hook already resolved native descendants and the Mission tree.
  bindUsage(sid: string, owner: MissionDocV3, docs: readonly MissionDocV3[]) {
    const accounts = new Map<string, string | undefined>()
    let node: MissionDocV3 | undefined = owner
    const visited = new Set<string>()
    while (node && !visited.has(node.id)) {
      visited.add(node.id)
      if (node.autonomy?.phase === "budget") throw new MissionBudgetExhausted("Mission token budget exhausted")
      if (node.autonomy && node.status === "running") accounts.set(node.id, activeRun(node)?.id)
      const parent: string | null = node.parentID
      node = parent ? docs.find(d => d.id === parent) : undefined
    }
    if (accounts.size) this.accounts.set(sid, accounts)
    else this.accounts.delete(sid)
  }

  track(doc: MissionDocV3) {
    if (!doc.autonomy || !doc.sessionID) return
    if (doc.status === "running") this.owners.set(doc.sessionID, doc.id)
    else this.owners.delete(doc.sessionID)
    if (doc.status !== "running" || doc.autonomy.phase !== "quota") this.cancel(doc.id)
  }

  private cancel(id: string) {
    clearTimeout(this.timers.get(id))
    this.timers.delete(id)
  }

  private async save(doc: MissionDocV3, autonomy: Autonomy, status = doc.status) {
    const runID = activeRun(doc)?.id
    let updated = await this.store.update(doc.id, undefined, cur => {
      if (cur.status !== doc.status || cur.sessionID !== doc.sessionID || activeRun(cur)?.id !== runID) {
        throw new Error("Mission pass changed")
      }
      return { ...cur, status, autonomy }
    })
    if (status === "paused") updated = await this.pauseWorkers(updated)
    this.emit(updated)
    if (status === "paused" && updated.nodes.some(n => n.kind === "mission")) {
      // The caller holds this Mission's lock. Descendant controls may call back into it.
      void this.pauseTree(updated.id).catch(error => console.warn("Mission pause cascade failed", error))
    }
    if (updated.parentID && status === "paused") await this.syncParent(updated)
    return updated
  }

  async pauseWorkers(doc: MissionDocV3) {
    const updated = await this.native.syncAutomations(doc)
    for (const n of updated.nodes) {
      if (n.kind === "task" && n.status === "running" && n.sessionID) await this.native.interruptSession(n.sessionID)
    }
    return updated
  }

  private async suspend(doc: MissionDocV3, phase: Autonomy["phase"]) {
    const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy!
    return this.save(doc, { ...state, phase, since: this.now() }, "paused")
  }

  private async closeFailedPass(doc: MissionDocV3, phase: Autonomy["phase"], summary: string) {
    const ts = this.now()
    const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy!
    const endSummary = trimText(summary, MISSION_SUMMARY_MAX)
    const runID = activeRun(doc)?.id
    let runningTaskSessions: string[] = []
    let updated = await this.store.update(doc.id, undefined, cur => {
      if (cur.status !== doc.status || cur.sessionID !== doc.sessionID || activeRun(cur)?.id !== runID) {
        throw new Error("Mission pass changed")
      }
      runningTaskSessions = cur.nodes
        .filter(n => n.kind === "task" && n.status === "running" && n.sessionID)
        .map(n => n.sessionID!)
      return {
        ...cur,
        status: cur.schedules.some(s => s.enabled) ? "idle" as const : "failed" as const,
        autonomy: { ...state, phase, since: ts },
        nodes: cur.nodes.map(n => (n.kind === "task" && n.status === "running" ? { ...n, status: "cancelled" as const, updatedAt: ts } : n)),
        runs: cur.runs.map(r =>
          r.status === "running" && (runID === undefined || r.id === runID)
            ? { ...r, status: "failed" as const, endedAt: ts, ...(endSummary ? { summary: endSummary } : {}) }
            : r,
        ),
      }
    })
    updated = await this.native.syncAutomations(updated)
    for (const sid of runningTaskSessions) await this.native.interruptSession(sid)
    this.emit(updated)
    if (updated.parentID) await this.syncParent({ ...updated, status: "failed" })
    return updated
  }

  private failOrSuspend(doc: MissionDocV3, phase: Autonomy["phase"], summary: string) {
    return isScheduledPass(doc) ? this.closeFailedPass(doc, phase, summary) : this.suspend(doc, phase)
  }

  private async wake(doc: MissionDocV3, text: string, options: { countTurn?: boolean; onSent?: () => void } = {}) {
    if (!doc.sessionID || this.signal?.aborted || doc.status !== "running") return
    const live = await this.native.readGoal(doc.sessionID)
    if (this.signal?.aborted) return
    if (live === "unavailable" || live?.status === "active") return this.suspend(doc, "blocked")
    const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy!
    const nextTurn = options.countTurn === false ? state.turns : state.turns + 1
    await this.native.applyExecution(doc.sessionID, doc.profiles?.coordinator)
    if (this.signal?.aborted) return
    const ts = this.now()
    const sent = await this.native.runSafe(this.ctx.session.synthetic({
      sessionID: Session.ID.make(doc.sessionID), text,
      metadata: { missionID: doc.id, runID: activeRun(doc)?.id, turn: nextTurn },
    }).pipe(Effect.as(true)), false)
    if (!sent) return this.signal?.aborted ? undefined : this.failOrSuspend(doc, "error", DELIVERY_PASS_SUMMARY)
    options.onSent?.()
    return this.save(doc, { ...state, phase: "working", since: ts, turns: nextTurn })
  }

  async waitForChildren(doc: MissionDocV3) {
    const state = doc.autonomy!
    if (doc.status !== "running" || state.phase !== "working") return
    const waiting: string[] = []
    if (!doc.nodes.some(n => n.kind === "task" && (n.status === "running" || n.status === "ready"))) {
      for (const n of doc.nodes) {
        if (n.kind !== "mission") continue
        const child = await this.store.get(n.childMissionID)
        if (child && canAdvance(child, n.status) && child.parentID === doc.id && child.sessionID === n.sessionID) {
          waiting.push(child.id)
        }
      }
    }
    if (waiting.length) {
      const saved = await this.save(doc, { ...state, phase: "children", waiting })
      return await this.checkChildren(saved) ?? saved
    }
  }

  // Called under the same lifecycle lock as pause, stop and final reports.
  async idle(doc: MissionDocV3, background = false) {
    const state = doc.autonomy!
    const quotaSettled = state.phase === "quota" && !this.timers.has(doc.id) && (state.retryAt ?? 0) <= this.now()
    if (doc.status !== "running" || (state.phase !== "working" && state.phase !== "children" && !quotaSettled)) return
    // OpenCode's completion notice wakes this session, even across a Location reload.
    if (background) return this.save(doc, { ...state, backgroundAt: this.now() })
    if (state.backgroundAt !== undefined) {
      const { backgroundAt, ...rest } = state
      doc = await this.save(doc, rest)
    }
    if (state.since === 0 && state.pendingPrompt !== undefined) {
      return this.wake(doc, state.pendingPrompt, { countTurn: false })
    }
    if (state.phase === "children") return this.checkChildren(doc)
    if (await this.waitForChildren(doc)) return
    return this.advance(doc)
  }

  private async advance(doc: MissionDocV3, notice?: string) {
    const state = doc.autonomy!
    const { resolved, started } = progress(doc)
    const advanced = !state.progress || resolved > state.progress.resolved || started > state.progress.started
    const stalls = advanced ? 0 : state.stalls + 1
    const current = { ...doc, autonomy: { ...state, stalls, progress: {
      resolved: Math.max(state.progress?.resolved ?? 0, resolved),
      started: Math.max(state.progress?.started ?? 0, started),
    } } }
    if (stalls >= 5) return this.failOrSuspend(current, "stalled", STALLED_PASS_SUMMARY)
    return this.wake(current, notice ?? (stalls >= 2
      ? "No task advanced. Change strategy, record concrete results, or report the blocker with tools.mission.report."
      : "Continue the Mission from its current plan. Record task outcomes and finish with tools.mission.report."))
  }

  async childChanged(parentID: string) {
    await withMissionLifecycleLock(this.store.projectToken, parentID, async () => {
      const doc = await this.store.get(parentID)
      if (doc?.status === "running" && doc.autonomy?.phase === "children") await this.checkChildren(doc)
    })
  }

  private async checkChildren(doc: MissionDocV3): Promise<MissionDocV3 | undefined> {
    if (doc.autonomy!.backgroundAt !== undefined) return
    for (const id of doc.autonomy!.waiting ?? []) {
      const child = await this.store.get(id)
      const node = doc.nodes.find(n => n.kind === "mission" && n.childMissionID === id)
      if (child?.parentID === doc.id && node && canAdvance(child, node.status)) continue
      return this.advance(doc, "Sub-Mission state changed. Read the updated plan and results with tools.mission.read before continuing.")
    }
  }

  private schedule(doc: MissionDocV3, delayMs?: number) {
    this.cancel(doc.id)
    const at = doc.autonomy!.retryAt!
    const runID = activeRun(doc)?.id
    const timer = setTimeout(() => {
      this.timers.delete(doc.id)
      let sent = false
      void withMissionLifecycleLock(this.store.projectToken, doc.id, async () => {
        const latest = await this.store.get(doc.id)
        if (latest?.status === "running" && latest.autonomy?.phase === "quota"
          && latest.autonomy.retryAt === at && activeRun(latest)?.id === runID) {
          await this.wake(latest, "Retry the interrupted Mission step after the provider cooldown.", { onSent: () => { sent = true } })
        }
      }).catch(() => {
        if (!sent && !this.signal?.aborted) this.schedule(doc, 5_000)
      })
    }, delayMs ?? Math.max(0, at - this.now()))
    this.timers.set(doc.id, timer)
  }

  async charge(sid: string, created: number, tokens: number, cost: number) {
    const owner = this.owners.get(sid)
    const accounts = this.accounts.get(sid)
    this.accounts.delete(sid)
    const ids = accounts?.keys() ?? (owner ? [owner] : [])
    const exhausted: string[] = []
    for (const id of ids) {
      await withMissionLifecycleLock(this.store.projectToken, id, async () => {
        const doc = await this.store.get(id)
        const state = doc?.autonomy
        const boundID = accounts?.get(id)
        const run = doc ? (boundID ? doc.runs.find(r => r.id === boundID) : activeRun(doc) ?? doc.runs.at(-1)) : undefined
        if (!doc || !state || created < (run?.startedAt ?? state.since)) return
        if (accounts && boundID !== run?.id) return
        // The reporting tool can finish the pass before its step usage arrives.
        if (doc.status !== "running" && !(accounts && state.phase === "finished" && run?.status !== "stopped")) return
        const total = state.tokens + tokens
        const exceeded = doc.status === "running" && state.tokenBudget !== undefined && total - (state.budgetBase ?? 0) >= state.tokenBudget
        await this.save(doc, { ...state, tokens: total, cost: state.cost + cost, ...(exceeded ? { phase: "budget" as const } : {}) })
        if (exceeded) exhausted.push(id)
      })
    }
    return exhausted
  }

  async event(sid: string, created: number, event: "interrupt" | "inactivity" | "quota" | "error", message?: string) {
    // A different Location can start a draft before this Location sees its first context hook.
    const id = this.owners.get(sid) ?? (await this.store.findOwnerBySessionID(sid))?.mission.id
    if (!id) return
    await withMissionLifecycleLock(this.store.projectToken, id, async () => {
      const doc = await this.store.get(id)
      const state = doc?.autonomy
      if (!doc || !state || state.phase === "budget" || doc.status !== "running" || doc.sessionID !== sid || created < Math.max(state.since, activeRun(doc)?.startedAt ?? 0) || this.signal?.aborted) return
      if (event === "quota" && state.attempts < 3) {
        const retryAt = this.now() + 60_000 * 4 ** state.attempts
        this.schedule(await this.save(doc, { ...state, phase: "quota", attempts: state.attempts + 1, retryAt }))
      } else if (event === "interrupt") {
        await this.suspend(doc, "interrupted")
      } else if (event === "inactivity") {
        await this.failOrSuspend(doc, "interrupted", INACTIVITY_PASS_SUMMARY)
      } else {
        const summary = message?.trim() || (event === "quota" ? QUOTA_PASS_SUMMARY : ERROR_PASS_SUMMARY)
        await this.failOrSuspend(doc, "error", summary)
      }
    })
  }

  async reconcile(doc: MissionDocV3) {
    this.track(doc)
    if (doc.status !== "running" || !doc.sessionID) return
    const state = doc.autonomy!
    const boot = this.now() - process.uptime() * 1000
    if (state.phase === "quota" && state.retryAt) {
      if (state.retryAt <= this.now()) {
        const activity = await this.native.sessionActivity(doc.sessionID)
        if (this.signal?.aborted) return
        if (activity !== "unavailable" && activity.busy && (activity.busyAt ?? Infinity) >= boot) return
      }
      return this.schedule(doc)
    }
    if (state.backgroundAt !== undefined && state.backgroundAt >= boot) return
    if (state.phase === "children") return this.idle(doc)
    if (state.phase !== "working") return
    const activity = await this.native.sessionActivity(doc.sessionID)
    if (this.signal?.aborted) return
    if (activity === "unavailable") return "unavailable"
    if (activity.busy ? (activity.busyAt ?? Infinity) >= boot
      : state.since >= boot && (activity.idleAt ?? 0) <= state.since) return
    await this.idle(doc)
  }
}
