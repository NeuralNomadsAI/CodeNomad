import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { tsImport } from "tsx/esm/api"
import { until as waitFor } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "../codenomad-rs-native.mjs"
import { fixturePaginationGuard } from "../native-fixture-guards.mjs"

export const missionsPlugin = "codenomad.missions"
export const missionToolsFixture = "missions.fixture"
export const { CODENOMAD_MISSIONS_RPC: missionRpc } = await tsImport(
  "../../packages/opencode-plugins/src/missions/rpc.ts", import.meta.url)

const mutationRPCs = new Set([
  ...["create", "update", "delete", "recover", "lifecycle", "retireLegacySchedule"]
    .map(method => `/api/rpc/${missionRpc.id}/${method}`),
  `/api/rpc/${missionToolsFixture}/mutate`,
  `/api/rpc/${missionToolsFixture}/indexClock`,
])

export async function activePlugin(client, location, id, signal) {
  const { data } = await client.plugin.list({ location }, { signal })
  return data.find(entry => entry.id === id && entry.state.status === "active")
}

export function withMissions({ prepare, respond, ...options } = {}, run) {
  return withCodenomadRs({
    cli: process.argv[2], plugins: "missions", missions: true, prepare, ...options,
    respond: respond && ((request, _kind, response) => respond(request, response)),
    // Managed delegation makes two bridge calls, each with a 30 s probe and 95 s dispatch.
    nativeRequestTimeout: (method, pathname) =>
      method === "POST" && mutationRPCs.has(pathname) ? 300_000 : undefined,
  }, async fixture => {
    const { client, fetch, signal } = fixture
    const workspace = await fixture.openWorkspace()
    const { location, proxyPath } = workspace
    const until = (check, label = "Missions fixture condition", timeout = 45_000) =>
      waitFor(check, label, timeout, signal)
    const plugin = await until(() => activePlugin(client, location, missionsPlugin, signal),
      "the shipped Missions plugin becomes active")
    const missionURL = `/api/workspaces/${workspace.id}/missions`
    const http = async ({ method = "GET", url, payload, headers, authenticated }) => {
      headers = new Headers(headers)
      if (payload !== undefined) headers.set("content-type", "application/json")
      const readOnly = method === "GET" || url === `${missionURL}/panel-page`
      // Mutations include setup and receipt handling around Rust's 85 s native RPC deadline.
      const timeout = readOnly ? 45_000 : 120_000
      const response = await fetch(url, {
        method, headers, authenticated, body: JSON.stringify(payload),
        signal: AbortSignal.any([signal, AbortSignal.timeout(timeout)]),
      })
      const body = await response.text()
      return { statusCode: response.status, body, bytes: Buffer.byteLength(body), json: () => JSON.parse(body) }
    }
    const create = async input => {
      const result = await http({ method: "POST", url: missionURL, payload: input })
      assert.equal(result.statusCode, 200, result.body)
      return result.json().mission
    }
    const control = async (mission, action, requestId, extra = {}) => {
      const result = await http({
        method: "POST", url: `${missionURL}/${mission.id}/control`,
        payload: { requestId, expectedRevision: mission.revision, action, ...extra },
      })
      assert.equal(result.statusCode, 200, result.body)
      return result.json().mission
    }
    const stop = async (mission, requestId, onPartial) => {
      const url = `${missionURL}/${mission.id}`
      const payload = { requestId, expectedRevision: mission.revision, action: "stop" }
      let previous
      for (let attempt = 0; ; attempt++) {
        const started = Date.now()
        const reply = await http({ method: "POST", url: `${url}/control`, payload })
        if (process.env.CN_MISSION_STOP_TRACE === "1") {
          console.error(`Stop at ${started}, ${Date.now() - started}ms, attempt ${attempt + 1}, HTTP ${reply.statusCode}`)
        }
        const partial = reply.statusCode === 503 && reply.json().code === "control-pending"
        const observed = partial ? await http({ url: `${url}/admission` }) : reply
        assert.equal(observed.statusCode, 200, observed.body)
        const { mission: current, controlUnavailable } = observed.json()
        assert.ok(!controlUnavailable && !current?.controlUnavailable, "The Stop receipt must be readable")
        assert.equal(current?.id, mission.id)
        assert.equal(current.status, "stopped")
        const saved = current.control
        if (partial && process.env.CN_MISSION_STOP_TRACE === "1") {
          console.error(`Stop partial pending=${JSON.stringify(saved.pending)}`)
        }
        assert.deepEqual([saved.missionID, saved.requestID, saved.action, saved.expectedRevision],
          [mission.id, payload.requestId, payload.action, payload.expectedRevision])
        if (previous) {
          assert.equal(saved.id, previous.id)
          for (const receipt of previous.receipts) {
            assert.deepEqual(saved.receipts.find(item => item.sessionID === receipt.sessionID), receipt)
          }
        }
        if (!partial || saved.pending.length === 0) {
          assert.deepEqual(saved.pending, [])
          assert.deepEqual(saved.receipts.map(receipt => receipt.sessionID).sort(), saved.targets.map(target => target.sessionID).sort())
          for (const receipt of saved.receipts) {
            assert.equal(receipt.nativeAcknowledgement?.descendants?.complete, true,
              `Stop must verify the native family is quiet for ${receipt.sessionID}`)
          }
          return current
        }
        assert.ok(attempt < 3, `Stop still has pending actors after three retries: ${JSON.stringify(saved.pending)}`)
        await onPartial?.(saved)
        previous = saved
      }
    }
    const assertPlayDenied = async (mission, play) => {
      const denied = await play(false)
      assert.equal(denied.statusCode, 401, denied.body)
      const read = await http({ url: `${missionURL}/${mission.id}` })
      assert.equal(read.statusCode, 200, read.body)
      const current = read.json().mission
      assert.deepEqual([current.runState, current.revision], ["prepared", mission.revision],
        "Unauthenticated Play leaves the original prepared Mission unchanged")
    }
    const assertOnlyPlayMessage = async ({ sessionID, missionID, operationID, admission }) => {
      const matches = metadata => {
        const tag = metadata?.["codenomad.mission"]
        return tag?.kind === "lifecycle" && tag.missionID === missionID && tag.operationID === operationID
      }
      const inbox = await client.session.inbox.list({ sessionID }, { signal })
      const ids = inbox.filter(item => item.type === "synthetic" && matches(item.payload.metadata)).map(item => item.id)
      const acceptCursor = fixturePaginationGuard()
      let cursor
      do {
        const input = cursor ? { sessionID, cursor } : { sessionID, type: "synthetic", order: "asc", limit: 100 }
        const page = await client.message.list(input, { signal })
        ids.push(...page.data.filter(message => message.type === "synthetic" && matches(message.metadata)).map(message => message.id))
        cursor = page.cursor.next
        if (cursor) acceptCursor(cursor)
      } while (cursor)
      assert.deepEqual(ids, [admission.id], "The Play receipt names the sole matching native message across transcript and inbox")
    }
    return run({ ...fixture, workspace, location, proxyPath, plugin, until, http, missionURL, create, control, stop,
      assertPlayDenied, assertOnlyPlayMessage })
  })
}

export async function writeProviderHook(root, { id, setup = "" }) {
  const configDirectory = path.join(root, "config", "plugins")
  await mkdir(configDirectory, { recursive: true })
  await writeFile(path.join(configDirectory, `${id}.ts`), `
    export default { id: ${JSON.stringify(id)}, async setup(ctx) {
      await ctx.session.hook("http.request", event => {
        event.request.headers.set("x-fixture-kind", event.kind)
        event.request.headers.set("x-fixture-session", event.sessionID)
      })
      await ctx.session.hook("retry", event => { event.decision = { retry: false } })
      ${setup}
    } }`)
}

export const call = (tool, input, id) => ({ tool, input, id })

export function providerDelta(answer) {
  if (typeof answer === "string") return { role: "assistant", content: answer }
  return { role: "assistant", tool_calls: [answer].flat().map(({ tool, input, id }, index) => ({
    index, id, type: "function", function: { name: tool, arguments: JSON.stringify(input) },
  })) }
}
