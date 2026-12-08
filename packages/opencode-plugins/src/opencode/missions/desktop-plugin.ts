import { existsSync } from "node:fs"
import { isAbsolute, join } from "node:path"
import type { Plugin } from "@opencode/plugin"
import type { MissionInputTransport, NativeMissionSession } from "../../missions/control-types"
import { followPresence } from "../desktop-plugin-presence"
import { setupMissionsBusiness, setupMissionsPlugin, type MissionBusinessRoute } from "../missions-plugin"
import { readMissionConfigurations, resolveMissionProfileDefaults, sendMissionInput } from "../automation-plugin"
import { isCleanupReason } from "../../missions/cleanup-projection"
import { MissionJournal } from "../../missions/journal"
import { MissionJournalIndex } from "../../missions/journal-index"
import { hintsShowWork, retainMissionWork } from "./lifetime"
import type { NativeHumanAnswerGate } from "../../missions/human-answer"
import type { MissionDocumentAccess } from "../../missions/mission-document-one-time"
import type { MissionControl } from "../../missions/control"
import type { NativeJournalRange } from "./native-journal-range"
import type { NativeCoordinatorGoalRuntime } from "./native-coordinator-goal"
import { registerMissionCalendarTool } from "./mission-calendar-tool"
import { missionActorResumeInput } from "../../missions/native-actor-lifecycle"
import { missionIsRunning } from "../../missions/lifecycle-model"
import { stableToken } from "../../missions/receipt-identity"

const fixtureClock = Symbol.for("codenomad.missions.fixture-journal-clock")
const fixtureHost = globalThis as typeof globalThis & { [fixtureClock]?: number }

function fixtureIndexClock(directory: string): (() => number) | undefined {
  // Only the harness's marked private root can supply a clock for index ageing.
  if (process.env.OPENCODE_TEST_HOME !== directory || !isAbsolute(directory)
    || !existsSync(join(directory, ".codenomad-fixture-root"))) return undefined
  return () => fixtureHost[fixtureClock] ?? Date.now()
}

/** One-time Missions only: the `codenomad-missions/v2` journal. Setup never
 * reads, creates or repairs the retired `authority-v2` namespace. */
export function desktopPlugin(presenceDirectory: string | readonly string[], humanGate?: NativeHumanAnswerGate, documents?: MissionDocumentAccess,
  range?: NativeJournalRange | (() => NativeJournalRange | undefined),
  coordinatorGoal?: NativeCoordinatorGoalRuntime): Plugin.Plugin {
  return {
    id: "codenomad.missions",
    setup: async ctx => {
      // One per activation, never module-global: a reloaded revision may reuse this module.
      const index = new MissionJournalIndex({ now: fixtureIndexClock(ctx.location.directory) })
      const storage = range ? { ...ctx.storage, get range() { return typeof range === "function" ? range() : range } } : ctx.storage
      const journal = new MissionJournal(storage, ctx.location.project.id, ctx.location.project.canonical, undefined, index)
      let ordinary: MissionBusinessRoute | undefined
      let core: MissionControl | undefined
      // Missions registers without a backend during a calendar run, and after an OpenCode restart
      // while a Mission was running. This key outlives the process: an activation reads the
      // journal only for a project whose Missions were registered when the service stopped.
      const registered = `codenomad-missions/registered-v1/${stableToken(`${ctx.location.project.id}\0${ctx.location.project.canonical}`, 24)}`
      let runs = 0, marked = await ctx.storage.get(registered).then(value => value !== undefined, () => false)
      let markChain = Promise.resolve()
      const mark = (next: boolean) => {
        markChain = markChain.then(async () => {
          const effective = next || runs > 0
          if (marked === effective) return
          try {
            if (effective) await ctx.storage.set(registered, true)
            else await ctx.storage.remove(registered)
            marked = effective
          } catch {
            // Keep prior `marked` state so a subsequent call retries the write.
          }
        })
        return markChain
      }
      // Prepared and paused Missions wait for a person: only a running one resumes by itself.
      // A transient snapshot failure keeps the marker rather than permanently disabling restart re-registration.
      let resumable = marked && await journal.snapshot().then(snapshot => snapshot.missions.some(mission => mission.status === "active" && missionIsRunning(mission)), () => true)
      if (!resumable) await mark(false)
      // Without a CodeNomad backend claiming the coordinator, the plugin sends through its own session API.
      const start: NonNullable<MissionInputTransport["lifecycle"]> = async (coordinatorID, input) => {
        const mission = (await core?.mission(input.missionID))?.mission, operation = mission?.control
        if (!mission || mission.coordinatorSessionId !== coordinatorID || operation?.id !== input.operationID || operation.action !== "start"
          || !operation.pending.includes(input.sessionID)) throw new Error("Mission controls unavailable")
        const route = missionActorResumeInput(mission.id, operation.id, input.sessionID, coordinatorID)
        const admission = await ctx.session.synthetic({ ...route, ...(input.startText === undefined ? {} : { text: input.startText }) })
        return { nativeAcknowledgement: { missionID: mission.id, operationID: operation.id, sessionID: input.sessionID,
          action: "start", disposition: "start-admitted", admission } }
      }
      const disposeBusiness = await setupMissionsBusiness(ctx, async sessionID => ordinary && { ...ordinary, readSessionID: sessionID },
        (sessionID, input) => sendMissionInput(sessionID, "schedule", input),
          (sessionID, input) => sendMissionInput(sessionID, "project-read", input),
           (sessionID, input) => sendMissionInput(sessionID, "project-control", input),
           (sessionID, input) => sendMissionInput(sessionID, "settings", input))
      let presence: Awaited<ReturnType<typeof followPresence>>
      try { presence = await followPresence(presenceDirectory, async () => {
        try {
          const dispose = await setupMissionsPlugin({ ...ctx, storage }, {
          prompt: (coordinatorID, input) => sendMissionInput(coordinatorID, "prompt", input, () => ctx.session.prompt(input)),
          // Recovery needs the backend's fresh native observations: it is never sent without one.
          synthetic: (coordinatorID, input) => sendMissionInput(coordinatorID, "synthetic", input,
            (input.metadata["codenomad.mission"] as { kind?: unknown } | undefined)?.kind === "recovery" ? undefined : () => ctx.session.synthetic(input)),
          lifecycle: (coordinatorID, input) => sendMissionInput(coordinatorID, "lifecycle", input, () => start(coordinatorID, input)),
           prepare: (coordinatorID, input) => sendMissionInput(coordinatorID, "prepare", input),
           schedule: (sessionID, input) => sendMissionInput(sessionID, "schedule", input),
           verifyProjectControl: proof => sendMissionInput(proof.principal.sessionID, "project-control-verify", proof),
           requestProjectUpdate: proof => sendMissionInput(proof.principal.sessionID, "project-update", proof),
          resolveCreationDefaults: resolveMissionProfileDefaults,
          readConfigurations: readMissionConfigurations,
          observeTask: (coordinatorID, input) => sendMissionInput(coordinatorID, "task-sessions", input),
          interruptTask: (coordinatorID, input) => sendMissionInput(coordinatorID, "interrupt", input),
          cleanup: async (coordinatorID, input) => {
            const result = await sendMissionInput(coordinatorID, "cleanup", input) as { outcome?: unknown; reason?: unknown }
            if (result?.outcome !== "removed" && result?.outcome !== "retained") throw new Error("Invalid mission cleanup acknowledgement")
            return { outcome: result.outcome, ...(isCleanupReason(result.reason) ? { reason: result.reason } : {}) }
          },
          }, { configure: async control => {
            const selected: MissionBusinessRoute = { control, readSessionID: "", current: () => {
              if (ordinary !== selected) throw new Error("CodeNomad Missions is no longer available")
            }, beforeTool: async () => {} }
            ordinary = selected
            core = control
          }, beforeTool: async () => {}, beforeJournalWrite: async () => {} },
          (coordinatorID, input) => sendMissionInput(coordinatorID, "create-root", input, async () => undefined) as Promise<NativeMissionSession | undefined>,
          humanGate, false, index, documents, coordinatorGoal)
          resumable = false
          await mark(true)
          void coordinatorGoal?.reconcileProject(true).catch(() => undefined)
          return async () => { ordinary = core = undefined; await dispose() }
        } catch (error) { ordinary = core = undefined; throw error }
      }, console.error, async () => {
        const retained = runs > 0 || await retainMissionWork(() => journal.snapshot(), () => journal.readHints(hintsShowWork)) || runs > 0
        if (!retained) await mark(false)
        return retained
      }, undefined, () => runs > 0 || resumable) }
      catch (error) { await disposeBusiness(); index.dispose(); throw error }
      // A calendar run registers Missions for each step that needs them, with or without a backend.
      const calendar = await registerMissionCalendarTool(ctx, async work => {
        runs++
        try {
          await presence.reconcile()
          for (let pass = 0; !core && pass < 2; pass++) await presence.reconcile()
          if (!core) throw new Error("mission-calendar-unavailable")
          await mark(true)
          return await work()
        } finally { runs-- }
      }).catch(async error => { await disposeBusiness(); await presence(); index.dispose(); throw error })
      return async () => { ordinary = core = undefined; await calendar.dispose(); await disposeBusiness();
        await presence(); index.dispose() }
    },
  }
}
