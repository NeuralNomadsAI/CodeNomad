import { executionStart } from "./goal-observation"
import { isLiveMissionStatus, type MissionDocV3 } from "./schema"

const fallbackDelays = [20, 100, 400, 1500]
export type IdleResult = "done" | "pending" | "unavailable"

export interface IdleCheck {
  id: string
  sessionID: string
  goalID?: string
  busyAt: number
  abnormalAt?: number
  matches: (doc: MissionDocV3) => boolean
  current: () => boolean
  renewed: boolean
}

/** experimental.idle precedes time.idle. Keep only the identity of the
 * running pass after bounded fallback reads; the V2 terminal event can arrive at any
 * point in its lifetime, including while another plugin is still working. */
export class IdlePublication {
  private readonly pending = new Map<string, IdleCheck & { wake(): void; cancel(): void }>()

  constructor(private readonly reconcile: (check: IdleCheck) => Promise<IdleResult>, private readonly signal?: AbortSignal) {
    signal?.addEventListener("abort", () => {
      for (const check of this.pending.values()) check.cancel()
      this.pending.clear()
    }, { once: true })
  }

  published(sessionID: string, abnormal: boolean, created: number) {
    const check = this.pending.get(sessionID)
    if (!check) return
    if (abnormal) check.abnormalAt = Math.max(check.abnormalAt ?? 0, created)
    check.wake()
  }

  changed(doc: MissionDocV3) {
    const check = doc.sessionID && this.pending.get(doc.sessionID)
    if (!check) return
    // Historical Missions can share this coordinator. A second live
    // coordinator claim invalidates exclusive ownership even if later removed.
    if (check.id === doc.id ? !check.matches(doc) : isLiveMissionStatus(doc.status)) this.cancel(check.sessionID)
  }

  cancel(sessionID: string, missionID?: string) {
    const check = this.pending.get(sessionID)
    if (!check || (missionID !== undefined && check.id !== missionID)) return
    check.cancel()
    this.pending.delete(sessionID)
  }

  defer(doc: MissionDocV3, goalID: string | undefined, busyAt: number, startedAt: number) {
    const { id, sessionID } = doc
    if (!sessionID || this.signal?.aborted) return
    const runID = doc.runs.at(-1)?.id
    const dispatchedAt = doc.goal?.dispatchedAt
    const boundGoalID = doc.goal?.goalID ?? goalID
    this.cancel(sessionID)
    if (goalID && goalID !== boundGoalID) return
    let attempt = 0
    let timer: ReturnType<typeof setTimeout> | undefined
    let running = false, notified = false
    const current = () => this.pending.get(sessionID) === check
    const run = async () => {
      running = true
      // A hook, publication and failed read can each invalidate a sample
      // once, independently of how many fallback timers remain.
      let hook = false, publication = false, failure = false
      while (current()) {
        notified = false
        const result = await this.reconcile(check).catch(() => "unavailable" as const)
        if (!current()) return
        if (result === "done") return this.cancel(sessionID)
        // Drain events queued by the native read before admitting a new burst.
        await new Promise(resolve => setTimeout(resolve, 0))
        const failed = result === "unavailable"
        if ((!notified || publication) && (!check.renewed || hook) && (!failed || failure)) break
        publication ||= notified
        hook ||= check.renewed
        failure ||= failed
      }
      running = false
      if (current() && attempt < fallbackDelays.length) schedule(fallbackDelays[attempt++]!)
    }
    const schedule = (delay: number) => {
      timer = setTimeout(run, delay)
      timer.unref?.()
    }
    const check = {
      id, sessionID, goalID, busyAt, current, renewed: false,
      // A delayed activation raises the idle threshold checked at settlement.
      // The command, pass and goal identify the execution being confirmed.
      matches: (latest: MissionDocV3) => latest.id === id && latest.status === "running" && latest.sessionID === sessionID
        && latest.runs.at(-1)?.id === runID && latest.goal?.dispatchedAt === dispatchedAt
        && executionStart(latest) >= startedAt && (!latest.goal?.goalID || latest.goal.goalID === boundGoalID),
      wake: () => {
        if (running) { notified = true; return }
        attempt = 0
        clearTimeout(timer)
        schedule(0)
      },
      cancel: () => clearTimeout(timer),
    }
    this.pending.set(sessionID, check)
    schedule(fallbackDelays[attempt++]!)
  }
}
