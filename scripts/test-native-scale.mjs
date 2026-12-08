import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { randomUUID } from "node:crypto"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { parseArgs, promisify } from "node:util"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { powershellBin, psSystemBin } from "./native-fixture-process.mjs"
import { compareEvents, locationKey, observeRetry, sessionLocations, streamWindows } from "./native-scale-events.mjs"
import { activeRootCoverage, assertCursor, assertWebSearchSettings, assertWorktreeInventory, readPages, shellSucceeded } from "./native-scale-probes.mjs"
import { now, sseReader } from "./perf/lib.mjs"

const { positionals: [cli, ...extra], values } = parseArgs({
  allowPositionals: true,
  options: { counts: { type: "string", default: "20,50,100" }, "active-only": { type: "boolean" } },
})
const counts = values.counts.split(",").map(Number)
assert(cli && !extra.length && counts.every(n => Number.isInteger(n) && n > 0 && n <= 200),
  "Usage: npm run test:native:scale -- <private-cli> [--counts=20,50,100] [--active-only]")
const activeOnly = values["active-only"] === true
const rounds = activeOnly ? 2 : 3
const subscribers = activeOnly ? 0 : 3
const requestMs = 45_000
const activeProbeIntervalMs = 500
const probeIntervalMs = 1_500
const providerWorkMs = 5_000
const drainMs = 65_000
const httpConnections = subscribers * 2 + 7 // One stream and pong per subscriber, six read lanes, one move.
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
    record(name, status, ms, phase, inFlight) {
      report.samples.push({ name, phase, status, ms, inFlight })
      if (!routes.has(name)) routes.set(name, new Map())
      const groups = routes.get(name)
      if (!groups.has(inFlight)) groups.set(inFlight, { statuses: {}, ms: [], okMs: [] })
      const row = groups.get(inFlight)
      row.statuses[status] = (row.statuses[status] ?? 0) + 1
      row.ms.push(ms)
      if (typeof status === "number" && status >= 200 && status < 300) row.okMs.push(ms)
    },
    summary: () => Object.fromEntries([...routes].sort().map(([name, groups]) =>
      [name, Object.fromEntries([...groups].map(([inFlight, row]) =>
        [inFlight, { statuses: row.statuses, ms: distribution(row.ms), okMs: distribution(row.okMs) }]))])),
  }
}

function httpReader(fetch, metrics, attempts) {
  return async (phase, name, route, { body, headers, validate, deadline = AbortSignal.timeout(requestMs) } = {}) => {
    if (deadline.aborted) {
      metrics.fail(name, { phase, route, status: "not-dispatched", error: "Probe batch deadline expired" })
      return
    }
    const started = performance.now()
    const inFlight = attempts.size
    let response, raw
    try {
      const init = body === undefined ? {} : post(body)
      response = await fetch(route, { ...init, headers: { ...init.headers, ...headers }, signal: deadline })
      raw = await response.text()
    } catch (error) {
      const status = deadline.aborted ? "timeout" : "transport"
      metrics.record(name, status, performance.now() - started, phase, inFlight)
      metrics.fail(name, { phase, route, status, httpStatus: response?.status, error: String(error.cause ?? error), inFlight })
      return
    }
    if (!response.ok) {
      metrics.record(name, response.status, performance.now() - started, phase, inFlight)
      metrics.fail(name, { phase, route, status: response.status, body: raw, inFlight })
      return
    }
    try {
      const value = raw ? JSON.parse(raw) : {}
      validate?.(value)
      metrics.record(name, response.status, performance.now() - started, phase, inFlight)
      return value
    } catch (error) {
      metrics.record(name, "unusable-response", performance.now() - started, phase, inFlight)
      metrics.fail(name, { phase, route, status: response.status, body: raw, error: String(error), inFlight })
    }
  }
}

const terminal = /^session\.execution\.(succeeded|failed|interrupted)$/

function eventLog() {
  const events = new Map(), exits = new Map(), children = new Map(), shells = new Map(), delivered = new Map()
  const executing = new Map(), retrying = new Set(), retries = []
  const locations = sessionLocations()
  let peakBusy = 0
  return {
    events, stream: streamWindows(), executing, retrying, retries, locations, exits, children, shells, delivered,
    get peakBusy() { return peakBusy },
    receive(event, at = now()) {
      const { id, type, data } = event
      if (!type.startsWith("session.")) return
      const sessionID = data.sessionID
      if (type === "session.execution.started") {
        executing.set(sessionID, id)
        peakBusy = Math.max(peakBusy, executing.size)
      }
      observeRetry(retrying, event)
      if (id && event.durable) {
        const observed = events.get(id)
        if (observed) observed.times.push(at)
        else {
          events.set(id, { id, type, sessionID, at, times: [at], created: event.created, seq: event.durable.seq,
            aggregate: event.durable.aggregateID, directory: locations.eventDirectory(event) })
          if (type === "session.retry.scheduled") retries.push({ sessionID, created: event.created, attempt: data.attempt, error: data.error })
        }
      }
      if (type === "session.created" && data.parentID) children.set(sessionID, data.parentID)
      if (type === "session.inbox.delivered") delivered.set(data.inboxID, event)
      if (terminal.test(type)) {
        exits.set(sessionID, event)
        executing.delete(sessionID)
      }
      if (type === "session.shell.ended") shells.set(sessionID, event)
    },
  }
}

async function processSample(pids, root) {
  const options = { cwd: root, windowsHide: true, timeout: 5000 }
  let rows
  const ids = Object.values(pids)
  assert(ids.every(pid => Number.isSafeInteger(pid) && pid > 0), "Expected fixture-owned process IDs")
  if (process.platform === "win32") {
    const shell = powershellBin()
    assert(shell, "Expected the system Windows PowerShell executable")
    const system32 = path.resolve(path.dirname(shell), "..", "..")
    const systemRoot = path.dirname(system32)
    const env = { SystemRoot: systemRoot, WINDIR: systemRoot, PATH: system32, USERPROFILE: root,
      PSModulePath: path.join(path.dirname(shell), "Modules") }
    const { stdout } = await exec(shell, ["-NoProfile", "-NonInteractive", "-Command",
      `foreach ($id in ${ids.join(",")}) { try { $p = [System.Diagnostics.Process]::GetProcessById($id); '{0} {1} {2}' -f $p.Id,$p.WorkingSet64,[long]$p.TotalProcessorTime.TotalMilliseconds } catch {} }`], { ...options, env })
    rows = stdout.trim().split(/\r?\n/).filter(Boolean).map(line => line.split(" ").map(Number))
  } else {
    const ps = psSystemBin()
    assert(ps, "Expected a system ps executable")
    const { stdout } = await exec(ps, ["-o", "pid=,rss=,time=", "-p", ids.join(",")], { ...options, env: { LC_ALL: "C" } })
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

async function seedHistory(client, directories, signal) {
  // Keep the baseline and load reads on the same transcripts while the workload mutates other sessions.
  return Promise.all(directories.map(async (directory, corpus) => {
    const location = { directory }
    const options = { signal }
    const seed = await client.session.create({ title: "Scale history reader", location, model }, options)
    const exported = await client.session.export({ sessionID: seed.id }, options)
    await client.session.remove({ sessionID: seed.id }, options)
    const messages = Array.from({ length: 241 }, (_, index) => ({
      id: `msg_scale_history_${corpus}_${String(index).padStart(3, "0")}`,
      type: "user", text: `Scale fixture history message ${index}`, time: { created: seed.time.created + index },
    }))
    const session = await client.session.import({ ...exported, location, messages }, options)
    const read = cursor => client.message.list({
      sessionID: session.id, limit: 4, ...(cursor ? { cursor } : { order: "desc" }),
    }, options)
    const first = await read()
    assert.equal(first.data.length, 4)
    assertCursor(first.cursor?.next)
    const next = await read(first.cursor.next)
    assert.equal(next.data.length, 4)
    const recent = [...first.data, ...next.data].sort((a, b) => a.id.localeCompare(b.id))
    assertMessages(recent, messages.slice(-8))
    // The latest plugin window contains 200 rows; "before" includes 16 rows at/after the anchor.
    return { id: session.id, directory, latest: messages.slice(41), earlier: messages.slice(0, 57),
      older: { kind: "before", messageID: messages[41].id }, first, next }
  }))
}

function assertMessages(actual, expected) {
  assert(Array.isArray(actual) && actual.length === expected.length, `Expected ${expected.length} seeded messages`)
  for (const [index, message] of expected.entries()) {
    assert.equal(actual[index]?.id, message.id, `Unexpected message ID at index ${index}`)
    assert.equal(actual[index].type, message.type)
    assert.equal(actual[index].text, message.text, `Unexpected text for ${message.id}`)
  }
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

async function* streamReply(request, signal, gates) {
  const messages = request.messages ?? []
  const index = messages.findLastIndex(message => message.role === "user")
  const content = messages[index]?.content
  const text = Array.isArray(content) ? content.map(part => part.text).join("") : content
  const prompt = /^SCALE (\d+) ROUND ([0-2])$/.exec(text)
  if (prompt && !messages.slice(index + 1).some(message => message.tool_calls?.length)) {
    yield { role: "assistant", content: "Working. " }
    try {
      if (activeOnly) {
        const gate = gates[Number(prompt[2])]
        gate.arrivals.add(prompt[1])
        await Promise.race([gate.promise, delay(120_000, undefined, { signal, ref: false })])
      } else {
        await delay(providerWorkMs, undefined, { signal })
      }
    } catch (error) {
      if (signal.aborted) return
      throw error
    }
    if (!activeOnly && prompt[2] === "0" && request.tools?.some(tool => tool.function?.name === "subagent")) {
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

async function runCase(fixture, report, metrics, attempts, gates) {
  const { client, fetch, signal, pid: serverPid, serverClosed } = fixture
  const workspace = await prepareProject(fixture)
  const base = `/api/workspaces/${workspace.id}`
  const api = `${workspace.proxyPath}/api`
  const request = httpReader(fetch, metrics, attempts)
  const setup = (name, route, options) => request("setup", name, route, options)
  const expectedTrees = new Map([
    ["main", locationKey(workspace.location)],
    ...["load-a", "load-b"].map(branch => [branch, locationKey({ directory: path.join(fixture.root, branch) })]),
  ])
  const validateInventory = page => assertWorktreeInventory(page, expectedTrees)
  const inventory = await setup("worktrees", `${base}/worktrees`, { validate: validateInventory })
  assert(inventory, "Could not read the seeded worktree inventory")
  const trees = inventory.worktrees.filter(tree => tree.branch !== "main").sort((a, b) => a.branch.localeCompare(b.branch))
  const { project } = await client.location.get({ location: workspace.location }, { signal })
  const info = await client.server.info()
  report.openCodeVersion = info.version
  const wait = (test, label, timeout = 45_000) => until(test, label, timeout, signal)
  for (const location of activeOnly ? [] : [workspace.location, ...trees.map(tree => ({ directory: tree.registeredDirectory }))]) {
    await wait(async () => {
      const { data } = await client.plugin.list({ location }, { signal })
      return ["codenomad-session-pruning", "codenomad.missions"].every(id =>
        data.some(plugin => plugin.id === id && plugin.state.status === "active"))
    }, "Missions and history plugins are active")
  }

  const historySessions = activeOnly ? [] : await seedHistory(client, [workspace.location.directory, trees[0].registeredDirectory], signal)
  const sidebar = activeOnly ? null : await client.session.create({ title: "Scale sidebar reader",
    location: { directory: trees[1].registeredDirectory }, model }, { signal })
  const canaries = sidebar ? [...historySessions, { id: sidebar.id, directory: trees[1].registeredDirectory }] : []
  const locations = new Set([locationKey(workspace.location), ...trees.map(tree => locationKey({ directory: tree.registeredDirectory }))])
  const native = eventLog()
  for (const { id, directory } of canaries) native.locations.remember(id, { directory })
  const streams = new AbortController()
  const streamSignal = AbortSignal.any([signal, streams.signal])
  const ready = Promise.withResolvers()
  const nativeTask = (async () => {
    try {
      for await (const event of client.event.subscribe({ signal: streamSignal })) {
        if (event.type === "server.connected") {
          native.stream.start(now())
          ready.resolve()
        }
        native.receive(event)
      }
      if (!streamSignal.aborted) {
        native.stream.end(now(), "Native event stream ended")
        metrics.fail("events/native", { error: "Native event stream ended" })
      }
    } catch (error) {
      if (!streamSignal.aborted) {
        native.stream.end(now(), String(error))
        metrics.fail("events/native", { error: String(error) })
      }
    }
  })()
  const sources = Array.from({ length: subscribers }, eventLog)
  const disconnect = []
  const sampling = new AbortController()
  const pongs = new Set()
  const roots = []
  const movers = new Set()
  const placements = new Map(), uncertainMoves = new Set()
  let measuring = true, crashed = false, workloadStart = Infinity
  void serverClosed.then(code => {
    if (!measuring) return
    crashed = true
    report.serverExit = code
    metrics.fail("server/exit", { code })
  })

  const sample = async () => {
    try {
      report.resources.push({ atMs: metrics.elapsed(), ...await processSample({ codeNomad: serverPid, openCode: info.pid }, fixture.root) })
    } catch (error) {
      metrics.fail("resources", { error: String(error) })
    }
  }
  let resourceSampling, workloadProbes
  let historySelection = 0
  const historyHeaders = { "x-codenomad-user-files": "reference-v1", "x-codenomad-media": "deferred" }
  const history = (read, id, target, name, expected, older) => read(name, `${base}/session-history/window`, {
    body: { sessionID: id, target }, headers: historyHeaders,
    validate: page => {
      assert.equal(page.status, "window")
      assertMessages(page.messages, expected)
      if (older) assert.deepEqual(page.older, older, "Expected the older history continuation")
    },
  })
  async function readList(read, phase, name, filters, options) {
    const result = await readPages(read, name, `${api}/session`, filters, options)
    if (result.capped && result.missing.length) metrics.fail(name, { phase, status: "incomplete",
      error: "Session list reached the 20-page limit before finding the seeded roots", missing: result.missing })
  }
  const probes = [
    async (read, phase) => {
      const expected = new Map(roots.flatMap(id => native.executing.has(id) && placements.has(id)
        ? [[id, { execution: native.executing.get(id), location: placements.get(id) }]] : []))
      const stillExpected = id => native.executing.get(id) === expected.get(id)?.execution &&
        placements.get(id) === expected.get(id)?.location
      const inFlightAtStart = attempts.size
      const active = await readPages(read, "session/active", `${api}/session/active`, { paginated: 1 }, {
        expected: [...expected.keys()], stillExpected,
      })
      // Pages are separate snapshots: a single page is a lower bound on concurrent activity.
      if (phase === "workload") {
        report.load.peakActiveIDs = Math.max(report.load.peakActiveIDs, active.peak)
        report.load.partialActivePages += active.partialPages
        report.load.activeTraversals.push({ expectedAtStart: expected.size, inFlightAtStart, ...active,
          coverage: activeRootCoverage(expected.keys(), active, movers) })
      }
      if (phase !== "warmup" && (active.partialPages || active.capped)) metrics.fail("session/active", { phase, status: "incomplete",
        partialPages: active.partialPages, capped: active.capped })
      if (phase !== "warmup" && active.missing.length) metrics.fail("session/active", { phase, status: "missing-roots",
        coverage: activeRootCoverage(expected.keys(), active, movers) })
    },
    (read, phase) => readList(read, phase, "session/list", { project: project.id, limit: 32, order: "desc" },
      { expected: [...roots, ...canaries.map(session => session.id)] }),
    ...trees.map(tree => (read, phase) => {
      const directory = tree.registeredDirectory
      const linkedDirectory = locationKey({ directory })
      const fixed = canaries.filter(session => session.directory === directory).map(session => session.id)
      // Small pages exercise continuations in both checkouts even at the 20-root idle baseline.
      return readList(read, phase, "session/linked", { directory, parentID: "null", limit: 10, order: "desc" }, {
        linkedDirectory,
        expected: [...roots.filter(id => placements.get(id) === linkedDirectory), ...fixed],
        stillExpected: id => fixed.includes(id) || placements.get(id) === linkedDirectory,
      })
    }),
    async read => {
      const { id, directory, older, latest, earlier, first, next } = historySessions[historySelection++ % historySessions.length]
      const label = directory === workspace.location.directory ? "history/project-root" : "history/linked-worktree"
      const page = await history(read, id, { kind: "latest" }, `${label}/window`, latest, older)
      await history(read, id, page?.older ?? older, `${label}/window/older`, earlier)
      const route = `${api}/session/${id}/message`
      const nativePage = await read(`${label}/native-page`, `${route}?limit=4&order=desc`, { headers: historyHeaders,
        validate: page => { assertMessages(page.data, first.data); assertCursor(page.cursor?.next) },
      })
      await read(`${label}/native-page/next`, `${route}?${query({ cursor: nativePage?.cursor.next ?? first.cursor.next, limit: 4 })}`, {
        headers: historyHeaders, validate: page => assertMessages(page.data, next.data),
      })
    },
    async read => {
      await read("worktrees", `${base}/worktrees`, { validate: validateInventory })
      for (const source of ["summaries", "cleanups"]) {
        await read(`missions/${source}`, `${base}/missions/panel-page`, {
          body: { source, ...(source === "summaries" ? { initial: true } : {}), window: { offset: 0 } },
          validate: page => assert.equal(page.available, true),
        })
      }
      await read("settings/ui", "/api/storage/config/ui")
      await read("settings/server", "/api/storage/config/server")
      const directory = workspace.location.directory
      await read("settings/websearch", `${base}/websearch-settings?${query({ directory })}`, {
        validate: page => assertWebSearchSettings(page, directory),
      })
    },
  ]
  const [activeProbe, ...otherProbes] = probes
  async function runProbes(phase, selected = probes) {
    const deadline = AbortSignal.timeout(requestMs)
    const read = (name, route, options) => request(phase, name, route, { ...options, deadline })
    for (const result of await Promise.allSettled(selected.map(probe => probe(read, phase)))) {
      if (result.status === "rejected") metrics.fail("probe", { phase, error: String(result.reason) })
    }
  }

  async function repeatProbes(selected, interval, shouldRead = () => true) {
    while (!sampling.signal.aborted && !crashed) {
      const started = performance.now()
      if (shouldRead()) await runProbes("workload", selected)
      await delay(Math.max(100, interval - (performance.now() - started)), undefined,
        { signal: sampling.signal }).catch(() => {})
    }
  }

  try {
    for (const [index, source] of sources.entries()) {
      const ids = { clientId: randomUUID(), connectionId: randomUUID() }
      const route = `/api/events?${query(ids)}`
      const connected = Promise.withResolvers()
      const deadline = AbortSignal.timeout(requestMs)
      const started = performance.now()
      let pongPending = false
      try {
        disconnect.push(await sseReader(async (route, init) => {
          const inFlight = attempts.size
          const response = await fetch(route, init)
          metrics.record("events/SSE", response.status, performance.now() - started, "setup", inFlight)
          if (!response.ok) metrics.fail("events/SSE", { index, status: response.status, body: await response.text() })
          return response
        }, (text, at, kind) => {
          if (kind === "codenomad.client.ping") {
            if (pongPending) return
            pongPending = true
            const pong = request("stream", "events/pong", "/api/client-connections/pong", { body: ids })
            pongs.add(pong)
            void pong.finally(() => { pongs.delete(pong); pongPending = false })
            return
          }
          const frame = JSON.parse(text)
          if (frame.instanceId !== workspace.id) return
          if (frame.type === "instance.event") source.receive(frame.event, at)
          if (frame.type === "instance.eventStatus") {
            if (frame.status === "connected") {
              source.stream.start(at)
              connected.resolve()
            } else {
              source.stream.end(at, frame.reason ?? frame.status)
              if (frame.status === "error") metrics.fail("events/upstream", { index, reason: frame.reason })
            }
          }
        }, requestMs, { route, signal: streamSignal, onFailure: error => {
          source.stream.end(now(), String(error))
          metrics.fail("events/SSE", { index, error: String(error) })
        } }))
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
        const { id, location } = await client.session.create({
          title: `Scale root ${index}`, location: { directory: tree.registeredDirectory }, model,
        }, { signal })
        roots[index] = id
        if (index % 10 === 0) movers.add(id)
        placements.set(id, locationKey(location))
        native.locations.remember(id, location)
      } catch (error) { metrics.fail("native/create", { index, error: String(error) }) }
    })
    assert.equal(roots.filter(Boolean).length, report.count, "All root conversations must be created before the load starts")
    if (!activeOnly) {
      for (let i = 0; i < 3; i++) await runProbes("idle")
      await sample()
    }
    workloadStart = now()
    // Bulk writes use the direct fixture client; the CodeNomad pool reserves room for pongs.
    if (!activeOnly) resourceSampling = (async () => {
      while (!sampling.signal.aborted && !crashed) {
        await delay(2_000, undefined, { signal: sampling.signal }).catch(() => {})
        if (!sampling.signal.aborted && !crashed) await sample()
      }
    })()
    // History and inventory can consume an entire batch deadline. Keep active reads independent.
    if (!activeOnly) workloadProbes = Promise.all([
      repeatProbes([activeProbe], activeProbeIntervalMs, () => attempts.size > 0),
      repeatProbes(otherProbes, probeIntervalMs),
    ])
    const quarantined = new Set()
    for (let round = 0; round < rounds; round++) {
      await parallel([...uncertainMoves], 6, async id => {
        try {
          const row = await client.session.get({ sessionID: id }, { signal })
          const placement = locationKey(row.location)
          assert(locations.has(placement), "Expected a registered native location after an uncertain move")
          placements.set(id, placement)
          native.locations.remember(id, row.location)
          uncertainMoves.delete(id)
        } catch (error) {
          metrics.fail("native/placement", { id, round, error: String(error) })
        }
      })
      const admitted = new Map()
      await parallel(roots, 6, async (id, index) => {
        if (quarantined.has(id)) return
        native.exits.delete(id)
        try {
          const prompt = await client.session.prompt({ sessionID: id, text: `SCALE ${index} ROUND ${round}`, delivery: "queue" }, { signal })
          assert(prompt.id && prompt.sessionID === id, "Expected the admitted native inbox ID")
          admitted.set(id, prompt.id)
          report.load.promptsAccepted++
        } catch (error) {
          quarantined.add(id)
          metrics.fail("native/prompt", { id, round, error: String(error) })
        }
      })
      const exitFor = (id, inboxID) => {
        const delivered = native.delivered.get(inboxID)
        const exit = native.exits.get(id)
        if (delivered?.data.sessionID === id && exit?.durable?.seq > delivered.durable?.seq) return exit
      }
      if (activeOnly) {
        const gate = gates[round]
        await wait(() => gate.arrivals.size >= admitted.size &&
          [...admitted.keys()].every(id => native.executing.has(id)), "held roots running")
        try {
          await runProbes("warmup", [activeProbe])
          await delay(4_000, undefined, { signal })
          for (let i = 0; i < 4; i++) {
            await runProbes("workload", [activeProbe])
            await delay(300, undefined, { signal })
          }
        } finally {
          gate.resolve()
        }
      }
      try {
        await wait(() => [...admitted].every(([id, inboxID]) => exitFor(id, inboxID)), "admitted prompts settle")
      } catch (error) { metrics.fail("native/prompt-terminal", { round, error: String(error) }) }
      for (const [id, inboxID] of admitted) {
        const exit = exitFor(id, inboxID)
        if (exit?.type === "session.execution.succeeded") report.load.promptsCompleted++
        else {
          quarantined.add(id)
          metrics.fail("native/prompt-terminal", { id, inboxID, round, outcome: exit?.type ?? "unobserved", error: exit?.data.error })
        }
      }
      if (!activeOnly && round === 0) {
        const issued = new Map()
        const ended = (id, attempt) => {
          const result = native.shells.get(id)?.data
          return shellSucceeded(attempt, result?.shell, result?.output)
        }
        await parallel(roots, 6, async (id, index) => {
          if (quarantined.has(id)) return
          const token = `native-scale-${index}-${randomUUID()}`
          const attempt = { token, command: `echo ${token}` }
          issued.set(id, attempt)
          try {
            await client.session.shell({ sessionID: id, command: attempt.command }, { signal })
            report.load.shellsAccepted++
          } catch (error) {
            attempt.acknowledgementError = String(error)
          }
        })
        try {
          await wait(() => [...issued].every(([id, attempt]) => ended(id, attempt)), "native shells settle", 20_000)
        } catch {
          signal.throwIfAborted()
        }
        await parallel([...issued], 6, async ([id, attempt]) => {
          let recoveredFromHistory = false, historyError
          if (!ended(id, attempt)) {
            // A lost acknowledgement is not proof the shell failed to run. Read its transcript; never replay the command.
            try {
              const { data } = await client.message.list({ sessionID: id, limit: 16, order: "desc" }, {
                signal: AbortSignal.any([signal, AbortSignal.timeout(10_000)]),
              })
              recoveredFromHistory = data.some(message => message.type === "shell" && shellSucceeded(attempt, message))
            } catch (error) { historyError = String(error) }
          }
          if (recoveredFromHistory || ended(id, attempt)) {
            report.load.shellsCompleted++
            if (attempt.acknowledgementError) {
              report.load.shellsReconciled.push({ id, error: attempt.acknowledgementError,
                evidence: recoveredFromHistory ? "native-history" : "native-event" })
            }
          } else {
            quarantined.add(id)
            metrics.fail("native/shell-terminal", { id, error: "No successful native shell result matched the issued command",
              acknowledgementError: attempt.acknowledgementError, historyError })
          }
        })
      }
      if (round < rounds - 1 && !crashed) {
        for (const [index, id] of roots.entries()) {
          if (index % 10 || crashed || quarantined.has(id)) continue
          const tree = trees[round === 0 ? 1 : 0]
          const children = [...native.children].filter(([, parent]) => parent === id).map(([child]) => child)
          const family = [id, ...children]
          report.load.movesAttempted++
          const moved = await request("between-waves", "session/move", `${base}/sessions/${id}/worktree`, {
            body: { worktreeSlug: tree.slug },
            validate: value => {
              assert.equal(value.rootSessionId, id)
              assert.equal(value.worktreeSlug, tree.slug)
              assert.equal(children.length, activeOnly ? 0 : 1, "Expected the workload's child count in the move family")
              assert.deepEqual(new Set(value.sessionIds), new Set(family))
            },
          })
          uncertainMoves.add(id)
          placements.delete(id)
          if (!moved) continue
          report.load.movesAcknowledged++
          try {
            const rows = await Promise.all(family.map(sessionID => client.session.get({ sessionID }, { signal })))
            for (const [index, row] of rows.entries()) {
              assert.equal(row.id, family[index])
              assert.equal(row.parentID ?? undefined, index ? id : undefined)
              assert.equal(locationKey(row.location), locationKey({ directory: tree.registeredDirectory }),
                `Native location of ${row.id} did not match the move destination`)
            }
            placements.set(id, locationKey(rows[0].location))
            for (const row of rows) native.locations.remember(row.id, row.location)
            uncertainMoves.delete(id)
            report.load.movesConfirmed++
          } catch (error) {
            metrics.fail("native/move-verification", { id, destination: tree.registeredDirectory, error: String(error) })
          }
        }
      }
    }
  } finally {
    sampling.abort()
    for (const result of await Promise.allSettled([resourceSampling, workloadProbes])) {
      if (result.status === "rejected") metrics.fail("probe", { error: String(result.reason) })
    }
    if (Number.isFinite(workloadStart) && !report.load.activeTraversals.some(
      traversal => traversal.complete && traversal.inFlightAtStart > 0 && traversal.verified.length > 0,
    )) metrics.fail("session/active", { phase: "workload", status: "unverified",
      error: "No complete traversal verified a busy workload root while provider traffic was in flight" })
    const cutoff = now()
    if (!activeOnly && !crashed) await sample()
    // The Rust routing budget is 60 s. Open epoch tails still unproven at the deadline are not losses.
    if (!activeOnly && !crashed && disconnect.length === subscribers) await delay(drainMs, undefined, { signal }).catch(() => {})
    const finish = now()
    native.stream.end(finish)
    for (const source of sources) source.stream.end(finish)
    measuring = false
    streams.abort()
    await Promise.allSettled([nativeTask, ...disconnect.map(stop => stop()), ...pongs])
    Object.assign(report.load, {
      roots: roots.filter(Boolean).length,
      children: native.children.size,
      providerRequests: fixture.requests.length,
      peakNativeBusy: native.peakBusy,
      retryEvents: native.retries.length,
      retries: native.retries,
      stillRetrying: [...native.retrying],
    })
    report.sse = { nativeEvents: native.events.size, nativeGaps: native.stream.gaps,
      subscribers: sources.map((source, index) => {
        const { relativeLag, ...coverage } = compareEvents(native, source, locations, cutoff, finish,
          { workloadStart, sessions: [...roots.filter(Boolean), ...native.children.keys()] })
        if (coverage.inconclusive) metrics.fail("events/coverage", { index, status: "inconclusive",
          gaps: coverage.gaps.length, unresolved: coverage.unresolved.length, unverifiedSessions: coverage.unverifiedSessions.length })
        return { ...coverage, relativeLagMs: distribution(relativeLag) }
      }) }
    if (report.load.roots !== report.count || (!activeOnly && (native.children.size !== report.count || report.load.shellsCompleted !== report.count)) ||
        report.load.promptsCompleted !== report.count * rounds || report.load.movesConfirmed !== Math.ceil(report.count / 10) * (rounds - 1)) {
      metrics.fail("workload", { error: "Some expected operations did not complete; see load counters" })
    }
  }
}

for (const count of counts) {
  const report = { count, rounds, subscribers, requestMs, failures: [], resources: [], samples: [], load: {
    promptsAccepted: 0, promptsCompleted: 0, shellsAccepted: 0, shellsCompleted: 0, shellsReconciled: [],
    movesAttempted: 0, movesAcknowledged: 0, movesConfirmed: 0,
    peakActiveIDs: 0, partialActivePages: 0, providerPeak: 0, activeTraversals: [],
  } }
  const metrics = measurement(report)
  const attempts = new Set()
  const gates = Array.from({ length: rounds }, () => ({ ...Promise.withResolvers(), arrivals: new Set() }))
  const upstreamRequests = {}
  console.error(`Native scale: ${count} roots, ${rounds} prompt waves, ${subscribers} subscribers`)
  try {
    await withCodenomadRs({
      cli, plugins: activeOnly ? undefined : "session-pruning,missions", missionsRead: !activeOnly, httpConnections,
      routeTrace: activeOnly || process.env.CNRS_SCALE_RELAY_TRACE === "1",
      prepare: async () => ({ update: "disable", snapshots: false }),
      respond(request, _kind, response) {
        const lifetime = new AbortController()
        if (response.destroyed || response.writableFinished) {
          lifetime.abort()
        } else {
          attempts.add(response)
          report.load.providerPeak = Math.max(report.load.providerPeak, attempts.size)
          response.once("finish", () => attempts.delete(response))
          response.once("close", () => { attempts.delete(response); lifetime.abort() })
        }
        return request.stream ? streamReply(request, lifetime.signal, gates) : { role: "assistant", content: "Synthetic fixture response." }
      },
      onNativeRequest(request, _response, url) {
        const route = `${request.method} ${url.pathname.replace(/\/ses_[^/]+/g, "/:session")}`
        upstreamRequests[route] = (upstreamRequests[route] ?? 0) + 1
      },
    }, async fixture => {
      try { await runCase(fixture, report, metrics, attempts, gates) }
      finally {
        if (activeOnly) {
          const stdout = fixture.serverStdout()
          const stages = Map.groupBy([...stdout.matchAll(/active-page step=([\w-]+) elapsed-ms=(\d+)/g)], row => row[1])
          report.activeStages = Object.fromEntries([...stages].map(([stage, rows]) => [stage, distribution(rows.map(row => Number(row[2])))]))
        }
        if (report.failures.length) report.serverOutput = fixture.serverOutput().slice(-8000)
        if (process.env.CNRS_SCALE_RELAY_TRACE === "1") {
          report.relayTrace = fixture.serverStdout().split(/\r?\n/).filter(line =>
            /route-trace (lane-|event |root-proof|registered-catalogue)/.test(line))
        }
      }
    })
  } catch (error) {
    metrics.fail("fixture", { error: error.stack ?? String(error) })
  }
  console.log(JSON.stringify({ ...report, elapsedMs: metrics.elapsed(), routes: metrics.summary(), upstreamRequests }))
  if (report.failures.length || report.sse?.subscribers.some(stream =>
    stream.missing.length || stream.duplicates.length)) process.exitCode = 1
}
