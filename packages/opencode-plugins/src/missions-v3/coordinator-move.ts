import { Automation } from "@opencode/schema/automation"
import { takeRegistrationDeadlines, withRegistrationMove, type Withdrawals } from "./registration-batches"
import {
  matchesRule, oneShotDeadline, ownedScheduleID, registrationDeadline, sameSchedule, type EditWithdrawal,
} from "./schedule-rules"
import { type MissionScheduleSync } from "./schedule-sync"
import { type PinnedDeadline } from "./schedule-sync-plan"
import { type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

interface Registration {
  id?: string
  due?: number
}

function collectMoveDeadlines(
  mission: MissionDocV3,
  registrations: readonly Registration[],
  withdrawnRules: ReadonlyMap<string, EditWithdrawal>,
  moveWithdrawals?: Withdrawals,
): Map<string, PinnedDeadline> {
  const deadlines = new Map<string, PinnedDeadline>()
  mission.schedules.forEach((s, i) => {
    if (!s.enabled || s.trigger.type !== "at" || s.lastTickAt !== undefined) return
    const registration = registrations[i]!
    const automationID = registration.id
    if (!automationID || !withdrawnRules.has(automationID)) return
    const due = registration.due ?? moveWithdrawals?.get(s.id)?.fallback ?? oneShotDeadline(s)
    if (due === undefined) return
    if (oneShotDeadline(s) !== due || !s.automationID) {
      deadlines.set(s.id, { automationID, oneShotDueAt: due, trigger: s.trigger })
    }
  })
  return deadlines
}

function matchesMovedSchedule(old: MissionScheduleV3, cur: MissionScheduleV3, receipt: PinnedDeadline): boolean {
  return sameSchedule(old, cur)
    && cur.oneShotDueAt === old.oneShotDueAt
    && (!cur.automationID || cur.automationID === receipt.automationID)
}

async function rollbackCoordinatorMove(params: {
  store: MissionStoreV3
  scheduleSync: MissionScheduleSync
  mission: MissionDocV3
  sessionID: string
  attemptingWrite: boolean
  registrations: readonly Registration[]
  withdrawnRules: ReadonlyMap<string, EditWithdrawal>
  moveWithdrawals?: Withdrawals
  repaired?: (doc: MissionDocV3) => Promise<void>
}): Promise<void> {
  const {
    store, scheduleSync, mission, sessionID, attemptingWrite, registrations, withdrawnRules, moveWithdrawals, repaired,
  } = params
  let current: MissionDocV3 | undefined
  try {
    current = await store.get(mission.id, true)
  } catch (error) {
    console.warn("Mission coordinator move rollback failed", error)
    return
  }
  if (!current) {
    if (!attemptingWrite && mission.sessionID !== sessionID) {
      try {
        await scheduleSync.cleanupUnclaimedSession(sessionID)
      } catch (error) {
        console.warn("Mission coordinator move rollback failed", error)
      }
    }
    return
  }
  if (current.sessionID === sessionID) return
  if (withdrawnRules.size && mission.sessionID && current.sessionID === mission.sessionID) {
    try {
      const deadlines = collectMoveDeadlines(mission, registrations, withdrawnRules, moveWithdrawals)
      await scheduleSync.restoreWithdrawnSchedules({
        previous: mission,
        current,
        sessionID: mission.sessionID,
        withdrawals: withdrawnRules,
        deadlines,
        repaired,
        matchSchedule: matchesMovedSchedule,
        onlyWithdrawn: true,
      })
    } catch (error) {
      console.warn("Mission coordinator move rollback failed", error)
    }
  }
  if (current.sessionID !== sessionID && mission.sessionID !== sessionID) {
    try {
      await scheduleSync.cleanupUnclaimedSession(sessionID)
    } catch (error) {
      console.warn("Mission coordinator move rollback failed", error)
    }
  }
}

export async function moveCoordinatorSession(
  store: MissionStoreV3,
  scheduleSync: MissionScheduleSync,
  mission: MissionDocV3,
  sessionID: string,
  inventory: readonly Automation.Info[],
  caller?: { scheduleID: string; origin?: string },
  repaired?: (doc: MissionDocV3) => Promise<void>,
): Promise<MissionDocV3> {
  const registrations: Registration[] = mission.schedules.map(s => ({
    id: s.automationID ?? (caller?.scheduleID === s.id ? caller.origin : undefined),
    due: s.oneShotDueAt,
  }))
  const capture = (live: readonly Automation.Info[]) => {
    const owned = live.filter(rule => ownedScheduleID(mission, rule) !== undefined)
    mission.schedules.forEach((s, i) => {
      const registration = registrations[i]!
      const matches = owned.filter(r => ownedScheduleID(mission, r) === s.id && matchesRule(s, r))
      const rule = registration.id ? matches.find(r => r.id === registration.id) : matches.length === 1 ? matches[0] : undefined
      if (!rule) return
      registration.id = rule.id
      registration.due = registrationDeadline(s, rule) ?? registration.due
    })
    return owned
  }
  const initial = new Set(capture(inventory).map(rule => rule.id))
  const changed = () => new MissionStoreError("conflict", "Mission calendar changed")
  const incomplete = new Error("Unverified registration receipt")
  const missing = () => registrations.filter((r, i) => !r.id && mission.schedules[i]!.enabled).length
  const check = (cur?: MissionDocV3) => {
    if (!cur || cur.sessionID !== mission.sessionID || cur.status !== mission.status || cur.parentID !== mission.parentID
      || cur.schedules.length !== mission.schedules.length) throw changed()
    let needsInventory = false
    cur.schedules.forEach((s, i) => {
      const before = mission.schedules[i]!
      if (!sameSchedule(before, s)) throw changed()
      if (s.automationID === before.automationID || s.automationID === registrations[i]!.id) return
      if (!s.enabled || !s.automationID || registrations[i]!.id) throw changed()
      needsInventory = true
    })
    if (needsInventory) throw incomplete
  }
  const withdrawnRules = new Map<string, EditWithdrawal>()
  let moveWithdrawals: Withdrawals | undefined
  let attemptingWrite = false
  let committed = false
  try {
    return await withRegistrationMove(store.projectToken, mission, async withdrawals => {
      moveWithdrawals = withdrawals
      // Refresh after session creation. Further reads can only add the missing
      // identities of the original batch, never a replacement for a pinned ID.
      const retiring = new Map<string, Automation.Info>()
      const refresh = async () => {
        for (const rule of capture(await scheduleSync.requireScheduleInventory(mission, !!caller))) {
          if (!initial.has(rule.id) && !registrations.some(r => r.id === rule.id)) throw changed()
          retiring.set(rule.id, rule)
        }
      }
      await refresh()
      const removed = new Set<string>()
      for (;;) {
        try {
          for (const [id, rule] of retiring) {
            if (removed.has(id)) continue
            check(await store.get(mission.id, true))
            const schedule = mission.schedules[registrations.findIndex(r => r.id === id)]
            if (schedule) withdrawals.set(schedule.id, { schedule, automationID: id })
            // A missing acknowledgement can hide a successful withdrawal.
            const withdrawal: EditWithdrawal = { rule, confirmed: false }
            withdrawnRules.set(id, withdrawal)
            if (!await scheduleSync.removeOwned(mission, id)) throw changed()
            withdrawal.confirmed = true
            removed.add(id)
            if (removed.size === retiring.size && missing()) await refresh()
          }
          const moved = await store.update(mission.id, undefined, cur => {
            check(cur)
            attemptingWrite = true
            const schedules = cur.schedules.map((s, i) => ({
              ...s, automationID: undefined, oneShotDueAt: registrations[i]!.due ?? s.oneShotDueAt ?? withdrawals.get(s.id)?.fallback,
            }))
            return { ...cur, sessionID, schedules }
          }, "retry")
          committed = true
          const deadlines = await takeRegistrationDeadlines(store.projectToken, mission, moved,
            (schedule, receipt) => scheduleSync.retireLateCreation(mission, schedule, receipt, removed),
            schedule => moved.schedules.some(s => s.id === schedule.id && oneShotDeadline(s) === undefined && sameSchedule(s, schedule)))
          if (!deadlines.size) return moved
          return await store.update(mission.id, undefined, cur => {
            if (cur.sessionID !== sessionID) throw changed()
            return { ...cur, schedules: cur.schedules.map((s, i) => {
              const due = deadlines.get(s.id)
              if (due === undefined || s.automationID || s.oneShotDueAt !== undefined) return s
              if (!moved.schedules[i] || !sameSchedule(moved.schedules[i]!, s)) throw changed()
              return { ...s, oneShotDueAt: due }
            }) }
          }, "retry")
        } catch (error) {
          // A receipt can land after the last list. Leave the store lock before
          // verifying it, and retry only if the set of missing identities shrank.
          if (error !== incomplete) throw error
          const pending = missing()
          await refresh()
          if (missing() >= pending) throw changed()
        }
      }
    })
  } catch (error) {
    if (!committed) {
      await rollbackCoordinatorMove({
        store, scheduleSync, mission, sessionID, attemptingWrite, registrations, withdrawnRules, moveWithdrawals, repaired,
      })
    }
    throw error
  }
}
