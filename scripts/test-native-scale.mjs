import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { randomUUID } from "node:crypto"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { parseArgs, promisify } from "node:util"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { now, sseReader } from "./perf/lib.mjs"

const { positionals: [cli, ...extra], values } = parseArgs({
  allowPositionals: true,
  options: { counts: { type: "string", default: "20,50,100" } },
})
const counts = values.counts.split(",").map(Number)
assert(cli && !extra.length && counts.every(n => Number.isInteger(n) && n > 0 && n <= 200),
  "Usage: npm run test:native:scale -- <private-cli> [--counts=20,50,100]")
const rounds = 3
const subscribers = 3
const requestMs = 45_000
const sampleIntervalMs = 1_500
const model = { providerID: "fixture", id: "fixture" }
const exec = promisify(execFile)
const query = values => new URLSearchParams(values).toString()
const post = body => ({ method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) })

async function parallel(items, lanes, work) {
  let next = 0
  await Promise.all(Array.from({ length: Math.min(lanes, items.length) }, async () => {
    while (next < items.length) {
      const index = next++
      await work(items[index], index)
    }
  }))
}

function distribution(values) {
  const sorted = [...values].sort((a, b) => a - b)
  const at = p => sorted.length ? Math.round(sorted[Math.ceil(sorted.length * p) - 1] * 10) / 10 : null
  return { count: values.length, p50: at(0.5), p95: at(0.95), max: at(1) }
}

function measurement(report) {
  const started = performance.now()
  const routes = new Map()
  const elapsed = () => Math.round(performance.now() - started)
  const fail = (name, detail) => report.failures.push({ atMs: elapsed(), name, ...detail })
  return {
    elapsed, fail,
    record(name, status, ms, phase) {
      const key = `${phase}/${name}`
      if (!routes.has(key)) routes.set(key, { statuses: {}, ms: [], okMs: [] })
      const row = routes.get(key)
      row.statuses[status] = (row.statuses[status] ?? 0) + 1
      row.ms.push(ms)
      if (typeof status === "number" && status >= 200 && status < 300) row.okMs.push(ms)
    },
    summary: () => Object.fromEntries([...routes].sort().map(([key, row]) =>
      [key, { statuses: row.statuses, ms: distribution(row.ms), okMs: distribution(row.okMs) }])),
  }
}

function httpReader(fetch, metrics) {
  return async (phase, name, route, { body, headers, validate } = {}) => {
    const started = performance.now()
    const deadline = AbortSignal.timeout(requestMs)
    let response, raw
    try {
      const init = body === undefined ? {} : post(body)
      response = await fetch(route, { ...init, headers: { ...init.headers, ...headers }, signal: deadline })
      raw = await response.text()
    } catch (error) {
      const status = deadline.aborted ? "timeout" : "transport"
      metrics.record(name, status, performance.now() - started, phase)
      metrics.fail(name, { phase, route, status, httpStatus: response?.status, error: String(error.cause ?? error) })
      return
    }
    if (!response.ok) {
      metrics.record(name, response.status, performance.now() - started, phase)
      metrics.fail(name, { phase, route, status: response.status, body: raw })
      return
    }
    try {
      const value = raw ? JSON.parse(raw) : {}
      validate?.(value)
      metrics.record(name, response.status, performance.now() - started, phase)
      return value
    } catch (error) {
      metrics.record(name, "unusable-response", performance.now() - started, phase)
      metrics.fail(name, { phase, route, status: response.status, body: raw, error: String(error) })
    }
  }
}

const terminal = /^session\.execution\.(succeeded|failed|interrupted)$/

function eventLog() {
  const events = new Map(), duplicates = [], statuses = new Map(), exits = new Map(), children = new Map(), shells = new Map()
  const executing = new Set()
  let peakBusy = 0
  return {
    events, duplicates, statuses, exits, children, shells,
    get peakBusy() { return peakBusy },
    receive(event, at = now()) {
      const { id, type, data } = event
      if (!type.startsWith("session.")) return
      const sessionID = data.sessionID
      if (type === "session.execution.started") {
        executing.add(sessionID)
        peakBusy = Math.max(peakBusy, executing.size)
      }
      if (type === "session.status") statuses.set(sessionID, data.status?.type ?? data.status)
      if (id && event.durable) {
        if (events.has(id)) duplicates.push({ id, type, sessionID })
        else events.set(id, { id, type, sessionID, at })
      }
      if (type === "session.created" && data.parentID) children.set(sessionID, data.parentID)
      if (terminal.test(type)) {
        exits.set(sessionID, event)
        executing.delete(sessionID)
        statuses.delete(sessionID)
      }
      if (type === "session.shell.ended") shells.set(sessionID, event)
    },
  }
}

function reconcile(native, received) {
  const missing = [...native.events.values()].filter(event => !received.events.has(event.id))
  const extra = [...received.events.values()].filter(event => !native.events.has(event.id))
  const relativeLag = [...received.events.values()].flatMap(event =>
    native.events.has(event.id) ? [event.at - native.events.get(event.id).at] : [])
  return { received: received.events.size, missing, extra, duplicates: received.duplicates, relativeLagMs: distribution(relativeLag) }
}

async function processSample(pids) {
  const options = { windowsHide: true, timeout: 5000 }
  let rows
  const ids = Object.values(pids)
  if (process.platform === "win32") {
    const shell = path.join(process.env.SystemRoot, "System32/WindowsPowerShell/v1.0/powershell.exe")
    const { stdout } = await exec(shell, ["-NoProfile", "-NonInteractive", "-Command",
      `Get-Process -Id ${ids.join(",")} -ErrorAction SilentlyContinue | ForEach-Object { '{0} {1} {2}' -f $_.Id,$_.WorkingSet64,[long]$_.TotalProcessorTime.TotalMilliseconds }`], options)
    rows = stdout.trim().split(/\r?\n/).filter(Boolean).map(line => line.split(" ").map(Number))
  } else {
    const { stdout } = await exec("ps", ["-o", "pid=,rss=,time=", "-p", ids.join(",")], options)
    rows = stdout.trim().split("\n").filter(Boolean).map(line => {
      const [pid, rss, time] = line.trim().split(/\s+/)
      const [clock, days = "0"] = time.includes("-") ? time.split("-").reverse() : [time]
      const seconds = clock.split(":").reduce((sum, part) => sum * 60 + Number(part), 0)
      return [Number(pid), Number(rss) * 1024, (Number(days) * 86_400 + seconds) * 1000]
    })
  }
  return Object.fromEntries(Object.entries(pids).map(([name, pid]) => {
    const row = rows.find(row => row[0] === pid)
    return [name, row ? { rssBytes: row[1], cpuMs: row[2] } : null]
  }))
}

async function prepareProject({ root, git, openWorkspace }) {
  const repo = path.join(root, "project")
  await mkdir(repo)
  await git(repo, "init", "-b", "main")
  await git(repo, "-c", "user.name=CodeNomad fixture", "-c", "user.email=fixture@example.invalid",
    "commit", "--allow-empty", "-m", "Fixture")
  for (const name of ["load-a", "load-b"]) await git(repo, "worktree", "add", "-b", name, path.join(root, name))
  return openWorkspace(repo)
}

async function* respond(request, gates) {
  const messages = request.messages ?? []
  const index = messages.findLastIndex(message => message.role === "user")
  const content = messages[index]?.content
  const text = Array.isArray(content) ? content.map(part => part.text).join("") : content
  const prompt = /^SCALE (\d+) ROUND ([0-2])$/.exec(text)
  if (prompt && !messages.slice(index + 1).some(message => message.tool_calls?.length)) {
    const round = Number(prompt[2])
    gates[round].arrivals.add(prompt[1])
    await gates[round].promise
    if (round === 0 && request.tools?.some(tool => tool.function?.name === "subagent")) {
      yield { role: "assistant", tool_calls: [{ index: 0, id: `scale_child_${prompt[1]}`, type: "function",
        function: { name: "subagent", arguments: JSON.stringify({
          agent: "general", background: false, description: `Scale child ${prompt[1]}`, prompt: `Reply from child ${prompt[1]}.`,
        }) },
      }] }
      return
    }
  }
  yield { role: "assistant", content: "Synthetic " }
  await delay(350)
  yield { content: "response complete." }
}

async function runCase(fixture, report, metrics, gates) {
  const { client, fetch, signal, serverPid, serverClosed } = fixture
  const workspace = await prepareProject(fixture)
  const base = `/api/workspaces/${workspace.id}`
  const api = `${workspace.proxyPath}/api`
  const request = httpReader(fetch, metrics)
  const setup = (name, route, options) => request("setup", name, route, options)
  const inventory = await setup("worktrees", `${base}/worktrees`)
  assert.equal(inventory?.worktrees?.length, 3, "The project has two registered linked checkouts")
  const trees = inventory.worktrees.filter(tree => tree.branch !== "main").sort((a, b) => a.branch.localeCompare(b.branch))
  const { project } = await client.location.get({ location: workspace.location }, { signal })
  const info = await client.server.info()
  report.openCodeVersion = info.version
  const wait = (test, label, timeout = 45_000) => until(test, label, timeout, signal)
  for (const location of [workspace.location, ...trees.map(tree => ({ directory: tree.registeredDirectory }))]) {
    await wait(async () => {
      const { data } = await client.plugin.list({ location }, { signal })
      return ["codenomad-session-pruning", "codenomad.missions"].every(id =>
        data.some(plugin => plugin.id === id && plugin.state.status === "active"))
    }, "Missions and history plugins are active")
  }

  const native = eventLog()
  const streams = new AbortController()
  const streamSignal = AbortSignal.any([signal, streams.signal])
  const ready = Promise.withResolvers()
  const nativeTask = (async () => {
    try {
      for await (const event of client.event.subscribe({ signal: streamSignal })) {
        if (event.type === "server.connected") ready.resolve()
        native.receive(event)
      }
      if (!streamSignal.aborted) metrics.fail("events/native", { error: "Native event stream ended" })
    } catch (error) {
      if (!streamSignal.aborted) metrics.fail("events/native", { error: String(error) })
    }
  })()
  const sources = Array.from({ length: subscribers }, eventLog)
  const disconnect = []
  const readers = new AbortController()
  const readerSignal = AbortSignal.any([signal, readers.signal])
  const tasks = []
  const pongs = new Set()
  const roots = []
  let measuring = true, crashed = false
  void serverClosed.then(code => {
    if (!measuring) return
    crashed = true
    report.serverExit = code
    metrics.fail("server/exit", { code })
  })

  const sample = async () => {
    try {
      report.resources.push({ atMs: metrics.elapsed(), ...await processSample({ codeNomad: serverPid, openCode: info.pid }) })
    } catch (error) {
      metrics.fail("resources", { error: String(error) })
    }
  }
  async function repeat(work, cadence = sampleIntervalMs) {
    while (!readerSignal.aborted && !crashed) {
      const start = performance.now()
      await work()
      await delay(Math.max(100, cadence - (performance.now() - start)), undefined, { signal: readerSignal }).catch(() => {})
    }
  }

  async function pages(read, name, route, filters, next = page => page.cursor?.next) {
    const seen = new Set()
    const pages = []
    let params = filters
    while (params && !crashed) {
      const page = await read(seen.size ? `${name}/next` : name, `${route}?${query(params)}`)
      if (!page) break
      pages.push(page)
      const cursor = next(page)
      if (!cursor) break
      if (seen.has(cursor) || seen.size === 20) {
        metrics.fail(name, { error: "Continuation failed to finish within 20 pages" })
        break
      }
      seen.add(cursor)
      params = filters.paginated ? { paginated: 1, after: cursor } : { limit: filters.limit, cursor }
    }
    return pages
  }

  let selection = 0
  const historyHeaders = { "x-codenomad-user-files": "reference-v1", "x-codenomad-media": "deferred" }
  const history = (read, id, target, name = "history/window") => read(name, `${base}/session-history/window`, {
    body: { sessionID: id, target }, headers: historyHeaders,
    validate: page => assert.equal(page.status, "window"),
  })
  const probes = [
    async read => {
      const active = await pages(read, "session/active", `${api}/session/active`, { paginated: 1 }, page => page.nextCursor)
      const ids = new Set(active.flatMap(page => Object.keys(page.data ?? {})))
      report.load.peakActiveIDs = Math.max(report.load.peakActiveIDs, ids.size)
      report.load.partialActivePages += active.filter(page => page.incomplete).length
    },
    async read => {
      await pages(read, "session/list", `${api}/session`, { project: project.id, limit: 32, order: "desc" })
      const directory = trees[selection % trees.length].registeredDirectory
      await pages(read, "session/linked", `${api}/session`, { directory, parentID: "null", limit: 32, order: "desc" })
    },
    async read => {
      const id = roots[selection++ % roots.length]
      if (!id) return
      const page = await history(read, id, { kind: "latest" })
      if (page?.older) await history(read, id, page.older, "history/window/older")
      const route = `${api}/session/${id}/message`
      const nativePage = await read("history/native-page", `${route}?limit=4&order=desc`, { headers: historyHeaders })
      if (nativePage?.cursor?.next) await read("history/native-page/next",
        `${route}?${query({ cursor: nativePage.cursor.next, limit: 4 })}`, { headers: historyHeaders })
    },
    async read => {
      await read("worktrees", `${base}/worktrees`)
      for (const source of ["summaries", "cleanups"]) {
        await read(`missions/${source}`, `${base}/missions/panel-page`, {
          body: { source, ...(source === "summaries" ? { initial: true } : {}), window: { offset: 0 } },
          validate: page => assert.equal(page.available, true),
        })
      }
      await read("settings/ui", "/api/storage/config/ui")
      await read("settings/server", "/api/storage/config/server")
      await read("settings/websearch", `${base}/websearch-settings?${query({ directory: workspace.location.directory })}`)
    },
  ]
  const runProbes = phase => probes.map(probe => () => probe((...args) => request(phase, ...args)))

  try {
    for (const [index, source] of sources.entries()) {
      const ids = { clientId: randomUUID(), connectionId: randomUUID() }
      const route = `/api/events?${query(ids)}`
      const connected = Promise.withResolvers()
      const deadline = AbortSignal.timeout(requestMs)
      const started = performance.now()
      try {
        disconnect.push(await sseReader(async (route, init) => {
          const response = await fetch(route, init)
          metrics.record("events/SSE", response.status, performance.now() - started, "setup")
          if (!response.ok) metrics.fail("events/SSE", { index, status: response.status, body: await response.text() })
          return response
        }, (text, at, kind) => {
          if (kind === "codenomad.client.ping") {
            const pong = request("stream", "events/pong", "/api/client-connections/pong", { body: ids })
            pongs.add(pong)
            void pong.finally(() => pongs.delete(pong))
            return
          }
          const frame = JSON.parse(text)
          if (frame.instanceId !== workspace.id) return
          if (frame.type === "instance.event") source.receive(frame.event, at)
          if (frame.type === "instance.eventStatus" && frame.status === "connected") connected.resolve()
          if (frame.type === "instance.eventStatus" && frame.status === "error") {
            metrics.fail("events/upstream", { index, reason: frame.reason })
          }
        }, requestMs, { route, signal: streamSignal, onFailure: error => metrics.fail("events/SSE", { index, error: String(error) }) }))
        await Promise.race([connected.promise, delay(requestMs, undefined, { ref: false }).then(() => {
          throw Error("Workspace event stream never connected")
        })])
      } catch (error) {
        const status = deadline.aborted ? "timeout" : "transport"
        metrics.fail("events/SSE", { index, status, error: String(error) })
        throw error
      }
    }
    await Promise.race([ready.promise, delay(requestMs, undefined, { ref: false }).then(() => {
      throw Error("Direct native stream never connected")
    })])
    await parallel(Array.from({ length: report.count }), 6, async (_, index) => {
      const tree = trees[index % trees.length]
      try {
        const { id } = await client.session.create({
          title: `Scale root ${index}`, location: { directory: tree.registeredDirectory }, model,
        }, { signal })
        roots[index] = id
      } catch (error) { metrics.fail("native/create", { index, error: String(error) }) }
    })
    assert.equal(roots.filter(Boolean).length, report.count, "All root conversations must be created before the load starts")
    for (let i = 0; i < 3; i++) await Promise.all(runProbes("idle").map(probe => probe()))
    await sample()
    // Three SSE sockets, four independent read lanes, one product move lane. Bulk writes use the
    // direct fixture client to keep the eight-connection CodeNomad fixture pool out of the results.
    tasks.push(repeat(sample, 2_000), ...runProbes("load").map(probe => repeat(probe)))
    for (const [round, gate] of gates.entries()) {
      const admitted = new Set()
      await parallel(roots, 6, async (id, index) => {
        native.exits.delete(id)
        try {
          await client.session.prompt({ sessionID: id, text: `SCALE ${index} ROUND ${round}`, delivery: "queue" }, { signal })
          admitted.add(id)
          report.load.promptsAccepted++
        } catch (error) { metrics.fail("native/prompt", { id, round, error: String(error) }) }
      })
      try {
        await wait(() => gate.arrivals.size >= admitted.size, "admitted prompts reach the fake model", 20_000)
      } catch (error) { metrics.fail("native/provider-arrivals", { round, expected: admitted.size, actual: gate.arrivals.size, error: String(error) }) }
      report.load.waveArrivals.push(gate.arrivals.size)
      await delay(5_000, undefined, { signal })
      gate.resolve()
      try {
        await wait(() => [...admitted].every(id => native.exits.has(id)), "prompt executions settle")
      } catch (error) { metrics.fail("native/prompt-terminal", { round, error: String(error) }) }
      for (const id of admitted) {
        const exit = native.exits.get(id)
        if (exit?.type === "session.execution.succeeded") report.load.promptsCompleted++
        else metrics.fail("native/prompt-terminal", { id, round, outcome: exit?.type ?? "unobserved", error: exit?.data.error })
      }
      if (round === 0) {
        await parallel(roots, 6, async (id, index) => {
          const token = `native-scale-${index}`
          try {
            await client.session.shell({ sessionID: id, command: `echo ${token}` }, { signal })
            report.load.shellsAccepted++
          } catch (error) { metrics.fail("native/shell", { id, error: String(error) }) }
        })
        try {
          await wait(() => native.shells.size >= report.load.shellsAccepted, "native shells settle", 20_000)
        } catch (error) { metrics.fail("native/shell-terminal", { error: String(error) }) }
        report.load.shellsCompleted = roots.filter((id, index) =>
          native.shells.get(id)?.data.output?.output?.includes(`native-scale-${index}`)).length
      }
      if (round < rounds - 1 && !crashed) {
        for (const [index, id] of roots.entries()) {
          if (index % 10 || crashed) continue
          const tree = trees[round === 0 ? 1 : 0]
          report.load.movesAttempted++
          const moved = await request("load", "session/move", `${base}/sessions/${id}/worktree`, {
            body: { worktreeSlug: tree.slug },
            validate: value => {
              assert.equal(value.rootSessionId, id)
              assert.equal(value.worktreeSlug, tree.slug)
              const childIDs = [...native.children].filter(([, parent]) => parent === id).map(([child]) => child)
              assert.deepEqual(new Set(value.sessionIds), new Set([id, ...childIDs]))
            },
          })
          if (moved) report.load.movesConfirmed++
        }
      }
    }
  } finally {
    for (const gate of gates) gate.resolve()
    readers.abort()
    await Promise.allSettled(tasks)
    if (!crashed) {
      await wait(() => sources.every(source => [...native.events.keys()].every(id => source.events.has(id))),
        "drain relayed durable events", 10_000).catch(() => {})
    }
    if (!crashed) await sample()
    measuring = false
    streams.abort()
    await Promise.allSettled([nativeTask, ...disconnect.map(stop => stop()), ...pongs])
    Object.assign(report.load, {
      roots: roots.filter(Boolean).length,
      children: native.children.size,
      providerRequests: fixture.requests.length,
      peakNativeBusy: native.peakBusy,
      retryEvents: [...native.events.values()].filter(event => event.type === "session.retry.scheduled").length,
      stillRetrying: [...native.statuses].filter(([, status]) => status === "retry").map(([id]) => id),
    })
    report.sse = { nativeEvents: native.events.size, nativeDuplicates: native.duplicates,
      subscribers: sources.map(source => reconcile(native, source)) }
    if (report.load.roots !== report.count || native.children.size !== report.count || report.load.shellsCompleted !== report.count ||
        report.load.promptsCompleted !== report.count * rounds || report.load.movesConfirmed !== Math.ceil(report.count / 10) * 2) {
      metrics.fail("workload", { error: "Some expected operations did not complete; see load counters" })
    }
  }
}

for (const count of counts) {
  const report = { count, rounds, subscribers, requestMs, sampleIntervalMs, failures: [], resources: [], load: {
    promptsAccepted: 0, promptsCompleted: 0, shellsAccepted: 0, shellsCompleted: 0, movesAttempted: 0, movesConfirmed: 0,
    peakActiveIDs: 0, partialActivePages: 0, waveArrivals: [],
  } }
  const metrics = measurement(report)
  const gates = Array.from({ length: rounds }, () => ({ ...Promise.withResolvers(), arrivals: new Set() }))
  const upstreamRequests = {}
  console.error(`Native scale: ${count} roots, ${rounds} prompt waves, ${subscribers} subscribers`)
  try {
    await withCodenomadRs({
      cli, plugins: "session-pruning,missions", missionsRead: true,
      prepare: async () => ({ update: "disable", snapshots: false }),
      respond: request => respond(request, gates),
      onNativeRequest(method, url) {
        const route = `${method} ${url.pathname.replace(/\/ses_[^/]+/g, "/:session")}`
        upstreamRequests[route] = (upstreamRequests[route] ?? 0) + 1
      },
    }, async fixture => {
      try { await runCase(fixture, report, metrics, gates) }
      finally {
        if (report.failures.length) report.serverOutput = fixture.serverOutput().slice(-8000)
      }
    })
  } catch (error) {
    metrics.fail("fixture", { error: error.stack ?? String(error) })
  }
  console.log(JSON.stringify({ ...report, elapsedMs: metrics.elapsed(), routes: metrics.summary(), upstreamRequests }))
  if (report.failures.length || report.sse?.nativeDuplicates.length || report.sse?.subscribers.some(stream =>
    stream.missing.length || stream.extra.length || stream.duplicates.length)) process.exitCode = 1
}
