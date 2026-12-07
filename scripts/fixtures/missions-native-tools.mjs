import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { mkdtemp, readFile, readdir, rename, writeFile } from "node:fs/promises"
import path from "node:path"
import { tsImport } from "tsx/esm/api"
import { fixturePath } from "../native-fixture-location.mjs"
import { missionRpc as CODENOMAD_MISSIONS_RPC, withMissions, writeProviderHook } from "./missions-native.mjs"

export const { compactMissionMap } = await tsImport(
  "../../packages/opencode-plugins/src/missions/mission-compact-map.ts", import.meta.url)

export const invocation = {
  id: "missions.fixture",
  methods: {
    activation: { input: { type: "object" }, output: { type: "string" } },
    indexClock: {
      input: { type: "object", properties: { now: { type: "integer" } } },
      output: { type: "boolean" },
    },
    observedPresence: {
      input: { type: "object", properties: { directory: { type: "string" } }, required: ["directory"] },
      output: { type: "string", enum: ["present", "absent", "unconfirmed"] },
    },
    invoke: { input: { type: "object" }, output: { type: "string" } },
    mutate: { input: { type: "object" }, output: { type: "string" } },
    panelShape: { input: { type: "object" }, output: CODENOMAD_MISSIONS_RPC.methods.panelPage.output },
  },
  events: {},
}

export const task = {
  taskKey: "native-review", title: "Review", brief: "Conclude briefly", role: "reviewer",
  executionMode: { kind: "independent", reason: "lifetime", explanation: "Exercise the durable independent root." },
  execution: { agent: "reviewer", model: { providerID: "fixture", id: "selected", variant: "careful" } },
}

export function withMissionTools(run, options) {
  const requests = [], heldSessions = new Map(), blockSessions = new Set()
  let holdNext = false
  return withMissions({
    ...options,
    // Managed delegation makes two bridge calls, each with a 30 s probe and 95 s dispatch.
    nativeRequestTimeout: (method, pathname) =>
      method === "POST" && pathname === `/api/rpc/${invocation.id}/mutate` ? 300_000 : undefined,
    async respond(request, response) {
      const session = response.req.headers["x-fixture-session"]
      if (response.req.headers["x-fixture-kind"] !== "primary") return
      requests.push({ session, model: request.model, messages: JSON.stringify(request.messages) })
      if (!holdNext && !blockSessions.delete(session)) return
      holdNext = false
      await new Promise(resolve => {
        heldSessions.set(session, resolve)
        response.once("close", resolve)
      })
    },
    prepare: async ({ root }) => {
      await writeProviderHook(root, { id: "missions.fixture.provider" })
      // Run tools in the receiving Effect graph so they can acquire the same
      // native services as calls from the provider loop.
      await writeFile(path.join(root, "config", "plugins", `${invocation.id}.ts`), `
        import { Plugin, Rpc } from "@opencode/plugin/effect"
        import { Cause, Effect } from "effect"
        import { randomUUID } from "node:crypto"
        export default Plugin.define({ id: ${JSON.stringify(invocation.id)}, effect: Effect.fn(function*(ctx) {
          const activation = randomUUID()
          const invoke = Effect.fn(function*(input) {
            const signal = yield* Effect.abortSignal
            const tool = (yield* ctx.tool.list()).find(tool => tool.id === "mission_" + input.tool)
            if (!tool) throw new Error("Mission tool unavailable")
            const result = yield* tool.execute(input.input, { sessionID: input.sessionID,
              agent: "build", messageID: "msg_fixture", id: input.callID, progress: () => Effect.void,
              signal }).pipe(Effect.catchCause(cause =>
              Effect.succeed({ content: JSON.stringify({ fixtureToolError: Cause.pretty(cause) }) })))
            return result.content
          })
          yield* ctx.rpc.register(Rpc.define(${JSON.stringify(invocation)}), {
            activation: () => Effect.succeed(activation),
            indexClock: ({ now }) => Effect.sync(() => {
              const key = Symbol.for("codenomad.missions.fixture-journal-clock")
              if (now === undefined) delete globalThis[key]
              else globalThis[key] = now
              return true
            }),
            observedPresence: ({ directory }) => Effect.sync(() => {
              // Followers publish their acknowledgement after the retention decision.
              const presence = globalThis[Symbol.for("codenomad.desktop-plugin-presence.snapshot.v2")]?.get(directory)
              if (!presence?.followers.size || presence.pending) return "unconfirmed"
              const followers = [...presence.followers]
              if (presence.leases.length === 0)
                return followers.every(follower => follower.acknowledged.size === 0) ? "absent" : "unconfirmed"
              return followers.every(follower => presence.leases.every(lease => follower.acknowledged.has(lease)))
                ? "present" : "unconfirmed"
            }),
            invoke,
            mutate: invoke,
            panelShape: input => Effect.succeed(input),
          })
        }) })
      `)
      return { update: "disable", snapshots: false, permissions: [{ action: "*", resource: "*", effect: "allow" }],
        agents: { reviewer: { mode: "all", description: "Fixture reviewer" } },
        providers: { fixture: { models: { selected: { variants: [{ id: "careful" }] } } } } }
    },
  }, async fixture => {
    const { client, root, location, http, missionURL, assertPlayDenied, signal, until } = fixture
    const rpc = client.rpc(CODENOMAD_MISSIONS_RPC)
    const invokeRpc = client.rpc(invocation)
    await until(async () => (await rpc.snapshot({}, { location, signal })).missions, "Missions journal is available")
    const invoke = async (tool, input, sessionID, callID = `fixture-${tool}`) => {
      const readOnly = tool === "inspect" && input?.start === undefined
        || tool === "program" && input?.action === "list"
        || ["configure", "control", "delete", "settings"].includes(tool) && input?.action === "read"
      const method = readOnly ? "invoke" : "mutate"
      const raw = await invokeRpc[method]({ tool, input, sessionID, callID }, { location, signal })
      const result = JSON.parse(raw)
      if (typeof result.fixtureToolError === "string") throw new Error(result.fixtureToolError)
      if (result.mission) return result
      const missionID = result.missionID ?? result.target?.mission?.missionID
      if (missionID === undefined) return result
      const { missions } = await rpc.snapshot({}, { location, signal })
      const mission = missions.find(mission => mission.id === missionID)
      return { ...result, mission }
    }
    const createPrepared = input => rpc.create({ ...input, prepared: true }, { location, signal })
    const play = async mission => {
      assert.equal(mission.runState, "prepared")
      const sessionID = mission.coordinatorSessionId
      const turns = () => requests.filter(request => request.session === sessionID)
      const requestId = `play-${mission.id}`
      const payload = { requestId, action: "start", expectedRevision: mission.revision }
      const send = authenticated => http({ method: "POST", url: `${missionURL}/${mission.id}/control`, payload, authenticated })
      assert.equal(turns().length, 0, "Prepared creation admits no provider turn")
      await assertPlayDenied(mission, send)
      assert.equal(turns().length, 0, "Unauthenticated Play admits no turn")
      const accepted = await send()
      assert.equal(accepted.statusCode, 200, accepted.body)
      const running = accepted.json().mission
      assert.equal(running.runState, "running")
      assert.equal(running.control.requestID, requestId)
      assert.deepEqual(running.control.pending, [])
      assert.equal(running.control.receipts.length, 1)
      const { nativeAcknowledgement: ack } = running.control.receipts[0]
      assert.equal(ack.disposition, "start-admitted")
      assert.equal(ack.missionID, mission.id)
      assert.equal(ack.sessionID, sessionID)
      assert.equal(ack.operationID, running.control.id)
      await until(() => turns().find(request => request.messages.includes(`Start or resume existing mission ${mission.id}`)),
        "first Play reaches the coordinator")
      await client.session.wait({ sessionID }, { signal })
      assert.equal(turns().length, 1, "Play admits exactly one native provider turn")
      const replay = await send()
      assert.equal(replay.statusCode, 200, replay.body)
      assert.deepEqual(replay.json().mission.control, running.control, "Play replay retains the exact admission")
      await client.session.wait({ sessionID }, { signal })
      assert.equal(turns().length, 1, "Exact Play replay adds no native turn")
      return running
    }
    const setConfig = async (owner, payload) => {
      const response = await http({ method: "PATCH", url: `/api/storage/config/${owner}`, payload })
      assert.equal(response.statusCode, 200, response.body)
    }
    const probeEnvironment = async (sessionID, expected) => {
      const directory = await mkdtemp(path.join(root, "environment-probe-"))
      const file = path.join(directory, "environment.json")
      await writeFile(path.join(directory, "probe.cjs"),
        `require("node:fs").writeFileSync(${JSON.stringify(file)}, JSON.stringify(process.env.CN_MIGRATION_TEST ?? null))`)
      const id = `msg_${randomUUID().replaceAll("-", "")}`
      await client.session.shell({ sessionID, id, command: `node ${path.basename(directory)}/probe.cjs` }, { signal })
      const completed = await until(async () => {
        const { data } = await client.message.list({ sessionID, limit: { order: "desc", limit: 32 } }, { signal })
        return data.find(message => message.id === id && message.type === "shell" && message.status === "exited")
      }, `environment probe exits in ${sessionID}`)
      assert.equal(completed.exit, 0, completed.output?.output)
      assert.equal(JSON.parse(await readFile(file, "utf8")), expected)
    }
    const blockNext = () => { holdNext = true }
    const release = session => {
      heldSessions.get(session)?.()
      heldSessions.delete(session)
    }
    // Both files live under the freshly allocated, privately owned fixture root.
    const hideOwnedFile = async (requested, suffix) => {
      const directory = fixturePath(root, requested)
      const names = (await readdir(directory)).filter(name => name.endsWith(suffix))
      assert.equal(names.length, 1, `Expected one fixture ${suffix} in ${directory}`)
      const name = path.join(directory, names[0])
      const hidden = `${name}.parked`
      fixturePath(root, name)
      fixturePath(root, hidden)
      await rename(name, hidden)
      return () => rename(hidden, name)
    }
    const hideBridge = () => hideOwnedFile(path.join(root, process.platform === "win32"
      ? "AppData/Local/CodeNomad/automation-bridges" : ".config/codenomad/automation-bridges"), ".json")
    const presenceDirectory = async () => {
      const shim = await readFile(path.join(root, "config", "plugins", "codenomad-missions.ts"), "utf8")
      const [, presence] = shim.match(/export default desktopPlugin\(("(?:[^"\\]|\\.)+")/) ?? []
      assert(presence, "Expected the fixture's managed plugin shim to name one presence directory")
      const directory = JSON.parse(presence)
      fixturePath(root, directory)
      return directory
    }
    const hidePresence = async () => hideOwnedFile(await presenceDirectory(), ".lease")
    const observedPresence = async () =>
      invokeRpc.observedPresence({ directory: await presenceDirectory() }, { location, signal })
    const activation = () => invokeRpc.activation({}, { location, signal })
    const reload = async (before = undefined) => {
      const previous = before ?? await activation()
      await client.location.reload({ signal: AbortSignal.any([signal, AbortSignal.timeout(30_000)]) })
      return until(async () => {
        const current = await activation().catch(() => undefined)
        return current && current !== previous && await rpc.snapshot({}, { location, signal }).catch(() => undefined)
      }, "a fresh native plugin activation serves the Missions snapshot")
    }
    try {
      const setIndexClock = now => invokeRpc.indexClock(now === undefined ? {} : { now }, { location, signal })
      return await run({ ...fixture, rpc, activation, reload, observedPresence, invoke, createPrepared, play, setIndexClock,
        setConfig, probeEnvironment, requests, blockSessions, heldSessions, blockNext, release, hideBridge, hidePresence })
    } finally {
      for (const id of heldSessions.keys()) release(id)
    }
  })
}
