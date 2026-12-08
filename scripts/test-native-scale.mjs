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
import { compareEvents, locationKey, streamWindows } from "./native-scale-events.mjs"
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
const drainMs = 65_000
const httpConnections = subscribers * 2 + 5 // One stream and one pong per subscriber, four read lanes, one move.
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
  return async (phase, name, route, { body, headers, validate, deadline = AbortSignal.timeout(requestMs) } = {}) => {
    const started = performance.now()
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
  const events = new Map(), statuses = new Map(), exits = new Map(), children = new Map(), shells = new Map(), delivered = new Map()
  const executing = new Set()
  let peakBusy = 0
  return {
    events, stream: streamWindows(), statuses, exits, children, shells, delivered,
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
        const observed = events.get(id)
        if (observed) observed.times.push(at)
        else events.set(id, { id, type, sessionID, at, times: [at], created: event.created, seq: event.durable.seq,
          aggregate: event.durable.aggregateID,
          directory: locationKey(event.location ?? (["session.created", "session.moved"].includes(type) ? data.location : undefined)) })
      }
      if (type === "session.created" && data.parentID) children.set(sessionID, data.parentID)
      if (type === "session.inbox.delivered") delivered.set(data.inboxID, event)
      if (terminal.test(type)) {
        exits.set(sessionID, event)
        executing.delete(sessionID)
        statuses.delete(sessionID)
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

function assertCursor(cursor) {
  assert(typeof cursor === "string" && cursor.length > 0, "Expected a continuation cursor")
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
  const { client, fetch, signal, pid: serverPid, serverClosed } = fixture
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

  const historySessions = await seedHistory(client, [workspace.location.directory, trees[0].registeredDirectory], signal)
  const sidebar = await client.session.create({ title: "Scale sidebar reader",
    location: { directory: trees[1].registeredDirectory }, model }, { signal })
  const canaries = [...historySessions, { id: sidebar.id, directory: trees[1].registeredDirectory }]
  const locations = new Set([locationKey(workspace.location), ...trees.map(tree => locationKey({ directory: tree.registeredDirectory }))])
  const native = eventLog()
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
  const readers = new AbortController()
  const readerSignal = AbortSignal.any([signal, readers.signal])
  const tasks = []
  const pongs = new Set()
  const roots = []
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
  async function repeat(work, cadence = sampleIntervalMs) {
    while (!readerSignal.aborted && !crashed) {
      const start = performance.now()
      await work()
      await delay(Math.max(100, cadence - (performance.now() - start)), undefined, { signal: readerSignal }).catch(() => {})
    }
  }

  async function pages(read, name, route, filters, { expected = [], requireNext = false } = {}) {
    const seen = new Set()
    const remaining = new Set(expected)
    const pages = []
    let params = filters
    const deadline = filters.paginated ? AbortSignal.timeout(requestMs) : undefined
    while (params && !crashed) {
      const page = await read(seen.size ? `${name}/next` : name, `${route}?${query(params)}`, { deadline, validate: page => {
        if (filters.paginated) {
          assert(page.data && typeof page.data === "object" && !Array.isArray(page.data), "Expected an active session map")
          assert.equal(page.paginated, true, "Expected paginated active sessions")
          if (page.nextCursor != null) assertCursor(page.nextCursor)
        } else {
          assert(Array.isArray(page.data) && page.data.every(row => typeof row?.id === "string"), "Expected session rows")
          assert(page.cursor && typeof page.cursor === "object" && !Array.isArray(page.cursor), "Expected a session list cursor envelope")
          if (page.cursor.next != null || (requireNext && !seen.size)) assertCursor(page.cursor.next)
          for (const row of page.data) remaining.delete(row.id)
          if (!page.cursor.next) assert.equal(remaining.size, 0, "Completed session list omitted fixture conversations")
        }
      } })
      if (!page) break
      pages.push(page)
      const cursor = filters.paginated ? page.nextCursor : page.cursor.next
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

  let historySelection = 0, treeSelection = 0
  const historyHeaders = { "x-codenomad-user-files": "reference-v1", "x-codenomad-media": "deferred" }
  const history = (read, id, target, name, expected, older) => read(name, `${base}/session-history/window`, {
    body: { sessionID: id, target }, headers: historyHeaders,
    validate: page => {
      assert.equal(page.status, "window")
      assertMessages(page.messages, expected)
      if (older) assert.deepEqual(page.older, older, "Expected the older history continuation")
    },
  })
  const probes = [
    async read => {
      const active = await pages(read, "session/active", `${api}/session/active`, { paginated: 1 })
      // Pages are separate snapshots: a single page is a lower bound on concurrent activity.
      report.load.peakActiveIDs = Math.max(report.load.peakActiveIDs, ...active.map(page => Object.keys(page.data ?? {}).length))
      report.load.partialActivePages += active.filter(page => page.incomplete).length
    },
    async read => {
      await pages(read, "session/list", `${api}/session`, { project: project.id, limit: 32, order: "desc" }, {
        expected: canaries.map(session => session.id), requireNext: roots.length + canaries.length > 32,
      })
      const directory = trees[treeSelection++ % trees.length].registeredDirectory
      await pages(read, "session/linked", `${api}/session`, { directory, parentID: "null", limit: 32, order: "desc" }, {
        expected: canaries.filter(session => session.directory === directory).map(session => session.id),
      })
    },
    async read => {
      const { id, older, latest, earlier, first, next } = historySessions[historySelection++ % historySessions.length]
      const page = await history(read, id, { kind: "latest" }, "history/window", latest, older)
      await history(read, id, page?.older ?? older, "history/window/older", earlier)
      const route = `${api}/session/${id}/message`
      const nativePage = await read("history/native-page", `${route}?limit=4&order=desc`, { headers: historyHeaders,
        validate: page => { assertMessages(page.data, first.data); assertCursor(page.cursor?.next) },
      })
      await read("history/native-page/next", `${route}?${query({ cursor: nativePage?.cursor.next ?? first.cursor.next, limit: 4 })}`, {
        headers: historyHeaders, validate: page => assertMessages(page.data, next.data),
      })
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
      let pongPending = false
      try {
        disconnect.push(await sseReader(async (route, init) => {
          const response = await fetch(route, init)
          metrics.record("events/SSE", response.status, performance.now() - started, "setup")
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
        const { id } = await client.session.create({
          title: `Scale root ${index}`, location: { directory: tree.registeredDirectory }, model,
        }, { signal })
        roots[index] = id
      } catch (error) { metrics.fail("native/create", { index, error: String(error) }) }
    })
    assert.equal(roots.filter(Boolean).length, report.count, "All root conversations must be created before the load starts")
    for (let i = 0; i < 3; i++) await Promise.all(runProbes("idle").map(probe => probe()))
    await sample()
    workloadStart = now()
    // Bulk writes use the direct fixture client; the CodeNomad pool reserves room for pongs.
    tasks.push(repeat(sample, 2_000), ...runProbes("load").map(probe => repeat(probe)))
    const quarantined = new Set()
    for (const [round, gate] of gates.entries()) {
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
      try {
        await wait(() => gate.arrivals.size >= admitted.size, "admitted prompts reach the fake model", 20_000)
      } catch (error) { metrics.fail("native/provider-arrivals", { round, expected: admitted.size, actual: gate.arrivals.size, error: String(error) }) }
      report.load.waveArrivals.push(gate.arrivals.size)
      await delay(5_000, undefined, { signal })
      gate.resolve()
      const exitFor = (id, inboxID) => {
        const delivered = native.delivered.get(inboxID)
        const exit = native.exits.get(id)
        if (delivered?.data.sessionID === id && exit?.durable?.seq > delivered.durable?.seq) return exit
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
      if (round === 0) {
        await parallel(roots, 6, async (id, index) => {
          if (quarantined.has(id)) return
          const token = `native-scale-${index}`
          try {
            await client.session.shell({ sessionID: id, command: `echo ${token}` }, { signal })
            report.load.shellsAccepted++
          } catch (error) {
            quarantined.add(id)
            metrics.fail("native/shell", { id, error: String(error) })
          }
        })
        try {
          await wait(() => native.shells.size >= report.load.shellsAccepted, "native shells settle", 20_000)
        } catch (error) { metrics.fail("native/shell-terminal", { error: String(error) }) }
        report.load.shellsCompleted = roots.filter((id, index) =>
          native.shells.get(id)?.data.output?.output?.includes(`native-scale-${index}`)).length
        for (const id of roots) if (!native.shells.has(id)) quarantined.add(id)
      }
      if (round < rounds - 1 && !crashed) {
        for (const [index, id] of roots.entries()) {
          if (index % 10 || crashed || quarantined.has(id)) continue
          const tree = trees[round === 0 ? 1 : 0]
          const children = [...native.children].filter(([, parent]) => parent === id).map(([child]) => child)
          const family = [id, ...children]
          report.load.movesAttempted++
          const moved = await request("load", "session/move", `${base}/sessions/${id}/worktree`, {
            body: { worktreeSlug: tree.slug },
            validate: value => {
              assert.equal(value.rootSessionId, id)
              assert.equal(value.worktreeSlug, tree.slug)
              assert.equal(children.length, 1, "Expected the workload's child in the move family")
              assert.deepEqual(new Set(value.sessionIds), new Set(family))
            },
          })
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
            report.load.movesConfirmed++
          } catch (error) {
            metrics.fail("native/move-verification", { id, destination: tree.registeredDirectory, error: String(error) })
          }
        }
      }
    }
  } finally {
    for (const gate of gates) gate.resolve()
    readers.abort()
    for (const task of await Promise.allSettled(tasks)) {
      if (task.status === "rejected") metrics.fail("probe", { error: String(task.reason) })
    }
    const cutoff = now()
    if (!crashed) await sample()
    // The Rust routing budget is 60 s. Open epoch tails still unproven at the deadline are not losses.
    if (!crashed && disconnect.length === subscribers) await delay(drainMs, undefined, { signal }).catch(() => {})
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
      retryEvents: [...native.events.values()].filter(event => event.type === "session.retry.scheduled").length,
      stillRetrying: [...native.statuses].filter(([, status]) => status === "retry").map(([id]) => id),
    })
    report.sse = { nativeEvents: native.events.size, nativeGaps: native.stream.gaps,
      subscribers: sources.map((source, index) => {
        const { relativeLag, ...coverage } = compareEvents(native, source, locations, cutoff, finish,
          { workloadStart, sessions: [...roots.filter(Boolean), ...native.children.keys()] })
        if (coverage.inconclusive) metrics.fail("events/coverage", { index, status: "inconclusive",
          gaps: coverage.gaps.length, unresolved: coverage.unresolved.length, unverifiedSessions: coverage.unverifiedSessions.length })
        return { ...coverage, relativeLagMs: distribution(relativeLag) }
      }) }
    if (report.load.roots !== report.count || native.children.size !== report.count || report.load.shellsCompleted !== report.count ||
        report.load.promptsCompleted !== report.count * rounds || report.load.movesConfirmed !== Math.ceil(report.count / 10) * 2) {
      metrics.fail("workload", { error: "Some expected operations did not complete; see load counters" })
    }
  }
}

for (const count of counts) {
  const report = { count, rounds, subscribers, requestMs, sampleIntervalMs, failures: [], resources: [], load: {
    promptsAccepted: 0, promptsCompleted: 0, shellsAccepted: 0, shellsCompleted: 0,
    movesAttempted: 0, movesAcknowledged: 0, movesConfirmed: 0,
    peakActiveIDs: 0, partialActivePages: 0, waveArrivals: [],
  } }
  const metrics = measurement(report)
  const gates = Array.from({ length: rounds }, () => ({ ...Promise.withResolvers(), arrivals: new Set() }))
  const upstreamRequests = {}
  console.error(`Native scale: ${count} roots, ${rounds} prompt waves, ${subscribers} subscribers`)
  try {
    await withCodenomadRs({
      cli, plugins: "session-pruning,missions", missionsRead: true, httpConnections,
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
  if (report.failures.length || report.sse?.subscribers.some(stream =>
    stream.missing.length || stream.duplicates.length)) process.exitCode = 1
}
