import { isDeepStrictEqual } from "node:util"
import { stripScheduleServerFields } from "./runtime-helpers"
import { MISSION_MAX_RUNS, stableToken, type MissionDocV3, type MissionRunV3, type MissionScheduleV3 } from "./schema"

export interface ConvertedCalendar {
  paused: boolean
  delayed: boolean
  history: readonly MissionRunV3[]
  repairedAt?: number
}

/** Reconstruct the original conversion's launch fields. Only an untouched copy may change state or rules. */
function intactCalendar(current: MissionDocV3, fresh: MissionDocV3, migratedAt: number, original: ConvertedCalendar) {
  const { paused, delayed, history, repairedAt } = original
  const partial = repairedAt !== undefined && current.revision === fresh.revision + 1
    && current.updatedAt <= repairedAt && current.launches === fresh.launches && isDeepStrictEqual(current.runs, fresh.runs)
  if (!partial && (current.revision !== fresh.revision || current.updatedAt > migratedAt)) return
  if (current.sessionID !== fresh.sessionID || current.migrationCalendarDirectory
    || (current.launchLimit !== undefined && current.launchLimit !== fresh.launchLimit)
    || (current.launchEndsAt !== undefined && current.launchEndsAt !== fresh.launchEndsAt)
    || (current.launches !== undefined && current.launches !== fresh.launches)) return
  const status = paused ? "paused" : delayed || fresh.status === "running" ? "running" : "idle"
  const schedules = delayed ? [] : fresh.schedules.map(s => ({ ...s, enabled: !paused }))
  const receipts = status !== "running" ? history : delayed ? [...history, {
    id: `run_${stableToken(`${current.id}\0active`, 16)}`, trigger: "manual", status: "running", startedAt: current.updatedAt,
  }] : fresh.runs
  if (current.status !== status || !isDeepStrictEqual(current.schedules, schedules)
    || (!partial && !isDeepStrictEqual(current.runs, receipts.slice(-MISSION_MAX_RUNS)))) return

  const { launchLimit, launchEndsAt, launches, migrationCalendarDirectory } = fresh
  if (current.status === fresh.status && !migrationCalendarDirectory && current.launches === launches
    && current.launchLimit === launchLimit && current.launchEndsAt === launchEndsAt
    && isDeepStrictEqual(current.schedules, fresh.schedules) && isDeepStrictEqual(current.runs, fresh.runs)) return
  return {
    status: fresh.status, schedules: fresh.schedules, runs: fresh.runs,
    launchLimit, launchEndsAt, launches, migrationCalendarDirectory,
  }
}

function sameReceipt(old: MissionRunV3, saved: MissionRunV3 | undefined, migratedAt: number) {
  if (!saved || old.status !== "running" || saved.status === "running") return isDeepStrictEqual(old, saved)
  // A v3 settlement updates only the outcome, end time and summary of the admitted pass.
  const { status, endedAt, summary: _, ...identity } = saved
  return status !== "skipped" && endedAt !== undefined && endedAt >= Math.max(migratedAt, old.startedAt)
    && isDeepStrictEqual(old, { ...identity, status: "running" })
}

/** Match retained receipts before inserting a known omission or counting subsequent v3 launches. */
export function repairLaunches(current: MissionDocV3, fresh: MissionDocV3, migratedAt: number, separateSlot: boolean,
  calendar?: ConvertedCalendar) {
  if (current.id !== fresh.id || current.projectID !== fresh.projectID || current.projectCanonical !== fresh.projectCanonical) return
  if (calendar) {
    const restored = intactCalendar(current, fresh, migratedAt, calendar)
    if (restored) return restored
  }
  const last = fresh.runs.at(-1)
  const active = last?.status === "running" && current.status === fresh.status && current.sessionID === fresh.sessionID
    && current.runs.length === fresh.runs.length - 1 && sameRules(current, fresh)
  const missing = last && (separateSlot || active) && !current.runs.some(r => r.id === last.id)
  const original = missing ? fresh.runs.slice(0, -1) : fresh.runs
  const offset = original.length ? original.findIndex(run => run.id === current.runs[0]?.id) : 0
  if (offset < 0 || (offset > 0 && current.runs.length !== MISSION_MAX_RUNS)) return
  const overlap = original.slice(offset)
  if (!overlap.every((run, i) => sameReceipt(run, current.runs[i], migratedAt))) return
  const newer = current.runs.slice(overlap.length)
  if (newer.some(run => run.startedAt < migratedAt || fresh.runs.some(old => old.id === run.id))) return
  const limits = missingLimits(current, fresh)
  if (!overlap.length && !missing && (!limits || fresh.launches)) return
  const runs = missing ? [...current.runs.slice(0, overlap.length), last, ...newer] : current.runs
  const launches = current.launches ?? Math.min(Number.MAX_SAFE_INTEGER,
    (fresh.launches ?? 0) + newer.filter(run => run.status !== "skipped").length)
  if (!missing && !limits && current.launches === launches) return
  return { ...limits, launches, runs }
}

function sameRules(current: MissionDocV3, fresh: MissionDocV3) {
  const rule = (s: MissionScheduleV3) => {
    const { enabled: _, ...spec } = stripScheduleServerFields(s)
    return spec
  }
  return isDeepStrictEqual(current.schedules.map(rule), fresh.schedules.map(rule))
}

function missingLimits(current: MissionDocV3, fresh: MissionDocV3) {
  const launchLimit = current.launchLimit === undefined ? fresh.launchLimit : undefined
  const launchEndsAt = current.launchEndsAt === undefined ? fresh.launchEndsAt : undefined
  if ((launchLimit === undefined && launchEndsAt === undefined) || !current.schedules.length || !sameRules(current, fresh)) return
  return { ...(launchLimit !== undefined ? { launchLimit } : {}), ...(launchEndsAt !== undefined ? { launchEndsAt } : {}) }
}
