import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Goal } from "@opencode/schema/goal"
import { DateTime, Effect, type Schema } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, projectTokenFor, type MissionDocV3, type MissionScheduleV3 } from "./schema"
import { createMockPluginHarness, harnessStore, tickArgs, type MockHarnessOptions } from "./test-harness"

const daily: MissionScheduleV3 = {
  id: "sch_daily", name: "Daily", kind: "mission", enabled: true,
  trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
}

const manualGoal = (updatedAt: number, status: "active" | "paused" = "active"): Goal.State => ({
  id: "personal", objective: "My personal goal", status,
  ...(status === "paused" ? { reason: "Personal reason" } : {}),
  rounds: 1, maxRounds: 20, boot: "test", updatedAt,
})

async function setupRoot(
  kind: "recurring" | "one-shot",
  options: MockHarnessOptions = {},
) {
  let clock = 1_760_000_000_000
  const now = options.now ?? (() => ++clock)
  const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, ...options, now })
  const sid = "ses_root_sched"
  h.sessions.set(sid, { id: sid, title: "Scheduled Root", projectID: "prj_demo" })
  const schedule = kind === "recurring"
    ? daily
    : { ...daily, id: "sch_once", trigger: { type: "at", at: "in 1 minute" } }
  const created: MissionDocV3 = await h.callRpc("create", {
    title: "Scheduled Root", objective: "Check", sessionID: sid,
    start: kind === "recurring", schedules: [schedule],
  })
  let runID = created.runs[0]?.id
  if (kind === "one-shot") {
    const automationID = created.schedules[0]!.automationID!
    const args = tickArgs(h, automationID)
    clock += 60_000
    h.automations.delete(automationID)
    const tick = await h.callTool("codenomad_mission_tick", args, sid, automationID)
    runID = tick.runID
  }
  const store = harnessStore(h, created)
  const mission = (await store.get(created.id))!
  const runtime = new MissionRuntimeV3(h.ctx, store, { now })
  const issued = h.goals.get(sid)!
  return { h, sid, store, runtime, mission, runID: runID!, issued, now }
}

describe("scheduled root clear and deferred idle reconciliation", () => {
  for (const kind of ["recurring", "one-shot"] as const) {
    it(`retains the only idle arriving during readClearGoal on an independent scheduled root (${kind})`, async () => {
      let inject: ((sessionID: string) => Promise<void>) | undefined
      const { h, sid, store, runtime, mission, runID } = await setupRoot(kind, {
        beforeGoalRead: async sessionID => { await inject?.(sessionID) },
      })
      try {
        let injected = false
        inject = async sessionID => {
          if (injected || sessionID !== sid) return
          injected = true
          await runtime.handleSessionIdle(sid, 0)
        }
        h.goals.set(sid, null)
        // Only the reentrant idle hook proves inactivity; time.idle is not published yet.
        assert.equal(h.sessions.get(sid)?.time?.idle, undefined)
        await runtime.handleGoalChanged(sid, null)

        const saved = (await store.get(mission.id))!
        assert.equal(injected, true)
        assert.equal(saved.parentID, null)
        // An enabled one-shot rule stays enabled after its pass (runtime-schedule.ts:200),
        // so the Mission returns to idle while the run itself is completed.
        assert.equal(saved.status, "idle")
        assert.equal(saved.schedules[0]!.enabled, true)
        assert.equal(saved.runs[0]!.id, runID)
        assert.equal(saved.runs[0]!.status, "completed")
        assert.equal(saved.goal?.goalID, undefined)
        assert.equal(h.commands.length, 1)
      } finally { await h.dispose() }
    })
  }

  for (const phase of ["readClearGoal", "confirmClear", "recordClear"] as const) {
    for (const outcome of ["failed", "progress"] as const) {
      it(`honors ${outcome} report arriving during ${phase} on a scheduled root`, async () => {
        let onGoalRead: ((sessionID: string) => Promise<void>) | undefined
        const { h, sid, store, runtime, mission, runID, now } = await setupRoot("recurring", {
          beforeGoalRead: async sessionID => { await onGoalRead?.(sessionID) },
        })
        try {
          let reads = 0
          let injected = false
          const submit = () => h.callTool("mission_report", {
            outcome,
            summary: outcome === "failed" ? "Explicit failure" : "Mid-clear progress",
          }, sid)

          if (phase === "readClearGoal" || phase === "confirmClear") {
            const targetRead = phase === "readClearGoal" ? 1 : 3
            onGoalRead = async sessionID => {
              if (sessionID !== sid) return
              const count = ++reads
              if (phase === "confirmClear" && count === 1) {
                await runtime.handleSessionIdle(sid, 0)
                return
              }
              if (injected || count !== targetRead) return
              injected = true
              await submit()
              if (phase === "readClearGoal") await runtime.handleSessionIdle(sid, 0)
            }
          } else {
            onGoalRead = async sessionID => {
              if (sessionID !== sid || ++reads !== 1) return
              await runtime.handleSessionIdle(sid, 0)
            }
            const withRetry = store.withReadRetry.bind(store)
            store.withReadRetry = (retries?: 1 | 2) => {
              const retried = withRetry(retries)
              const update = retried.update.bind(retried)
              retried.update = async (missionID, expected, mutate, mode, worker) => {
                const updated = await update(missionID, expected, mutate, mode, worker)
                if (!injected && missionID === mission.id && updated.status === "running" && updated.goal && !updated.goal.goalID) {
                  injected = true
                  await submit()
                }
                return updated
              }
              return retried
            }
          }

          h.goals.set(sid, null)
          if (phase !== "readClearGoal") {
            h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
          }
          await runtime.handleGoalChanged(sid, null)

          const saved = (await store.get(mission.id))!
          assert.equal(injected, true)
          assert.equal(saved.status, "idle")
          assert.equal(saved.runs[0]!.id, runID)
          assert.equal(saved.runs[0]!.status, outcome === "failed" ? "failed" : "completed")
          if (outcome === "failed") {
            assert.equal(saved.runs[0]!.summary, "Explicit failure")
            assert.equal(saved.reportedRunID, runID)
          } else {
            assert.equal(saved.reports.some(r => r.summary === "Mid-clear progress"), true)
          }
        } finally { await h.dispose() }
      })
    }
  }

  for (const stage of ["readClearGoal", "idleActivity"] as const) {
    it(`never clears a personal Goal appearing during ${stage} on a scheduled root`, async () => {
      let onGoalRead: ((sessionID: string) => Promise<void>) | undefined
      const { h, sid, store, runtime, mission, issued, now } = await setupRoot("recurring", {
        beforeGoalRead: async sessionID => { await onGoalRead?.(sessionID) },
      })
      try {
        const personal = manualGoal(now())
        let injected = false
        let idleQueued = false
        if (stage === "readClearGoal") {
          onGoalRead = async sessionID => {
            if (injected || sessionID !== sid) return
            injected = true
            h.goals.set(sid, personal)
            await runtime.handleSessionIdle(sid, 0)
          }
        } else {
          onGoalRead = async sessionID => {
            if (idleQueued || sessionID !== sid) return
            idleQueued = true
            await runtime.handleSessionIdle(sid, 0)
          }
          const get = h.ctx.session.get
          Object.assign(h.ctx.session, {
            get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.sync(() => {
              if (!injected && input.sessionID === sid) {
                injected = true
                h.goals.set(sid, personal)
              }
            }))),
          })
        }

        h.goals.set(sid, null)
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        await runtime.handleGoalChanged(sid, null)

        const saved = (await store.get(mission.id))!
        assert.equal(injected, true)
        assert.equal(saved.status, "running")
        assert.equal(saved.runs[0]!.status, "running")
        assert.equal(saved.goal?.goalID, issued.id)
        assert.deepEqual(h.goals.get(sid), personal)
        assert.equal(h.commands.length, 1)
      } finally { await h.dispose() }
    })
  }

  for (const reentry of ["none", "duplicate clear", "idle during recordClear"] as const) {
    it(`does not close a scheduled root on pre-existing time.idle during direct clear (${reentry})`, async () => {
      let onGoalRead: ((sessionID: string) => Promise<void>) | undefined
      const { h, sid, store, runtime, mission, now } = await setupRoot("recurring", {
        beforeGoalRead: async sessionID => { await onGoalRead?.(sessionID) },
      })
      try {
        let reads = 0
        let injected = false
        const get = h.ctx.session.get
        Object.assign(h.ctx.session, {
          get: (input: Parameters<typeof get>[0]) => {
            if (input.sessionID === sid) reads++
            return get(input)
          },
        })
        if (reentry === "duplicate clear") {
          onGoalRead = async sessionID => {
            if (injected || sessionID !== sid) return
            injected = true
            await runtime.handleGoalChanged(sid, null)
          }
        } else if (reentry === "idle during recordClear") {
          const withRetry = store.withReadRetry.bind(store)
          store.withReadRetry = (retries?: 1 | 2) => {
            const retried = withRetry(retries)
            const update = retried.update.bind(retried)
            retried.update = async (missionID, expected, mutate, mode, worker) => {
              const updated = await update(missionID, expected, mutate, mode, worker)
              if (!injected && missionID === mission.id && updated.status === "running" && updated.goal && !updated.goal.goalID) {
                injected = true
                await runtime.handleSessionIdle(sid, 0)
              }
              return updated
            }
            return retried
          }
        }

        h.goals.set(sid, null)
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        await runtime.handleGoalChanged(sid, null)

        const afterClear = (await store.get(mission.id))!
        assert.equal(afterClear.goal?.goalID, undefined)
        if (reentry === "idle during recordClear") {
          assert.equal(injected, true)
          assert.equal(afterClear.status, "idle")
          assert.equal(afterClear.runs[0]!.status, "completed")
          assert.equal(reads, 1)
          return
        }
        if (reentry === "duplicate clear") assert.equal(injected, true)
        assert.equal(reads, 0)
        assert.equal(afterClear.status, "running")
        assert.equal(afterClear.runs[0]!.status, "running")

        await runtime.handleSessionIdle(sid, 0)
        const afterIdle = (await store.get(mission.id))!
        assert.equal(reads, 1)
        assert.equal(afterIdle.status, "idle")
        assert.equal(afterIdle.runs[0]!.status, "completed")
      } finally { await h.dispose() }
    })
  }

  it("a clear without idle evidence clears the snapshot without closing the scheduled root pass", async () => {
    const { h, sid, store, runtime, mission } = await setupRoot("recurring")
    try {
      h.goals.set(sid, null)
      await runtime.handleGoalChanged(sid, null)

      const afterClear = (await store.get(mission.id))!
      assert.equal(afterClear.status, "running")
      assert.equal(afterClear.runs[0]!.status, "running")
      assert.equal(afterClear.goal?.goalID, undefined)
      assert.equal(h.commands.length, 1)

      await runtime.handleSessionIdle(sid, 0)
      const afterIdle = (await store.get(mission.id))!
      assert.equal(afterIdle.status, "idle")
      assert.equal(afterIdle.runs[0]!.status, "completed")
    } finally { await h.dispose() }
  })

  for (const variant of ["personal goal", "changed receipt", "unavailable", "confirmed absent"] as const) {
    it(`reconfirms absence before recording clear or closing on deferred idle alone (${variant})`, async () => {
      let offline = false
      const { h, sid, store, runtime, mission, issued, now } = await setupRoot("recurring", {
        failGoalRead: sessionID => offline && sessionID === sid,
      })
      try {
        const active: Goal.State = { ...issued, updatedAt: now() }
        h.goals.set(sid, active)
        const personal = manualGoal(now(), "paused")
        const token = projectTokenFor(mission.projectID, mission.projectCanonical)
        const key = missionDocKey(token, mission.id)
        let deferredIdleQueued = false
        let mutatedDuringSessionRead = false

        const update = store.update.bind(store)
        store.update = async (missionID, expected, mutate, mode, worker) => {
          if (!deferredIdleQueued && missionID === mission.id) {
            deferredIdleQueued = true
            // Goal disappears natively without emitting handleGoalChanged(null); only idle arrives.
            h.goals.set(sid, null)
            h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
            await runtime.handleSessionIdle(sid, 0)
          }
          return update(missionID, expected, mutate, mode, worker)
        }

        const get = h.ctx.session.get
        Object.assign(h.ctx.session, {
          get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.sync(() => {
            if (!deferredIdleQueued || mutatedDuringSessionRead || input.sessionID !== sid) return
            mutatedDuringSessionRead = true
            if (variant === "personal goal") h.goals.set(sid, personal)
            else if (variant === "changed receipt") {
              const cur = structuredClone(h.storageData.get(key)) as MissionDocV3
              const next: MissionDocV3 = { ...cur, goal: { ...cur.goal!, issued: false } }
              h.storageData.set(key, next as unknown as Schema.Json)
            } else if (variant === "unavailable") {
              offline = true
            }
          }))),
        })

        await runtime.handleSessionIdle(sid, 0)

        const saved = (await store.get(mission.id))!
        assert.equal(deferredIdleQueued, true)
        assert.equal(mutatedDuringSessionRead, true)
        if (variant === "confirmed absent") {
          assert.equal(saved.status, "idle")
          assert.equal(saved.runs[0]!.status, "completed")
          assert.equal(saved.goal?.goalID, undefined)
        } else {
          assert.equal(saved.status, "running")
          assert.equal(saved.runs[0]!.status, "running")
          assert.equal(saved.goal?.goalID, issued.id)
          if (variant === "personal goal") assert.deepEqual(h.goals.get(sid), personal)
        }
        assert.equal(h.commands.length, 1)
      } finally { await h.dispose() }
    })
  }
})
