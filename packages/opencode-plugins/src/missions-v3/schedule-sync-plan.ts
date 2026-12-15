import { isDeepStrictEqual } from "node:util"
import type { Automation } from "@opencode/schema/automation"
import type { Registration } from "./registration-batches"
import {
  countdownRegistration, hasPendingDeferredTick, isActiveRegistration, isConsumedOneShot,
  lastPassOutcome, matchesRule, oneShotDeadline, ownedScheduleID, registrationDeadline,
  registrationOrder, sameGeneration, sameSchedule, schedulesActive,
  type EditWithdrawals, type RegistrationUpdate,
} from "./schedule-rules"
import { stripUndefined, type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { MissionStoreError } from "./store"

export interface VerifiedCountdown {
  old: MissionScheduleV3
  automationID: string
  due: number | undefined
}

export interface PinnedDeadline {
  automationID: string
  oneShotDueAt: number
  trigger: MissionScheduleV3["trigger"]
}

export function collectUnconfirmedCountdowns(
  previous: MissionDocV3,
  next: MissionDocV3,
  live: readonly Automation.Info[],
): VerifiedCountdown[] {
  // Check the whole edit before staging even its first sibling. Absence
  // cannot tell us how much of a previously registered duration remains.
  const countdowns: VerifiedCountdown[] = []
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
  return countdowns
}

export function verifyEditCountdowns(
  previous: MissionDocV3,
  inventory: readonly Automation.Info[],
  countdowns: readonly VerifiedCountdown[],
  deadlines: Map<string, PinnedDeadline>,
): void {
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
}

export function confirmStagedInventory(
  inventory: readonly Automation.Info[],
  staged: ReadonlyMap<string, Automation.Info>,
  schedules: readonly MissionScheduleV3[],
  now: () => number,
): Automation.Info[] {
  // A due one-shot can leave inventory while create is still returning.
  // Keep that receipt so its in-flight native caller can prove ownership.
  const confirmed = [...inventory]
  for (const created of staged.values()) {
    if (confirmed.some(rule => rule.id === created.id)) continue
    const schedule = schedules.find(s => s.automationID === created.id)
    const due = schedule && oneShotDeadline(schedule)
    if (created.trigger.type !== "at" || due === undefined || !(due <= now())) {
      throw new MissionStoreError("conflict", "Mission registration disappeared")
    }
    confirmed.push(created)
  }
  return confirmed
}

export function partitionEditInventory(
  next: MissionDocV3,
  schedules: readonly MissionScheduleV3[],
  confirmed: readonly Automation.Info[],
): { keep: Map<string, Automation.Info>; obsolete: Array<{ id: string; rule: Automation.Info }> } {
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
  return { keep, obsolete }
}

export function pinObsoleteEditDeadlines(
  previous: MissionDocV3,
  sessionID: string,
  confirmed: readonly Automation.Info[],
  obsolete: ReadonlyArray<{ id: string; rule: Automation.Info }>,
  deadlines: Map<string, PinnedDeadline>,
): void {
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
}

export function buildScheduleEditCandidate(params: {
  previous: MissionDocV3
  next: MissionDocV3
  schedules: readonly MissionScheduleV3[]
  keep: ReadonlyMap<string, Automation.Info>
  deadlines: ReadonlyMap<string, PinnedDeadline>
  unchangedDeadline: (rule: MissionScheduleV3) => MissionScheduleV3 | undefined
  now: () => number
}): { candidate: MissionDocV3; elapsed: MissionScheduleV3[] } {
  const { previous, next, schedules, keep, deadlines, unchangedDeadline, now } = params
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
        if (old && (oneShotDeadline(schedule) ?? Infinity) <= now()) {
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
  return { candidate, elapsed }
}

export function collectWithdrawnSchedules(
  mission: MissionDocV3,
  desired: ReadonlyMap<string, MissionScheduleV3>,
  withdrawals: EditWithdrawals | undefined,
  live: readonly Automation.Info[] | undefined,
): Set<string> {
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
  return withdrawn
}

export function applyScheduleSyncPatch(
  cur: MissionDocV3,
  params: {
    sessionID: string
    allowActive: boolean
    desired: ReadonlyMap<string, MissionScheduleV3>
    attempts: ReadonlyMap<string, RegistrationUpdate>
    automationUpdates: ReadonlyMap<string, RegistrationUpdate>
    missed: ReadonlySet<string>
    observed?: { current?: MissionDocV3; inventory: readonly Automation.Info[] }
    moving: (s: MissionScheduleV3, receipt?: Registration) => boolean
    now: () => number
  },
): MissionDocV3 {
  const { sessionID, allowActive, desired, attempts, automationUpdates, missed, observed, moving, now } = params
  if (cur.sessionID !== sessionID || schedulesActive(cur) !== allowActive) return cur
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
    const currentNow = now()
    const remaining = schedules.filter(s => s.enabled && (s.trigger.type !== "at" || (s.lastTickAt === undefined
      && (s.automationID || moving(s) || (oneShotDeadline(s) ?? Infinity) > currentNow))))
    if (expired && !remaining.length) return { ...cur, schedules, status: lastPassOutcome(cur) ?? "failed" }
    if (failed && !remaining.some(s => s.automationID || moving(s))) return { ...cur, schedules, status: "paused" }
  }
  return { ...cur, schedules }
}
