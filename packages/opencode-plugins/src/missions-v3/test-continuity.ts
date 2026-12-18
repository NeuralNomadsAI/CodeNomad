import { Effect, type Schema } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { projectTokenFor, type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, type MockHarness, type MockHarnessOptions } from "./test-harness"

export const daily: MissionScheduleV3 = {
  id: "sch_daily", name: "Daily", kind: "mission", enabled: true,
  trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
}
export const project = "prj_demo", directory = "/repo/demo", token = projectTokenFor(project, directory)
export const id = "msn_saved", sid = "ses_saved"
export const docKey = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
export const input = { title: "Check", objective: "Check", schedules: [daily] }
export const manual = {
  id: "personal", objective: "My goal", status: "active", rounds: 1, maxRounds: 20, boot: "test", updatedAt: 1,
} as const

export function storage(h: MockHarness) {
  const kv = h.ctx.storage
  return {
    get: (key: string) => Effect.runPromise(kv.get(key)),
    set: (key: string, value: Schema.Json) => Effect.runPromise(kv.set(key, value)),
    remove: (key: string) => Effect.runPromise(kv.remove(key)),
    scan: (options: { prefix: string; after?: string; limit?: number }) => Effect.runPromise(kv.scan(options)),
  }
}

export async function fixture(options: MockHarnessOptions = {}) {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, ...options })
  const store = new MissionStoreV3(storage(h), project, directory)
  const restart = () => new MissionRuntimeV3(h.ctx, store, { now: options.now }).reconcileStartup({ retryDelayMs: 0 })
  const tick = (m: MissionDocV3, scheduleID = daily.id, automationID?: string) =>
    h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID }, m.sessionID!, automationID)
  const finish = (m: MissionDocV3) => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!)
  return { h, store, restart, tick, finish }
}

export function adopt(h: MockHarness, scheduled = false) {
  h.sessions.set(sid, { id: sid, title: "Existing", projectID: project })
  return h.callRpc("create", { ...input, sessionID: sid, start: true, schedules: scheduled ? [daily] : [] })
}
