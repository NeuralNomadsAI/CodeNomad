import assert from "node:assert/strict"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { waitNativePruningPlugin } from "./native-pruning-ready.mjs"

const model = { providerID: "fixture", id: "fixture" }
const failures = new Map()
const retryReads = new Map()
const events = []
const post = body => ({ method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) })
await withCodenomadRs({
  cli: process.argv[2],
  plugins: "session-pruning",
  prepare: () => ({ update: "disable", snapshots: false }),
  async respond(request, _kind, response) {
    const latest = request.messages.findLast(message => message.role === "user")?.content
    const mode = request.stream && /\b(RETRY_OK|RETRY_FAIL)\b/.exec(JSON.stringify(latest))?.[1]
    if (mode) {
      const count = failures.get(mode) ?? 0
      failures.set(mode, count + 1)
      if (count) {
        // Keep the resumed attempt active while the reconnected client reads its state.
        await new Promise(resolve => {
          response.once("close", resolve)
          retryReads.get(mode).promise.then(resolve)
        })
        if (response.destroyed) return
      }
      if (!count || mode === "RETRY_FAIL") {
        // The helper owns normal completions; wait for this scripted HTTP response to close.
        await new Promise(resolve => {
          response.once("close", resolve)
          response.writeHead(!count ? 503 : 400, {
            "content-type": "application/json",
            ...(!count && { "retry-after": "5" }),
          })
          response.end(JSON.stringify({ error: { message: `fixture ${mode}`, type: "fixture_error" } }))
        })
        return
      }
    }
    return { role: "assistant", content: "FIXTURE_ANSWER" }
  },
}, async fixture => {
  const ws = await fixture.openWorkspace()
  const proxy = `/workspaces/${ws.id}/instance/api`
  const subscribe = () => fixture.subscribeEvents(frame => { events.push(frame) })
  let off = await subscribe()
  const get = async (route, init) => {
    const response = await fixture.fetch(route, { ...init, signal: AbortSignal.timeout(10_000) })
    const raw = await response.text()
    assert.ok(response.ok, `${route} returned ${response.status}: ${raw}`)
    return raw && JSON.parse(raw)
  }
  try {
    const location = { directory: fixture.root }
    const wait = (check, label) => until(check, label, 15_000, fixture.signal)
    await waitNativePruningPlugin({
      client: fixture.client, location, signal: fixture.signal, until: check => wait(check, "pruning plugin"),
    })
    for (const [mode, outcome] of [["RETRY_OK", "succeeded"], ["RETRY_FAIL", "failed"]]) {
      const readsDone = Promise.withResolvers()
      retryReads.set(mode, readsDone)
      const { id } = await fixture.client.session.create({ location, model })
      const sessionEvents = () => events
        .filter(f => f.instanceId === ws.id && f.event?.data?.sessionID === id).map(f => f.event)
      const seen = type => sessionEvents().find(event => event.type === type)
      await get(`${proxy}/session/${id}/prompt`, post({ text: mode }))
      const retry = await wait(() => seen("session.retry.scheduled"), `${mode} retry`)
      assert.equal(retry.data.attempt, 2)
      assert.equal(retry.data.error.status, 503)
      await off()
      const reconnectAt = events.length
      off = await subscribe()
      await wait(() => events.slice(reconnectAt).some(frame =>
        frame.type === "instance.eventStatus" && frame.instanceId === ws.id && frame.status === "connected"),
      `${mode} reconnected`)
      assert.ok(Date.now() < retry.data.at, "subscriber must reconnect during the scheduled backoff")
      const [session, active, models, messages] = await Promise.all([
        get(`${proxy}/session/${id}`),
        get(`${proxy}/session/active?paginated=1`),
        get(`${proxy}/model?location%5Bdirectory%5D=${encodeURIComponent(fixture.root)}`),
        get(`/api/workspaces/${ws.id}/session-history/window`, post({ sessionID: id, target: { kind: "latest" } })),
      ])
      assert.equal(session.data.model.id, model.id)
      assert.equal(active.data[id]?.type, "running")
      assert.ok(models.data.some(row => row.providerID === model.providerID && row.id === model.id))
      assert.equal(messages.status, "window", JSON.stringify(messages))
      assert.ok(messages.messages.some(row => row.type === "assistant" && row.id === retry.data.assistantMessageID))
      readsDone.resolve()
      await wait(() => seen(`session.execution.${outcome}`), `${mode} ${outcome}`)
      assert.ok(events.slice(reconnectAt).every(frame => frame.event?.type !== "session.retry.scheduled"),
        "resubscription must not replay the retry")
      assert.equal((await get(`${proxy}/session/${id}`)).data.outcome, outcome)
      assert.equal((await get(`${proxy}/session/active?paginated=1`)).data[id], undefined)
      await get(`${proxy}/session/${id}/prompt`, post({ text: "Healthy follow-up" }))
      await wait(() => sessionEvents()
        .filter(event => /^session\.execution\.(?:succeeded|failed|interrupted)$/.test(event.type)).length >= 2,
      `${mode} follow-up`)
      assert.equal(sessionEvents().filter(event => event.type.startsWith("session.execution.")).at(-1).type,
        "session.execution.succeeded")
      console.log(`PASS ${outcome}: reconnected during retry; model, history and activity readable; follow-up accepted`)
    }
  } finally {
    for (const gate of retryReads.values()) gate.resolve()
    await off()
  }
})
