import { Automation } from "@opencode/schema/automation"
import { takeRegistrationDeadlines, type Withdrawals } from "./registration-batches"
import { matchesRule, oneShotDeadline, ownedScheduleID, registrationDeadline, sameSchedule } from "./schedule-rules"
import { type MissionScheduleSync } from "./schedule-sync"
import { type MissionDocV3 } from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

export async function moveCoordinatorSession(
  store: MissionStoreV3,
  scheduleSync: MissionScheduleSync,
  mission: MissionDocV3,
  sessionID: string,
  inventory: readonly Automation.Info[],
  withdrawals: Withdrawals,
  caller?: { scheduleID: string; origin?: string },
): Promise<MissionDocV3> {
  const registrations = mission.schedules.map(s => ({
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
  // Refresh after session creation. Further reads can only add the missing
  // identities of the original batch, never a replacement for a pinned ID.
  const retiring = new Set<string>()
  const refresh = async () => {
    for (const rule of capture(await scheduleSync.requireScheduleInventory(mission, !!caller))) {
      if (!initial.has(rule.id) && !registrations.some(r => r.id === rule.id)) throw changed()
      retiring.add(rule.id)
    }
  }
  await refresh()
  const removed = new Set<string>()
  for (;;) {
    try {
      for (const id of retiring) {
        if (removed.has(id)) continue
        check(await store.get(mission.id, true))
        const schedule = mission.schedules[registrations.findIndex(r => r.id === id)]
        if (schedule) withdrawals.set(schedule.id, { schedule, automationID: id })
        if (!await scheduleSync.removeOwned(mission, id)) throw changed()
        removed.add(id)
        if (removed.size === retiring.size && missing()) await refresh()
      }
      const moved = await store.update(mission.id, undefined, cur => {
        check(cur)
        const schedules = cur.schedules.map((s, i) => ({
          ...s, automationID: undefined, oneShotDueAt: registrations[i]!.due ?? s.oneShotDueAt ?? withdrawals.get(s.id)?.fallback,
        }))
        return { ...cur, sessionID, schedules }
      }, "retry")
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
}
