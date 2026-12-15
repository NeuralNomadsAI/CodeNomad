import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import {
  withdrawing, withRegistrationBatch, type Registration, type RegistrationBatch,
} from "./registration-batches"
import { MISSION_TICK_CODE } from "./runtime-format"
import { isPausing, lifecycleBusy, withMissionLifecycleLock, withScheduleActivity } from "./runtime-locks"
import {
  absoluteDueAt, awaitingDeadline, coordinatorLaunches, countdownRegistration, hasDueCaller,
  hasPendingDeferredTick, isActiveRegistration, isConsumedOneShot, lastPassOutcome, matchesDefinition,
  matchesRule, newScheduleGeneration, oneShotDeadline, ownedScheduleID, reactivatedSchedules,
  registrationDeadline, registrationOrder, sameCalendar, sameGeneration, sameSchedule, schedulesActive,
  unconfirmedCountdown, type CalendarPlan, type EditWithdrawal, type EditWithdrawals, type RegistrationUpdate,
} from "./schedule-rules"
import {
  stripUndefined, type MissionDocV3, type MissionScheduleV3,
} from "./schema"
import { MissionStoreError, requireRevision, type MissionStoreV3 } from "./store"

export class MissionScheduleSync {
  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly runSafe: <A>(effect: Effect.Effect<A, unknown>, fallback: A, signal?: AbortSignal) => Promise<A>,
    private readonly removeSessionFn: (sessionID: string) => Promise<void>,
    private readonly signal?: AbortSignal,
  ) {}

  private createAutomation(missionID: string, sessionID: string, schedule: MissionScheduleV3) {
    // A migrated countdown keeps its native instant, including the time spent moving.
    const trigger = schedule.trigger.type === "at" && schedule.oneShotDueAt !== undefined && absoluteDueAt(schedule.trigger) === undefined
      ? { ...schedule.trigger, at: new Date(schedule.oneShotDueAt).toISOString() } : schedule.trigger
    return this.runSafe(
      this.ctx.experimental.automation.create({
        sessionID: Session.ID.make(sessionID),
        directory: this.ctx.location.directory,
        name: schedule.name,
        trigger: trigger as Automation.Trigger,
        action: { type: "code", code: MISSION_TICK_CODE, args: {
          missionID, scheduleID: schedule.id, generation: schedule.generation ?? 0,
        } },
      }),
      undefined,
    )
  }

  /** Deletes the Mission's registered Automations; the caller clears their IDs. */
  async deleteAutomations(mission: MissionDocV3): Promise<void> {
    if (!mission.sessionID) return
    const live = await this.listAutomations(mission.sessionID)
    for (const rule of live ?? []) {
      if (ownedScheduleID(mission, rule) !== undefined) await this.deleteAutomation(rule.id)
    }
  }

  private deleteAutomation(automationID: string) {
    return this.runSafe(
      this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(automationID) }).pipe(Effect.as(true)),
      false,
    )
  }

  async removeOwned(mission: MissionDocV3, id: string, stillObsolete?: (rule: Automation.Info) => Promise<boolean>) {
    if (!mission.sessionID) return false
    for (let attempt = 0; attempt < 2; attempt++) {
      if (await this.deleteAutomation(id)) return true
      // An absent rule confirms a lost reply. Never repeat an unverified effect.
      const live = await this.confirmInventory(mission.sessionID)
      if (!live) return false
      const rule = live.find(r => r.id === id)
      if (!rule) return true
      if (ownedScheduleID(mission, rule) === undefined || (stillObsolete && !await stillObsolete(rule))) return false
    }
    return false
  }

  async retireLateCreation(
    mission: MissionDocV3, schedule: MissionScheduleV3, receipt: Registration, removed: Set<string>,
  ): Promise<Registration> {
    if (!receipt.automationID) {
      const rule = await this.uniqueRegistration(mission, schedule)
      if (!rule) return receipt
      receipt = { automationID: rule.id, oneShotDueAt: registrationDeadline(schedule, rule) }
    }
    const id = receipt.automationID!
    if (!removed.has(id) && await this.removeOwned(mission, id)) removed.add(id)
    return receipt
  }

  /** Pin observed identities, then complete the batch as a peer publishes its receipts. */

  private retireRegistration(missionID: string, scheduleID: string, automationID: string) {
    return withScheduleActivity(this.store.projectToken, missionID, scheduleID, "remove", () => this.deleteAutomation(automationID))
  }


  private listAutomations(sessionID: string) {
    return this.runSafe(this.ctx.experimental.automation.list({ sessionID: Session.ID.make(sessionID) }), undefined)
  }

  private async confirmInventory(sessionID: string) {
    return await this.listAutomations(sessionID) ?? this.listAutomations(sessionID)
  }

  /** Apply a confirmed absence inside the project write. A matching call can
   * arrive between the inventory read and this conditional publication. */
  private retireElapsed(cur: MissionDocV3, missing: readonly MissionScheduleV3[]): MissionDocV3 {
    if (this.signal?.aborted || !schedulesActive(cur) || !missing.length) return cur
    const schedules = cur.schedules.map(s => {
      if (!missing.some(m => m.id === s.id) || hasDueCaller(this.store.projectToken, cur, s, oneShotDeadline(s)!)) return s
      return { ...s, enabled: false, automationID: undefined, lastOutcome: "skipped" as const }
    })
    if (schedules.every((s, i) => s === cur.schedules[i])) return cur
    const hasExecutable = schedules.some(s => s.enabled && !isConsumedOneShot(s)) || !!cur.deferredTicks?.length
    const status = cur.status === "running" || hasExecutable ? cur.status : lastPassOutcome(cur) ?? "failed"
    return { ...cur, status, schedules }
  }

  private async retireMissing(doc: MissionDocV3, missing: readonly MissionScheduleV3[]) {
    let changed = false
    const saved = await this.store.update(doc.id, undefined, cur => {
      if (cur.parentID !== doc.parentID || !sameCalendar(doc, cur)) return cur
      const next = this.retireElapsed(cur, missing)
      changed = next !== cur
      return next
    }, "retry")
    return changed ? saved : undefined
  }

  async retireRejectedTick(doc: MissionDocV3, rule: MissionScheduleV3, due: number) {
    if (!doc.sessionID || !rule.automationID || hasDueCaller(this.store.projectToken, doc, rule, due)) return
    const live = await this.confirmInventory(doc.sessionID)
    if (!live || live.some(row => isActiveRegistration(row)
      && (row.id === rule.automationID || (ownedScheduleID(doc, row) === rule.id && matchesRule(rule, row))))) return
    return this.retireMissing(doc, [rule])
  }

  private launchCheck(child: MissionDocV3) {
    const project = this.store.projectToken
    const { deferred, candidates } = coordinatorLaunches(child, project)
    const pending = (s: MissionScheduleV3) => {
      if (s.trigger.type !== "at") return true
      const due = oneShotDeadline(s)
      return due !== undefined && (due > this.now() || hasDueCaller(project, child, s, due))
    }
    const check = candidates.filter(s => !pending(s))
    const available = !!deferred || check.length < candidates.length
    return { available, check, pending }
  }

  private async inspectLaunches(child: MissionDocV3, plan = this.launchCheck(child)) {
    const { available, check, pending } = plan
    if (!child.sessionID || !check.length) return { remaining: !!child.sessionID && available, elapsed: [] }
    // Unknown and elapsed countdowns can retain a historical ID. Only a
    // matching native action or an in-flight call can still deliver them.
    const live = await this.confirmInventory(child.sessionID)
    if (!live || this.signal?.aborted) return { remaining: true, elapsed: [], uncertain: !available }
    const missing = check.filter(s => !pending(s) && !live.some(row => isActiveRegistration(row)
      && row.id === s.automationID && ownedScheduleID(child, row) === s.id && matchesRule(s, row)))
    return { remaining: available || missing.length < check.length, elapsed: missing.filter(s => !awaitingDeadline(s)) }
  }

  /** The move's revision check fences this observation. Publish withdrawals
   * only after the destination and its ancestors have admitted the move. */
  async planCalendarMove(child: MissionDocV3): Promise<CalendarPlan | undefined> {
    if (child.status !== "idle") return
    const { remaining, elapsed } = await this.inspectLaunches(child)
    return { remaining, settle: (doc: MissionDocV3) => this.retireElapsed(doc, elapsed) }
  }

  async hasFutureLaunch(
    child: MissionDocV3, onChecked?: (doc: MissionDocV3, remaining: boolean) => Promise<void>, locked = false,
    onDeferred?: (done: Promise<unknown>) => void,
  ) {
    if (!child.sessionID) return false
    const project = this.store.projectToken
    const plan = this.launchCheck(child)
    if (!plan.check.length) {
      if (onChecked) await onChecked(child, plan.available)
      return plan.available
    }
    if (plan.available && !onChecked) return true
    if (onDeferred && !locked && (lifecycleBusy(project, child.id) || isPausing(project, child.id))) {
      // The edit can await this parent. Re-enter from the parent after the
      // child lock drains, with fresh revisions and no nested wake.
      onDeferred(setImmediate().then(() => withMissionLifecycleLock(project, child.id, async () => {}, "after-control")))
      return true
    }
    const inspect = async () => {
      const { remaining, elapsed, uncertain } = await this.inspectLaunches(child, plan)
      if (this.signal?.aborted || uncertain) return true
      if (!onChecked) return remaining
      if (!elapsed.length) {
        // A missing historical ID still fences a new countdown. Settle
        // only its parent link, keeping the original receipt intact.
        await onChecked(child, remaining)
        return remaining
      }
      const retired = await this.retireMissing(child, elapsed)
      if (!retired) return true
      const future = remaining || retired.schedules.some(s => s.enabled && elapsed.some(old => old.id === s.id))
      await onChecked(retired, future)
      return future
    }
    if (!onChecked || locked) return inspect()
    return withMissionLifecycleLock(project, child.id, async () => {
      const latest = await this.store.get(child.id, true)
      if (latest?.revision !== child.revision || latest.parentID !== child.parentID || !sameCalendar(child, latest)) return true
      return inspect()
    })
  }

  private async uniqueRegistration(mission: MissionDocV3, schedule: MissionScheduleV3, origin?: string) {
    if (!mission.sessionID) return
    const live = await this.confirmInventory(mission.sessionID)
    // A native caller can prove a missing receipt before its generation is
    // stored. Require a unique definition and the actual calling ID.
    const match = origin && !schedule.automationID && schedule.generation === undefined ? matchesDefinition : matchesRule
    const matches = live?.filter(rule => ownedScheduleID(mission, rule) === schedule.id && match(schedule, rule))
    if (matches?.length === 1 && (!origin || matches[0]!.id === origin)) return matches[0]
  }

  /** Before the registration receipt lands, only the owned inventory can identify the caller. */
  async verifyCadence(mission: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<boolean> {
    if (origin && schedule.automationID) return origin === schedule.automationID
    if (!origin && schedule.trigger.type === "at") return true
    if (origin) return !!await this.uniqueRegistration(mission, schedule, origin)
    if (!mission.sessionID) return false
    const live = await this.listAutomations(mission.sessionID)
    if (!live) return false
    const owned = live.filter(rule => ownedScheduleID(mission, rule) === schedule.id)
    if (!owned.length) return !schedule.automationID
    // Tick admission already matched the action's generation. A refused
    // replacement can still be live, but cannot have produced this action.
    const generation = owned.filter(rule => sameGeneration(schedule, rule))
    return generation.length === 1 && matchesRule(schedule, generation[0]!)
  }

  /** A native create can succeed before its registration receipt is saved. Never restart the countdown here. */
  async recoverDeadline(current: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<MissionDocV3> {
    if (!schedule.enabled || schedule.lastTickAt !== undefined || !schedulesActive(current)) return current
    const rule = await this.uniqueRegistration(current, schedule, origin)
    if (!rule) return current
    const oneShotDueAt = registrationDeadline(schedule, rule)
    if (oneShotDueAt === undefined || this.signal?.aborted) return current
    return this.store.update(current.id, undefined, cur => ({
      ...cur,
      schedules: cur.schedules.map(s => s.id === schedule.id ? { ...s, automationID: rule.id, oneShotDueAt } : s),
    }))
  }

  async requireScheduleInventory(mission: MissionDocV3, retry = false): Promise<readonly Automation.Info[]> {
    if (!mission.schedules.some(s => s.enabled)) return []
    const live = mission.sessionID && await (retry ? this.confirmInventory(mission.sessionID) : this.listAutomations(mission.sessionID))
    if (!live) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the resume")
    return live
  }

  /** Confirm native changes before making any revision visible. The final
   * conditional commit reads the latest parent links and concurrent reports. */
  async saveScheduleEdit<T extends { doc: MissionDocV3 }>(
    previous: MissionDocV3, next: MissionDocV3, save: (doc: MissionDocV3, plan?: CalendarPlan) => Promise<T>,
    repaired: (doc: MissionDocV3) => Promise<void>,
  ): Promise<T> {
    // Validate the definition even when suspension skips registration.
    const unchangedDeadline = (rule: MissionScheduleV3) => previous.schedules.find(old =>
      old.id === rule.id && isDeepStrictEqual(old.trigger, rule.trigger) && oneShotDeadline(old) === oneShotDeadline(rule))
    const introduced = next.schedules.filter(rule => rule.trigger.type === "at" && !unchangedDeadline(rule))
    const checkDeadlines = (registered?: ReadonlyMap<string, Automation.Info>) => {
      if (!introduced.length) return
      const now = this.now()
      if (introduced.some(rule => !registered?.has(rule.id) && !((oneShotDeadline(rule) ?? Infinity) > now))) {
        throw new MissionStoreError("invalid", "Mission schedule deadline has passed")
      }
    }
    const { sessionID } = next
    if (!sessionID) {
      checkDeadlines()
      return save(next)
    }
    const staged = new Map<string, Automation.Info>()
    const withdrawals = new Map<string, EditWithdrawal>()
    const deadlines = new Map<string, { automationID: string; oneShotDueAt: number; trigger: MissionScheduleV3["trigger"] }>()
    let published = false
    try {
      const live = await this.listAutomations(sessionID)
      if (!live) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
      checkDeadlines()
      // Check the whole edit before staging even its first sibling. Absence
      // cannot tell us how much of a previously registered duration remains.
      const countdowns = []
      for (const old of previous.schedules) {
        if (!old.enabled || old.trigger.type !== "at" || old.lastTickAt !== undefined || oneShotDeadline(old) !== undefined
          || !next.schedules.some(s => s.id === old.id && isDeepStrictEqual(s.trigger, old.trigger))) continue
        const row = countdownRegistration(previous, old, live)
        if (!row) {
          if (old.automationID) throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
          continue
        }
        countdowns.push({ old, automationID: row.id, due: registrationDeadline(old, row) })
      }
      const schedules = schedulesActive(next) && !schedulesActive(previous)
        ? reactivatedSchedules(next, live) : [...next.schedules]
      for (const [i, rule] of schedules.entries()) {
        if (!schedulesActive(next) || !rule.enabled || isConsumedOneShot(rule)) continue
        if (live.some(a => ownedScheduleID(next, a) === rule.id && isActiveRegistration(a) && matchesRule(rule, a))) continue
        const now = this.now()
        if (rule.trigger.type === "at" && !((oneShotDeadline(rule) ?? Infinity) > now)) {
          const old = unchangedDeadline(rule)
          if (old && (!old.automationID || old.automationID === rule.automationID)) continue
          throw new MissionStoreError("invalid", "Mission schedule deadline has passed")
        }
        const created = await this.createAutomation(next.id, sessionID, rule) ?? await this.uniqueRegistration(next, rule)
        if (!created) throw new MissionStoreError("invalid", "OpenCode refused the Mission schedule")
        staged.set(created.id, created)
        schedules[i] = { ...rule, automationID: created.id, oneShotDueAt: registrationDeadline(rule, created, now) }
      }
      const inventory = await this.listAutomations(sessionID)
      if (!inventory) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
      // Dispatch can remove the original action between samples. A suspension
      // still needs its verified instant, never a sibling's or a replacement's.
      for (const { old, automationID, due } of countdowns) {
        const row = countdownRegistration(previous, old, inventory, automationID)
        if (!row && due !== undefined) {
          deadlines.set(old.id, { automationID, oneShotDueAt: due, trigger: old.trigger })
        } else if (!row || (due !== undefined && registrationDeadline(old, row) !== due)) {
          throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
        }
      }
      // A due one-shot can leave inventory while create is still returning.
      // Keep that receipt so its in-flight native caller can prove ownership.
      const confirmed = [...inventory]
      for (const created of staged.values()) {
        if (confirmed.some(rule => rule.id === created.id)) continue
        const schedule = schedules.find(s => s.automationID === created.id)
        const due = schedule && oneShotDeadline(schedule)
        if (created.trigger.type !== "at" || due === undefined || !(due <= this.now())) {
          throw new MissionStoreError("conflict", "Mission registration disappeared")
        }
        confirmed.push(created)
      }
      // Publish the exact inventory winner with the new definition. A parent
      // can decide whether to wait as soon as the edit becomes visible.
      const keep = new Map<string, Automation.Info>()
      const obsolete: Array<{ id: string; rule: Automation.Info }> = []
      for (const rule of [...confirmed].sort(registrationOrder)) {
        const id = ownedScheduleID(next, rule)
        if (id === undefined) continue
        const wanted = schedules.find(s => s.id === id)
        if (schedulesActive(next) && wanted?.enabled && !isConsumedOneShot(wanted) && isActiveRegistration(rule)
          && !keep.has(id) && matchesRule(wanted, rule)) {
          keep.set(id, rule)
        } else obsolete.push({ id, rule })
      }
      // A dormant rule may have expired during staging. An action already
      // registered on time can instead be delivering its first tick.
      checkDeadlines(keep)
      // Pin the original registration before removing it. An absolute date
      // proves when a rule was due, but not which registration was withdrawn.
      for (const { id, rule } of obsolete) {
        const old = previous.schedules.find(s => s.id === id)
        if (!old?.enabled || old.trigger.type !== "at" || old.lastTickAt !== undefined || previous.sessionID !== sessionID
          || (old.automationID && oneShotDeadline(old) !== undefined)
          || (old.automationID ? old.automationID !== rule.id : !sameGeneration(old, rule))) continue
        const unique = old.automationID || !confirmed.some(other => other.id !== rule.id
          && ownedScheduleID(previous, other) === id && sameGeneration(old, other))
        const due = unique && matchesRule(old, rule) ? oneShotDeadline(old) ?? registrationDeadline(old, rule) : undefined
        if (due === undefined) throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
        deadlines.set(id, { automationID: rule.id, oneShotDueAt: due, trigger: old.trigger })
      }
      const elapsed: MissionScheduleV3[] = []
      const candidate = stripUndefined({ ...next, schedules: schedules.map(schedule => {
        const winner = keep.get(schedule.id)
        if (schedulesActive(next) && schedule.enabled && !winner) {
          if (schedule.trigger.type === "at") {
            if (schedule.lastTickAt !== undefined) {
              return hasPendingDeferredTick(next, schedule) ? schedule : { ...schedule, automationID: undefined }
            }
            // Only a retained action can disappear between reads. Reactivation
            // of a spent deadline has already revoked the former generation.
            const old = unchangedDeadline(schedule)
            if (old && (oneShotDeadline(schedule) ?? Infinity) <= this.now()) {
              if (schedulesActive(previous) && old.enabled && old.generation === schedule.generation) elapsed.push(schedule)
              return schedule
            }
          }
          throw new MissionStoreError("conflict", "Mission registration disappeared")
        }
        const original = deadlines.get(schedule.id)
        let oneShotDueAt = winner && registrationDeadline(schedule, winner)
        if (!winner && schedule.trigger.type === "at") {
          oneShotDueAt = schedule.oneShotDueAt ?? (original && isDeepStrictEqual(original.trigger, schedule.trigger) ? original.oneShotDueAt : undefined)
        }
        return { ...schedule, automationID: winner?.id, oneShotDueAt,
          lastOutcome: winner && schedule.lastTickAt === undefined ? undefined : schedule.lastOutcome }
      }) })
      for (const { id, rule } of obsolete) {
        requireRevision(previous.id, await this.store.get(previous.id, true), previous.revision)
        // A missing acknowledgement can hide a successful withdrawal.
        const withdrawal = { rule, confirmed: false }
        withdrawals.set(rule.id, withdrawal)
        const removed = await withScheduleActivity(this.store.projectToken, next.id, id, "remove",
          () => this.removeOwned(candidate, rule.id))
        if (!removed) throw new MissionStoreError("conflict", `Could not remove schedule ${id}; retry the update`)
        withdrawal.confirmed = true
      }
      const result = await save(candidate, { settle: doc => this.retireElapsed(doc, elapsed) })
      published = true
      return result
    } finally {
      if (!published && (withdrawals.size || staged.size || previous.sessionID !== sessionID)) {
        try {
          const current = await this.store.get(next.id, true).catch(() => undefined)
          if (current) {
            for (const rule of staged.values()) {
              const retained = schedulesActive(current) && current.sessionID === sessionID && current.schedules.some(s =>
                s.enabled && !isConsumedOneShot(s) && s.automationID === rule.id)
              if (!retained) await this.removeOwned(next, rule.id)
            }
            if (withdrawals.size && current.sessionID === sessionID) {
              // Staged cleanup can await a child report. Bind compensation
              // to the withdrawn rule under the lock, not the earlier revision.
              const calendar = deadlines.size ? await this.store.update(current.id, undefined, cur => {
                if (cur.sessionID !== sessionID) throw new MissionStoreError("conflict", "Mission coordinator changed")
                const schedules = cur.schedules.map(s => {
                  const receipt = deadlines.get(s.id)
                  if (!receipt || !withdrawals.has(receipt.automationID)
                    || !previous.schedules.some(old => isDeepStrictEqual(old, s))) return s
                  return { ...s, oneShotDueAt: receipt.oneShotDueAt, automationID: schedulesActive(cur) ? receipt.automationID : s.automationID }
                })
                return { ...cur, schedules }
              }, "retry") : current
              const restored = await this.registerCalendar(calendar, { receiptPolicy: "retry", withdrawals })
              if (restored.revision !== current.revision) await repaired(restored)
            }
            if (current.sessionID !== sessionID && previous.sessionID !== sessionID) {
              await this.store.cleanupUnclaimedSessions([sessionID], id => this.removeSessionFn(id))
            }
          }
        } catch (error) {
          console.warn("Mission schedule edit rollback failed", error)
        }
      }
    }
  }

  async reconcileAutomations(mission: MissionDocV3, previous?: MissionDocV3): Promise<MissionDocV3> {
    if (previous && sameCalendar(previous, mission)) return this.syncAutomations(mission)
    return this.registerCalendar(mission, { previous })
  }

  /** Resume and startup can both prove absence before either creates. Re-read
   * the batch, including lost receipts, without running the creation loop again. */
  private async confirmRegistrations(mission: MissionDocV3, attempts: Map<string, RegistrationUpdate>, batch: RegistrationBatch) {
    const sessionID = mission.sessionID!
    const inventory = await this.confirmInventory(sessionID)
    if (!inventory) return
    const current = await this.store.get(mission.id, true)
    if (batch.transfer) return { current, inventory }
    for (const [id, receipt] of attempts) {
      const original = mission.schedules.find(s => s.id === id)!
      const schedule = receipt.generation === undefined ? original : { ...original, generation: receipt.generation }
      const activeRule = (doc?: MissionDocV3) => {
        if (doc?.sessionID !== sessionID || !schedulesActive(doc)) return
        const saved = doc.schedules.find(s => s.id === id && s.enabled)
        // A compensation publishes its new generation with the winning ID.
        // Until then only the withdrawn receipt may accept that generation.
        if (receipt.generation !== undefined && saved && saved.automationID === original.automationID
          && sameSchedule(original, saved)) return { ...saved, generation: receipt.generation }
        // A peer may publish its ID without the generation. Recover only this
        // batch's generation, proven by the exact registration the peer saved.
        if (!schedule.generation || !saved?.automationID || saved.generation !== undefined) return saved
        const bound = { ...saved, generation: schedule.generation }
        return inventory.some(rule => rule.id === saved.automationID && ownedScheduleID(mission, rule) === id
          && matchesRule(bound, rule)) ? bound : saved
      }
      const saved = activeRule(current)
      // The peer's confirmed deadline can exclude our normalized countdown from
      // the winners. Identify it against the original request, even without a receipt.
      const incompatible = (rule: Automation.Info, target?: MissionScheduleV3) =>
        !target || (target.automationID !== rule.id && !matchesRule(target, rule))
      const obsolete = inventory.filter(rule => ownedScheduleID(mission, rule) === id
        && matchesRule(schedule, rule) && incompatible(rule, saved))
      const own = receipt.automationID ? obsolete.find(rule => rule.id === receipt.automationID)
        : obsolete.length === 1 ? obsolete[0] : undefined
      if (own) {
        const stillObsolete = async (rule: Automation.Info) => {
          const latest = await this.store.get(mission.id, true)
          return !batch.transfer && ownedScheduleID(mission, rule) === id
            && matchesRule(schedule, rule) && incompatible(rule, activeRule(latest))
        }
        if (await stillObsolete(own)) await withScheduleActivity(this.store.projectToken, mission.id, id, "remove",
          () => this.removeOwned(mission, own.id, stillObsolete))
      }
      if (!saved || saved.lastTickAt !== schedule.lastTickAt) {
        attempts.delete(id)
        continue
      }
      // The tick reads its payload from storage. A changed prompt can still use the same native rule.
      const matches = (rule: Automation.Info) => ownedScheduleID(mission, rule) === id && matchesRule(saved, rule)
      const [winner, ...duplicates] = inventory.filter(matches).sort(registrationOrder)
      if (!winner) {
        if (own || !sameSchedule(schedule, saved)) attempts.delete(id)
        continue
      }
      const oneShotDueAt = registrationDeadline(saved, winner) ?? (winner.id === receipt.automationID ? receipt.oneShotDueAt : undefined)
      attempts.set(id, { automationID: winner.id, oneShotDueAt, generation: saved.generation })
      for (const extra of duplicates) {
        if (await this.retireRegistration(mission.id, id, extra.id)) continue
        // A lost delete receipt is not a reason to repeat a native effect.
        const check = (await this.listAutomations(sessionID))?.filter(matches)
        if (check?.some(rule => rule.id === winner.id) && check.some(rule => rule.id === extra.id)) {
          await this.retireRegistration(mission.id, id, extra.id)
        }
      }
    }
    return { current, inventory }
  }

  /** A registration may outlive the write of its ID. Only a successful inventory proves absence. */
  async syncAutomations(
    mission: MissionDocV3, live?: readonly Automation.Info[], receiptPolicy?: "retry",
  ): Promise<MissionDocV3> {
    if (!live && !mission.schedules.length) return mission
    return this.registerCalendar(mission, { live, receiptPolicy })
  }

  private async registerCalendar(
    mission: MissionDocV3, { live, previous, receiptPolicy, withdrawals }: {
      live?: readonly Automation.Info[]
      previous?: MissionDocV3
      receiptPolicy?: "retry"
      withdrawals?: EditWithdrawals
    },
  ): Promise<MissionDocV3> {
    const { sessionID } = mission
    if (!sessionID) return mission
    const result = await withRegistrationBatch(this.store.projectToken, mission, async batch => {
      const inventory = live ?? await (receiptPolicy === "retry" ? this.confirmInventory(sessionID) : this.listAutomations(sessionID))
      const current = requireRevision(mission.id, await this.store.get(mission.id, true))
      if (batch.transfer || !sameCalendar(current, mission)) return current
      if (inventory || withdrawals) return this.syncBatch(batch, current, inventory, previous, receiptPolicy, withdrawals)
      if (!previous) return current
      throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
    })
    if (result.sessionID === sessionID) return result
    // The transfer snapshot predates admission. Read after the batch cleanup has settled.
    return requireRevision(mission.id, await this.store.get(mission.id, true))
  }

  private async syncBatch(
    batch: RegistrationBatch, mission: MissionDocV3, live: readonly Automation.Info[] | undefined,
    previous?: MissionDocV3, receiptPolicy?: "retry", withdrawals?: EditWithdrawals,
  ): Promise<MissionDocV3> {
    if (!mission.sessionID) return mission
    const allowActive = schedulesActive(mission)
    const automationUpdates = new Map<string, RegistrationUpdate>()
    const attempts = new Map<string, RegistrationUpdate>()
    const missed = new Set<string>()

    // Compare the entire owned inventory, including IDs removed by an interrupted edit.
    const desired = new Map(mission.schedules.map(s => [s.id, s]))
    const moving = (s: MissionScheduleV3, receipt?: Registration) => {
      const source = withdrawing(batch, s.id)
      if (!source || !sameSchedule(source.schedule, s)) return false
      // A delete can await this batch. Pass back only an already resolved receipt.
      if (receipt?.automationID === source.automationID) source.fallback ??= receipt.oneShotDueAt
      return true
    }
    const kept = new Map<string, Automation.Info>()
    const pausedDeadlines = new Map<string, number>()
    const obsoleteReceipts = new Set<string>()
    const uncertain = new Set<string>()
    for (let pass = 0; live && pass < 2; pass++) {
      kept.clear()
      uncertain.clear()
      for (const rule of [...live].sort(registrationOrder)) {
        const id = ownedScheduleID(mission, rule)
        if (id === undefined) continue
        const schedule = desired.get(id)
        // An interrupted edit can still point at its previous cadence.
        // A different ID or generation cannot disprove a historical countdown.
        if (schedule?.automationID === rule.id && sameGeneration(schedule, rule) && rule.trigger.type !== "at") {
          obsoleteReceipts.add(rule.id)
        }
        // Failed registration can pause the calendar before its receipt is
        // confirmed. Leave that countdown for Resume to adopt across reloads.
        if (mission.status === "paused" && !mission.pendingStopSessionIDs && !isPausing(this.store.projectToken, mission.id)
          && schedule && unconfirmedCountdown(schedule) && isActiveRegistration(rule) && matchesRule(schedule, rule)) continue
        if (allowActive && schedule?.enabled && !isConsumedOneShot(schedule) && isActiveRegistration(rule)
          && !kept.has(id) && matchesRule(schedule, rule)) {
          kept.set(id, rule)
          continue
        }
        if ((mission.status === "paused" || allowActive) && schedule?.enabled && schedule.trigger.type === "at"
          && schedule.lastTickAt === undefined && oneShotDeadline(schedule) === undefined
          && (!schedule.automationID || schedule.automationID === rule.id) && matchesRule(schedule, rule)) {
          const due = registrationDeadline(schedule, rule)
          if (due === undefined) {
            if (mission.status === "paused") throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
          } else if (!pausedDeadlines.has(id)) pausedDeadlines.set(id, due)
        }
        const current = await this.store.get(mission.id, true)
        if (!current || !sameCalendar(current, mission)) return current ?? mission
        const removed = previous
          ? await withScheduleActivity(this.store.projectToken, mission.id, id, "remove", () => this.removeOwned(mission, rule.id))
          : await this.retireRegistration(mission.id, id, rule.id)
        if (removed) continue
        if (previous) throw new MissionStoreError("conflict", `Could not remove schedule ${id}; retry the update`)
        uncertain.add(id)
      }
      if (!uncertain.size || pass) break
      // A refused removal may have succeeded. Retry only from a fresh inventory.
      const check = await this.listAutomations(mission.sessionID)
      if (!check) break
      live = check
    }

    // A native creation can outlive the write of its ID. Match the withdrawn
    // definition and generation; offline, never disprove a different receipt.
    const withdrawn = new Set<string>()
    for (const { rule, confirmed } of withdrawals?.values() ?? []) {
      const id = ownedScheduleID(mission, rule)
      const schedule = id && desired.get(id)
      if (!schedule || !matchesRule(schedule, rule)) continue
      if (live) {
        if (live.some(row => row.id === rule.id)) continue
      } else if (!confirmed || (schedule.automationID && schedule.automationID !== rule.id)) continue
      withdrawn.add(schedule.id)
    }

    for (const schedule of mission.schedules) {
      if (batch.transfer) return batch.transfer.moved
      if (this.signal?.aborted) return mission
      if (moving(schedule)) continue
      const consumed = isConsumedOneShot(schedule)
      if (consumed && hasPendingDeferredTick(mission, schedule)) continue
      const want = allowActive && schedule.enabled && !consumed
      if (!live && (!want || !withdrawn.has(schedule.id))) continue
      const keep = kept.get(schedule.id)
      // A refused replacement cannot fire for the surviving generation.
      // Only an ambiguous removal within that generation blocks restoration.
      const pendingRemoval = uncertain.has(schedule.id) && live?.some(rule =>
        ownedScheduleID(mission, rule) === schedule.id && sameGeneration(schedule, rule))
      if (!want && pendingRemoval) continue
      if (mission.status === "paused" && unconfirmedCountdown(schedule)) continue
      if (keep || !want || pendingRemoval) {
        const oneShotDueAt = keep ? registrationDeadline(schedule, keep) : schedule.oneShotDueAt ?? pausedDeadlines.get(schedule.id)
        // A missing legacy registration leaves its ID as the only evidence
        // that the duration already started. Preserve it through pause.
        if (!keep && awaitingDeadline(schedule) && oneShotDueAt === undefined) continue
        if (keep?.id !== schedule.automationID || oneShotDueAt !== schedule.oneShotDueAt) {
          automationUpdates.set(schedule.id, { automationID: keep?.id, oneShotDueAt })
        }
        continue
      }
      const recoveredDue = pausedDeadlines.get(schedule.id)
      if (schedule.trigger.type === "at") {
        // A tick moving its coordinator carries its due time without a new registration.
        const due = oneShotDeadline(schedule) ?? recoveredDue
        if (due !== undefined && !(due > this.now())) {
          // A missing one-shot may still be in flight. Only a withdrawal by
          // this failed edit proves we must retire it without inventing a tick.
          if (withdrawn.has(schedule.id) && !hasDueCaller(this.store.projectToken, mission, schedule, due)) {
            missed.add(schedule.id)
            automationUpdates.set(schedule.id, { automationID: undefined })
          } else if (recoveredDue !== undefined) {
            automationUpdates.set(schedule.id, { automationID: schedule.automationID, oneShotDueAt: due })
          }
          continue
        }
        if (awaitingDeadline(schedule) && recoveredDue === undefined && !obsoleteReceipts.has(schedule.automationID!)) continue
      }
      // The old action lost authority on withdrawal, even if restoration
      // fails or its reply is lost. A due caller above keeps its own proof.
      const renewed = withdrawn.has(schedule.id) ? { generation: newScheduleGeneration() } : undefined
      if (!live) {
        attempts.set(schedule.id, { automationID: undefined, ...renewed })
        continue
      }
      const createdAt = schedule.trigger.type === "at" ? this.now() : undefined
      const action = { ...schedule, ...(recoveredDue !== undefined ? { oneShotDueAt: recoveredDue } : {}), ...renewed }
      const creation = this.createAutomation(mission.id, mission.sessionID, action).then(created => ({
        ...renewed, automationID: created?.id, oneShotDueAt: created && registrationDeadline(action, created, createdAt),
      }))
      batch.creations.set(schedule, creation)
      attempts.set(schedule.id, await creation)
    }

    // The move has already observed these registrations. Their absence during
    // cleanup says nothing about whether the original creation succeeded.
    for (const [id, receipt] of attempts) if (moving(desired.get(id)!, receipt)) attempts.delete(id)
    const observed = live && attempts.size && !this.signal?.aborted && !batch.transfer
      ? await this.confirmRegistrations(mission, attempts, batch) : undefined
    if (batch.transfer) return batch.transfer.moved
    if ((!attempts.size && !automationUpdates.size) || this.signal?.aborted) return observed?.current ?? mission
    const store = mission.deferredTicks?.length ? this.store.withReadRetry() : this.store
    return store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== mission.sessionID || schedulesActive(cur) !== allowActive) return cur
      let failed = false
      let expired = false
      const schedules = cur.schedules.map(s => {
        const patch = attempts.get(s.id) ?? automationUpdates.get(s.id)
        if (!patch || moving(s, patch)) return s
        const before = desired.get(s.id)!
        const confirmed = attempts.has(s.id) ? observed?.current?.schedules.find(rule => rule.id === s.id) : undefined
        if (!sameSchedule(confirmed ?? before, s)) return s
        // A concurrent receipt outside the observed inventory supersedes this snapshot.
        if (s.automationID !== before.automationID) {
          const generation = s.generation ?? patch.generation
          if (!observed?.inventory.some(rule => rule.id === s.automationID && ownedScheduleID(cur, rule) === s.id
            && matchesRule({ ...s, generation }, rule))) return s
        }
        if (missed.has(s.id)) {
          if (s.automationID !== before.automationID) return s
          expired = true
          return { ...s, enabled: false, automationID: undefined, lastOutcome: "failed" as const }
        }
        if (attempts.has(s.id) && !patch.automationID) {
          failed = true
          return { ...s, ...patch, oneShotDueAt: patch.oneShotDueAt ?? s.oneShotDueAt, lastOutcome: "failed" as const }
        }
        return { ...s, ...patch, lastOutcome: s.lastTickAt === undefined && patch.automationID ? undefined : s.lastOutcome }
      })
      if (cur.status === "idle" && (expired || failed) && !cur.deferredTicks?.length) {
        // A consumed one-shot keeps its checkpoint, but only an unspent
        // rule (including shell work) can still launch another pass.
        const now = this.now()
        const remaining = schedules.filter(s => s.enabled && (s.trigger.type !== "at" || (s.lastTickAt === undefined
          && (s.automationID || moving(s) || (oneShotDeadline(s) ?? Infinity) > now))))
        if (expired && !remaining.length) return { ...cur, schedules, status: lastPassOutcome(cur) ?? "failed" }
        if (failed && !remaining.some(s => s.automationID || moving(s))) return { ...cur, schedules, status: "paused" }
      }
      return { ...cur, schedules }
    }, receiptPolicy)
  }

}
