import type { AutomationInfo, OpenCodeClient } from "@opencode/client"
import { MISSION_CALENDAR_CARRIER, MISSION_CALENDAR_CODE, MISSION_CALENDAR_PERMISSIONS, missionCalendarIDSchema } from "../missions/calendar-run"
import type { MissionCalendarAutomation } from "../missions/calendar-automation"
import { missionLaunchPolicySchema, type MissionLaunchPolicy } from "../missions/launch-policy"
import { MISSION_SCHEDULE_CARRIER_SESSION_PREFIX } from "../missions/mission-schedule-carrier-identity"
import { stableToken } from "../missions/receipt-identity"
import { locationRequestOptions } from "./compatibility/location"

type Client = { experimental: Pick<OpenCodeClient["experimental"], "automation">; session: Pick<OpenCodeClient["session"], "get" | "create"> }
/** What a programmed Mission's last run did, from its Automation's state: its current launch, the conversation every launch uses, and its past launches. */
export type MissionCalendarLast = { outcome: "launched" | "waiting" | "idle" | "unread"; missionID?: string; status?: string; coordinatorSessionID?: string
  history: Array<{ at: number; outcome: string }>; launches: number }
export type MissionCalendarView = {
  id: string; title: string; paused: boolean
  /** The Mission that is the programmed one right now: its current launch, or the one prepared for the first. */
  missionID?: string
  /** The launch criteria as entered. */
  launch?: MissionLaunchPolicy
  /** The Mission each launch creates and the events it waits for, as given at creation. */
  mission: Record<string, unknown>
  rules: Array<{ automationID: string; trigger: AutomationInfo["trigger"]; tz: string; nextDueAt?: number; lastRunAt?: number
    lastOutcome?: string; lastOutput?: string; runCount: number }>
  last?: MissionCalendarLast & { at: number }
}

const TITLE = "Mission calendars"
function sameDirectory(left: string, right: string): boolean {
  const normalize = (value: string) => {
    if (process.platform === "win32") {
      const trimmed = value.replace(/[\\/]+$/, "")
      return (trimmed || value).replace(/\//g, "\\").toLowerCase()
    }
    const trimmed = value.replace(/\/+$/, "")
    return trimmed || value
  }
  return normalize(left) === normalize(right)
}
function last(info: AutomationInfo): MissionCalendarLast | undefined {
  const text = (info.state as { last?: unknown } | null | undefined)?.last
  if (typeof text !== "string") return undefined
  try {
    const value = JSON.parse(text) as Record<string, unknown>, text240 = (item: unknown) => typeof item === "string" && item.length <= 240 ? item : undefined
    if (value.outcome !== "launched" && value.outcome !== "waiting" && value.outcome !== "idle" && value.outcome !== "unread") return undefined
    const history = Array.isArray(value.history) ? value.history.flatMap(item => item && typeof item === "object" && Number.isSafeInteger((item as { at?: unknown }).at)
      && text240((item as { outcome?: unknown }).outcome) ? [{ at: (item as { at: number }).at, outcome: (item as { outcome: string }).outcome }] : []).slice(-20) : []
    const missionID = text240(value.missionID), status = text240(value.status), coordinatorSessionID = text240(value.coordinatorSessionID)
    return { outcome: value.outcome, ...(missionID ? { missionID } : {}), ...(status ? { status } : {}), ...(coordinatorSessionID ? { coordinatorSessionID } : {}), history,
      launches: Number.isSafeInteger(value.launches) && (value.launches as number) >= 0 ? value.launches as number : history.length }
  } catch { return undefined }
}

/** Mission calendars of one Location: the native Automations that run the calendar
 * program in the Location's carrier conversation. The only code that speaks
 * OpenCode's Automation API for them. */
export function missionCalendars(client: Client, location: { directory: string; workspaceID?: string }, projectID: string, signal?: AbortSignal) {
  // The reserved prefix keeps ordinary sends, favourites and permission modes off the carrier.
  const carrier = `${MISSION_SCHEDULE_CARRIER_SESSION_PREFIX}calendar_${stableToken(`${projectID}\0${location.directory}`, 24)}`
  const options = { ...locationRequestOptions(location), signal }
  // OpenCode refuses to list the Automations of a conversation that does not exist: before the first calendar, there is no carrier.
  const own = async () => (await client.experimental.automation.list({ sessionID: carrier, directory: location.directory }, options)
    .catch(error => { if ((error as { _tag?: unknown })?._tag === "SessionNotFoundError") return []; throw error }))
    .filter(info => info.sessionID === carrier && info.action.type === "code" && info.action.code === MISSION_CALENDAR_CODE)
  const calendarOf = (info: AutomationInfo) => {
    const args = info.action.type === "code" ? info.action.args as { calendar?: unknown } | undefined : undefined
    return typeof args?.calendar === "string" ? args.calendar : info.id
  }
  const members = async (calendar: string) => {
    const found = (await own()).filter(info => calendarOf(info) === calendar)
    if (!found.length) throw new MissionCalendarMissing()
    return found
  }
  const ensureCarrier = async () => {
    const existing = await client.session.get({ sessionID: carrier }, options).catch(() => undefined)
    if (existing) {
      if (!existing.metadata?.[MISSION_CALENDAR_CARRIER] || !sameDirectory(existing.location.directory, location.directory)) throw new Error("Mission calendar carrier differs")
      return
    }
    await client.session.create({ id: carrier, title: TITLE, location: { directory: location.directory },
      metadata: { [MISSION_CALENDAR_CARRIER]: { version: 1 } }, permissions: MISSION_CALENDAR_PERMISSIONS.map(rule => ({ ...rule })) }, options)
  }
  return {
    carrier,
    async list(): Promise<MissionCalendarView[]> {
      const groups = new Map<string, AutomationInfo[]>()
      for (const info of await own()) groups.set(calendarOf(info), [...groups.get(calendarOf(info)) ?? [], info])
      return [...groups].map(([id, infos]) => {
        const { calendar: _calendar, launch: entered, prepared, ...mission } = (infos[0]!.action as { args?: Record<string, unknown> }).args ?? {}
        const launch = missionLaunchPolicySchema.safeParse(entered).data
        // The calendar's latest run, whichever rule made it.
        const latest = infos.filter(info => info.lastRunAt !== undefined && last(info)).sort((a, b) => b.lastRunAt! - a.lastRunAt!)[0]
        const missionID = (latest && last(latest)!.missionID) ?? (typeof prepared === "string" ? prepared : undefined)
        return { id, title: infos[0]!.name, paused: infos.every(info => info.status !== "active"), mission,
          ...(missionID ? { missionID } : {}), ...(launch === undefined ? {} : { launch }),
          rules: infos.map(info => ({ automationID: info.id, trigger: info.trigger, tz: info.tz, runCount: info.runCount,
            ...(info.nextDueAt === undefined ? {} : { nextDueAt: info.nextDueAt }), ...(info.lastRunAt === undefined ? {} : { lastRunAt: info.lastRunAt }),
            ...(info.lastOutcome === undefined ? {} : { lastOutcome: info.lastOutcome }), ...(info.lastOutput ? { lastOutput: info.lastOutput } : {}) })),
          ...(latest ? { last: { ...last(latest)!, at: latest.lastRunAt! } } : {}) }
      }).sort((a, b) => a.title.localeCompare(b.title) || a.id.localeCompare(b.id))
    },
    /** Creates the calendar's Automations, or replaces them: its identity, and so its latest Mission and checkpoints, stay.
     * `paused` creates a new calendar paused. */
    async save(calendar: string, automations: readonly MissionCalendarAutomation[], paused = false): Promise<void> {
      missionCalendarIDSchema.parse(calendar)
      if (!automations.length) throw new Error("Mission calendar needs a rule")
      await ensureCarrier()
      const previous = (await own()).filter(info => calendarOf(info) === calendar), created: string[] = []
      const shouldPause = previous.length ? previous.every(info => info.status !== "active") : paused
      try {
        for (const automation of automations) {
          const id = (await client.experimental.automation.create({ sessionID: carrier, directory: location.directory,
            name: automation.name, trigger: automation.trigger, action: automation.action as never }, options)).id
          created.push(id)
          // A paused calendar stays paused through an edit; pause inside rollback so a pause failure cleans up.
          if (shouldPause) await client.experimental.automation.pause({ automationID: id }, options)
        }
      } catch (error) {
        // Nothing half-made stays: the previous rules were not touched yet.
        const rollbackOptions = { ...locationRequestOptions(location), signal: AbortSignal.timeout(10_000) }
        await Promise.allSettled(created.map(automationID => client.experimental.automation.delete({ automationID }, rollbackOptions)))
        throw error
      }
      let firstDeleteError: unknown
      for (const info of previous) {
        try { await client.experimental.automation.delete({ automationID: info.id }, options) }
        catch (error) { firstDeleteError ??= error }
      }
      if (firstDeleteError !== undefined) throw firstDeleteError
    },
    async pause(calendar: string): Promise<void> {
      for (const info of await members(calendar)) if (info.status === "active") await client.experimental.automation.pause({ automationID: info.id }, options)
    },
    async resume(calendar: string): Promise<void> {
      for (const info of await members(calendar)) if (info.status === "paused") await client.experimental.automation.resume({ automationID: info.id }, options)
    },
    async delete(calendar: string): Promise<void> {
      for (const info of await members(calendar)) await client.experimental.automation.delete({ automationID: info.id }, options)
    },
  }
}

export class MissionCalendarMissing extends Error { constructor() { super("Mission calendar not found") } }
