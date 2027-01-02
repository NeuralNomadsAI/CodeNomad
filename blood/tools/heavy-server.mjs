// What heavy-server.ps1 does to a server, from outside, in the profile try.ps1 made: see there.
import fs from "node:fs"
import http from "node:http"
import path from "node:path"
import { spawn } from "node:child_process"
import { createInterface } from "node:readline"
import { setTimeout as sleep } from "node:timers/promises"

const { CN_MODE: mode, CN_BLOOD: blood, CN_RUST: rust, CN_OUT: out, CN_TOOLS: tools } = process.env
const number = (name, usual) => Number(process.env[name] || usual)
const root = process.cwd()
// try.ps1 writes it just after starting this program.
const trialFile = path.join(root, "try.json")
for (let i = 0; i < 300 && !fs.existsSync(trialFile); i++) await sleep(200)
await sleep(500)
const trial = JSON.parse(fs.readFileSync(trialFile, "utf8"))
const repo = trial.repository
const service = JSON.parse(fs.readFileSync(path.join(process.env.XDG_STATE_HOME, "opencode", "service.json"), "utf8"))
const daemon = { url: service.url.replace(/\/$/, ""), authorization: `Basic ${Buffer.from(`opencode:${service.password}`).toString("base64")}` }
const folders = [repo, ...fs.readdirSync(root).filter((n) => n.startsWith("project-")).map((n) => path.join(root, n))]
const results = {}
const logFile = path.join(out, `${mode}.txt`)
fs.writeFileSync(logFile, "")
const say = (...words) => { const line = words.map((w) => (typeof w === "string" ? w : JSON.stringify(w))).join(" "); fs.appendFileSync(logFile, line + "\n") }
const keep = () => fs.writeFileSync(path.join(out, `${mode}.json`), JSON.stringify(results, null, 1))
const median = (list) => [...list].sort((a, b) => a - b)[list.length >> 1]
const failures = []
const fault = (what) => { failures.push(what); if (failures.length <= 200) say("FAULT", what) }

// ---- Processes, read by one PowerShell that stays.
const helper = spawn("pwsh", ["-NoProfile", "-File", path.join(tools, "heavy-server-meter.ps1")], { windowsHide: true, stdio: ["pipe", "pipe", "inherit"] })
const replies = []
createInterface({ input: helper.stdout }).on("line", (line) => replies.shift()?.(line))
const meter = (order) => new Promise((done) => { replies.push(done); helper.stdin.write(order + "\n") })
/** { cpu (ms), private, ram (MB), handles, threads } */
const sample = async (pid) => JSON.parse(await meter(`read ${pid}`))

// ---- Servers
const freePort = () => new Promise((done) => { const s = http.createServer().listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => done(port)) }) })
const data = (name) => path.join(root, name, "server")
class Server {
  constructor(name, exe) { Object.assign(this, { name, exe, log: fs.openSync(path.join(out, `${mode}-${name}.log`), "a") }) }
  async start() {
    this.port ??= await freePort()
    this.url = `http://127.0.0.1:${this.port}`
    fs.mkdirSync(data(this.name), { recursive: true })
    const began = performance.now()
    this.child = spawn(this.exe, ["serve", "--config", path.join(data(this.name), "config.json"), "--https=false", "--http=true", "--http-port", `${this.port}`, "--workspace-root", root],
      { cwd: root, windowsHide: true, stdio: ["pipe", this.log, this.log], env: { ...process.env, CODENOMAD_SERVER_PASSWORD: "trial" } })
    this.gone = new Promise((done) => this.child.once("exit", (code) => { this.ended = true; done(code) }))
    this.ended = false
    this.pid = this.child.pid
    for (;;) {
      if (this.ended) throw Error(`${this.name} ended while starting`)
      if (performance.now() - began > 60_000) throw Error(`${this.name} never answered`)
      try { await fetch(`${this.url}/api/auth/status`, { signal: AbortSignal.timeout(2000) }); break } catch { await sleep(5) }
    }
    const answered = performance.now() - began
    const login = await fetch(`${this.url}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: "codenomad", password: "trial" }) })
    if (!login.ok) throw Error(`${this.name} refused the sign-in: ${login.status} ${await login.text()}`)
    this.cookie = login.headers.get("set-cookie").split(";")[0]
    return answered
  }
  async ask(route, { method = "GET", body, timeout = 120_000 } = {}) {
    const r = await fetch(`${this.url}/${route}`, { method, signal: AbortSignal.timeout(timeout), headers: { cookie: this.cookie, ...(body !== undefined && { "content-type": "application/json" }) }, body: body === undefined ? undefined : JSON.stringify(body) })
    const text = await r.text()
    return { status: r.status, text, get json() { return JSON.parse(text) } }
  }
  async good(route, more) {
    const r = await this.ask(route, more)
    if (r.status >= 300) throw Error(`${this.name} ${more?.method ?? "GET"} ${route.slice(0, 120)}: ${r.status} ${r.text.slice(0, 300)}`)
    return r
  }
  async open(list = folders) {
    this.tabs = []
    for (const folder of list) this.tabs.push((await this.good("api/workspaces", { method: "POST", body: { path: folder } })).json.id)
    this.w = this.tabs[0]
  }
  /** The Missions open after the rest: until they answer. */
  async missions() { const from = performance.now(); while ((await this.ask(`api/workspaces/${this.w}/missions/v3/summaries`)).status === 503 && performance.now() - from < 60_000) await sleep(20); return performance.now() - from }
  /** As the application stops it. */
  async stop() { this.child.stdin.write("codenomad:shutdown\n"); const code = await Promise.race([this.gone, sleep(20_000, "late")]); if (code === "late") { fault(`${this.name} did not stop`); await this.kill() } }
  async kill() { this.child.kill("SIGKILL"); await this.gone }
}
const opencode = async (route, method = "GET", body) => {
  const r = await fetch(daemon.url + route, { method, headers: { authorization: daemon.authorization, "content-type": "application/json" }, body: body && JSON.stringify(body) })
  const text = await r.text()
  if (!r.ok) throw Error(`OpenCode ${method} ${route}: ${r.status} ${text.slice(0, 200)}`)
  return text ? JSON.parse(text) : undefined
}
const q = (o) => new URLSearchParams(o).toString()

// ---- 1. The same reads on both servers
const MISSIONS = 300
/** Finished Missions as the server itself writes them: one is run, then copied under other names. */
async function fillMissions(server) {
  const { json } = await server.good(`api/workspaces/${server.w}/missions/v3`, { method: "POST", body: { title: "Trial", objective: "A mission to survey the repository", profiles: { coordinator: { model: { providerID: "trial", id: "trial" } } }, start: true, requestId: "scale-1" } })
  const id = json.mission?.id ?? json.id ?? json.missionID
  const from = Date.now()
  for (let status; status !== "completed"; ) {
    await sleep(1000)
    const now = (await server.good(`api/workspaces/${server.w}/missions/v3/${id}`)).json
    status = now.mission?.status ?? now.status
    if (Date.now() - from > 240_000) { say("the Mission stayed", status); break }
  }
  await server.stop()
  const { DatabaseSync } = await import("node:sqlite")
  const file = path.join(data(server.name), "missions.sqlite")
  const db = new DatabaseSync(file)
  const all = (table, where, ...args) => db.prepare(`select * from ${table} where ${where}`).all(...args)
  const insert = (table, row) => db.prepare(`insert into ${table} (${Object.keys(row)}) values (${Object.keys(row).map(() => "?")})`).run(...Object.values(row))
  const mission = all("mission", "id=?", id)[0], steps = all("step", "mission=?", id), passes = all("pass", "mission=?", id)
  const named = (old, i) => old.slice(0, -4) + String(i).padStart(4, "0")
  db.exec("begin")
  for (let i = 1; i < MISSIONS; i++) {
    const at = i * 3600_000
    insert("mission", { ...mission, id: named(mission.id, i), title: `Trial ${i}`, created: mission.created - at, updated: mission.updated - at })
    for (const s of steps) insert("step", { ...s, mission: named(mission.id, i), at: s.at - at })
    for (const p of passes) {
      insert("pass", { ...p, id: named(p.id, i), mission: named(mission.id, i) })
      for (const { id: _, ...a } of all("attempt", "pass=?", p.id)) insert("attempt", { ...a, pass: named(p.id, i) })
      for (const t of all("turn", "pass=?", p.id)) insert("turn", { ...t, message: `${t.message}${i}`, pass: named(p.id, i) })
    }
  }
  db.exec("commit")
  db.exec("pragma wal_checkpoint(truncate)")
  db.close()
  return file
}

const sampled = (process.env.CN_SAMPLE ?? "").split(",").filter(Boolean)
async function readAll(server, round) {
  const rows = {}
  const time = async (what, work) => {
    const [mine, theirs] = [await sample(server.pid), await sample(trial.opencode)]
    const began = performance.now()
    let note
    try { note = await work() } catch (e) { note = `FAILED ${e.message}`; fault(`${server.name} ${what}: ${e.message}`) }
    const took = performance.now() - began
    const [after, last] = [await sample(server.pid), await sample(trial.opencode)]
    rows[what] = { ms: +took.toFixed(1), cpu: Math.round(after.cpu - mine.cpu), opencode: Math.round(last.cpu - theirs.cpu), private: after.private, ram: after.ram, note }
    say(round, server.name.padEnd(5), what.padEnd(34), rows[what])
    if (sampled.some((words) => what.includes(words))) {
      const file = path.join(out, `sample-${server.name}-${what.replace(/[^a-z]+/gi, "-")}.txt`)
      const sampler = spawn("pwsh", ["-NoProfile", "-File", path.join(tools, "sample.ps1"), `${server.pid}`, "-Seconds", "12", "-Out", file], { windowsHide: true, stdio: "ignore" })
      let on = true; const end = new Promise((done) => sampler.once("exit", () => { on = false; done() }))
      while (on) await work().catch((e) => { on = false; say("while sampled:", e.message) })
      await end
    }
  }
  rows["process to first answer"] = { ms: +(await server.start()).toFixed(1) }
  await time("open the ten projects", () => server.open())
  await time("then until the Missions are open", async () => void (await server.missions()))
  const w = server.w, native = `workspaces/${w}/instance/api`, page = { limit: 200, order: "desc" }
  let project
  await time("first page of the list", async () => {
    const { data } = (await server.good(`${native}/session?${q({ directory: repo, parentID: "null", ...page })}`)).json
    project = data[0].projectID
    return `${data.length} sessions`
  })
  await time("all sessions, 200 a page", async () => {
    let n = 0, pages = 0
    for (let cursor, first = true; first || cursor; first = false) {
      const { data, cursor: at } = (await server.good(`${native}/session?${q(cursor ? { cursor, limit: 200 } : { project, ...page })}`)).json
      n += data.length; pages++; cursor = at?.next
    }
    return `${n} in ${pages} pages`
  })
  let checkouts = []
  await time("worktrees, first", async () => { const { worktrees } = (await server.good(`api/workspaces/${w}/worktrees`)).json; checkouts = worktrees.map((t) => t.serviceDirectory ?? t.directory); return `${worktrees.length}` })
  await time("worktrees, again", async () => `${(await server.good(`api/workspaces/${w}/worktrees`)).json.worktrees.length}`)
  await time("worktrees, asked afresh", async () => `${(await server.good(`api/workspaces/${w}/worktrees?fresh=true`)).json.worktrees.length}`)
  for (const turn of ["first", "again"]) await time(`pending requests, 212 folders, ${turn}`, async () => {
    const states = {}
    for (let i = 0; i < checkouts.length; i += 16) {
      const r = (await server.good(`api/workspaces/${w}/pending-requests?${checkouts.slice(i, i + 16).map((d) => q({ directories: d })).join("&")}`)).json
      for (const d of r.directories) states[d.status] = (states[d.status] ?? 0) + 1
    }
    return JSON.stringify(states)
  })
  await time("Missions: summaries", async () => `${(await server.good(`api/workspaces/${w}/missions/v3/summaries`)).json.missions.length}`)
  await time("Missions: list", async () => `${(await server.good(`api/workspaces/${w}/missions/v3`)).text.length} bytes`)
  const search = (route, body, pages) => async () => {
    let hits = 0, n = 0, cursor
    do {
      const r = (await server.good(`api/workspaces/${w}/session-history/${route}`, { method: "POST", body: { ...body, ...(cursor && { cursor }) } })).json
      if (r.status === "blocked") throw Error(`blocked: ${r.reason}`)
      hits += r.hits.length; n++; cursor = r.cursor
    } while (cursor && n < pages)
    return `${hits} hits, ${n} requests${cursor ? ", more left" : ""}`
  }
  await time("search the project, common words", search("ranked", { version: 1, query: "stale height" }, 1))
  await time("search the project, absent word", search("ranked", { version: 1, query: "zephyrquartz" }, 1))
  await time("search literally, common words", search("query", { query: "stale height" }, 1))
  await time("search literally, absent word", search("query", { query: "zephyrquartz" }, 20))
  const heavy = (await server.good(`${native}/session?${q({ directory: repo, search: "Heavy conversation", limit: 5 })}`)).json.data.find((s) => s.title === "Heavy conversation")
  await time("window on the heavy conversation", async () => `${(await server.good(`api/workspaces/${w}/session-history/window`, { method: "POST", body: { sessionID: heavy.id, target: { kind: "latest" } } })).text.length} bytes`)
  await time("outline of the heavy conversation", async () => `${(await server.good(`api/workspaces/${w}/session-history/outline`, { method: "POST", body: { sessionID: heavy.id } })).text.length} bytes`)
  await time("30 seconds at rest", () => sleep(30_000, ""))
  const s = await sample(server.pid)
  say(round, server.name, "at the end", s)
  rows.end = s
  await server.stop()
  return rows
}

async function scale() {
  const servers = { rust: new Server("rust", rust), blood: new Server("blood", blood) }
  await servers.rust.start(); await servers.rust.open([repo]); await servers.rust.missions()
  const made = await fillMissions(servers.rust)
  fs.mkdirSync(data("blood"), { recursive: true }); fs.copyFileSync(made, path.join(data("blood"), "missions.sqlite"))
  // The others can start nothing meanwhile: five minutes at most, then fifteen for them.
  const HELD = 300_000, FREE = 900_000
  let since = 0, guard, longest = 0
  const leave = async () => { clearTimeout(guard); if (since) { since = 0; await meter("release") } }
  const take = async () => {
    if (process.env.CN_SMALL || (since && Date.now() - since + longest < HELD)) return
    if (since) { await leave(); await sleep(FREE) }
    say("builds still running when the machine was taken:", await meter("quiet")); since = Date.now()
    guard = setTimeout(() => { say("the machine was given back during what follows"); void leave() }, HELD)
  }
  const rounds = number("CN_ROUNDS", 5)
  const all = { rust: [], blood: [] }
  try {
    // The first round warms OpenCode and both profiles up, and is not counted.
    for (let r = 0; r <= rounds; r++) {
      if (r) await take()
      const began = Date.now()
      for (const name of r % 2 ? ["blood", "rust"] : ["rust", "blood"]) { const rows = await readAll(servers[name], r); if (r) all[name].push(rows) }
      longest = Math.max(longest, Date.now() - began)
    }
  } finally { await leave() }
  results.rounds = all
  if (!rounds) return
  say("\n" + "median of".padEnd(36), `${rounds} rounds: Rust ms (cpu) | Blood ms (cpu) | ratio | OpenCode cpu, Rust then Blood`)
  for (const what of Object.keys(all.rust[0])) {
    const of = (name, key) => median(all[name].map((r) => r[what]?.[key] ?? NaN))
    if (what === "end") { for (const key of Object.keys(all.rust[0].end)) say(`at the end: ${key}`.padEnd(36), of("rust", key), "|", of("blood", key)); continue }
    say(what.padEnd(36), `${of("rust", "ms")} (${of("rust", "cpu")}) | ${of("blood", "ms")} (${of("blood", "cpu")}) | ${(of("blood", "ms") / of("rust", "ms")).toFixed(2)} | ${of("rust", "opencode")}, ${of("blood", "opencode")} | ${all.blood[0][what].note ?? ""} | ${all.rust[0][what].note ?? ""}`)
  }
}

// ---- 2. Two hours of streaming
/** Reads server-sent events; `onEvent` gets each parsed one. */
function follow(url, headers, onEvent, onEnd) {
  let rest = ""
  const request = http.get(url, { headers, agent: false }, (r) => {
    r.setEncoding("utf8")
    request.status = r.statusCode
    r.on("data", (d) => {
      rest += d
      const blocks = rest.split("\n\n"); rest = blocks.pop()
      for (const block of blocks) {
        const text = block.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trimStart()).join("\n")
        const kind = /^event: ?(.*)$/m.exec(block)?.[1] ?? ""
        if (text) onEvent(JSON.parse(text), kind)
      }
    })
    r.on("close", () => onEnd?.())
    r.on("error", () => {})
  })
  request.on("error", () => onEnd?.())
  return request
}
/** Some events carry an object there: compared by what it holds. */
const textOf = (e) => { const text = e.data?.delta ?? e.data?.text; return typeof text === "object" ? JSON.stringify(text) : text }

async function endure() {
  const minutes = number("CN_MINUTES", 120)
  const server = new Server("blood", process.env.CN_ONLY || blood)
  await server.start(); await server.open()
  const sessions = new Map()
  const trees = (await server.good(`api/workspaces/${server.w}/worktrees`)).json.worktrees.map((t) => t.serviceDirectory ?? t.directory)
  for (let i = 0; i < 10; i++) { const { data } = await opencode("/api/session", "POST", { title: `Endurance ${i}`, location: { directory: i < 4 ? repo : trees[i] ?? repo } }); sessions.set(data.id, { turns: 0 }) }
  // What OpenCode itself says, in order, for each of those conversations.
  const said = new Map([...sessions.keys()].map((id) => [id, { from: 0, list: [] }]))
  let heard = 0, over = false
  const source = follow(`${daemon.url}/api/event`, { authorization: daemon.authorization }, (e) => { const s = said.get(e.data?.sessionID); if (s && e.id) { s.list.push({ id: e.id, type: e.type, text: textOf(e), at: Date.now() }); heard++ } }, () => { if (!over) fault("the reference stream ended") })
  await sleep(2000)

  const kinds = {}
  const clients = Array.from({ length: 4 }, (_, n) => ({ n, connects: 0, events: 0, resyncs: 0, folded: 0, missed: 0, doubled: 0 }))
  const connect = (c) => {
    c.connects++; c.queues = new Map(); c.seen = new Map(); c.next = new Map(); c.on = true
    const connectionId = `${c.connects}`, clientId = `endure-${c.n}`
    const mine = c.request = follow(`${server.url}/api/events?${q({ clientId, connectionId })}`, { cookie: server.cookie }, (m, kind) => {
      if (kind === "codenomad.client.ping") return void server.ask("api/client-connections/pong", { method: "POST", body: { clientId, connectionId } }).then((r) => { if (r.status !== 204 && c.on && c.request === mine) fault(`pong ${r.status}`) }, () => {})
      const e = m.event ?? m
      if (m.type === "instance.eventStatus") { c.statuses = (c.statuses ?? 0) + 1; if (m.status !== "connected") { c.resyncs++; if (m.status === "error" && !c.n && m.instanceId === server.w) say(new Date().toTimeString().slice(0, 8), "the server lost OpenCode's events:", m.reason) } }
      if (!kinds[m.type]) { kinds[m.type] = 0; say("first", m.type, JSON.stringify(m).slice(0, 300)) }
      kinds[m.type]++
      if (!e?.id || !said.has(e.data?.sessionID)) return
      // Each tab showing the conversation's folder is told: count one.
      if (m.instanceId && m.instanceId !== server.w) return
      c.events++
      if (!c.queues.has(e.data.sessionID)) c.queues.set(e.data.sessionID, [])
      c.queues.get(e.data.sessionID).push({ id: e.id, type: e.type, text: textOf(e) })
    }, () => { if (c.on && c.request === mine) { fault(`client ${c.n} was cut`); c.on = false } })
  }
  /** Sets what a client got against what OpenCode said: the same events, each once, in order. Text waiting for a slow reader may come joined. */
  const settle = (c, final) => {
    for (const [session, queue] of c.queues) {
      const { from, list } = said.get(session)
      let at = c.next.get(session), used = 0
      for (const e of queue) {
        if (at === undefined) { const i = list.findIndex((x) => x.id === e.id); if (i < 0) { if (final) fault(`client ${c.n} got ${e.type} OpenCode never said`); break } at = from + i }
        let here = list[at - from]
        if (!here) break
        if (here.id !== e.id) {
          const later = list.findIndex((x, i) => i >= at - from && x.id === e.id)
          if (later < 0) {
            if (list.slice(0, at - from).some((x) => x.id === e.id)) { c.doubled++; fault(`client ${c.n}: ${e.type} ${e.id} twice`); used++; continue }
            if (!final && Date.now() - list.at(-1).at < 10_000) break
            fault(`client ${c.n}: ${e.type} ${e.id} unknown`); used++; continue
          }
          const gone = list.slice(at - from, later)
          c.missed += gone.length; fault(`client ${c.n} missed ${gone.length}: ${[...new Set(gone.map((x) => x.type))]}`)
          at = from + later; here = list[later]
        }
        at++; used++
        if (e.text !== undefined && here.text !== undefined && e.text.length > here.text.length) {
          let joined = here.text, next = at
          while (joined.length < e.text.length && list[next - from]?.type === here.type) { joined += list[next - from].text; next++ }
          // The window may hear the last words before the reference does.
          if (joined.length < e.text.length && next - from >= list.length && !final) { at--; used--; break }
          c.folded += next - at; at = next
          if (joined !== e.text) fault(`client ${c.n}: joined text differs at ${e.id}: got ${JSON.stringify(e.text.slice(0, 160))}, said ${JSON.stringify(list.slice(at - from - 12, at - from + 3).map((x) => x.text))}`)
        } else if (e.text !== here.text) fault(`client ${c.n}: ${e.type} text differs, ${e.text?.length} instead of ${here.text?.length}: ${JSON.stringify(e.text)?.slice(0, 80)} | ${JSON.stringify(here.text)?.slice(0, 80)}`)
      }
      queue.splice(0, used)
      if (at !== undefined) c.next.set(session, at)
    }
  }
  clients.forEach(connect)
  await sleep(2000)

  const until = Date.now() + minutes * 60_000
  const typing = [...sessions].map(async ([id, s], i) => {
    await sleep(i * 700)
    while (Date.now() < until) {
      await opencode(`/api/session/${id}/prompt`, "POST", { text: s.turns % 5 === 4 ? "long answer" : "long slow answer" }).catch((e) => fault(`prompt: ${e.message}`))
      s.turns++
      await sleep(1500)
      while (Date.now() < until + 90_000) { const active = (await opencode("/api/session/active").catch(() => undefined))?.data ?? {}; if (!active[id]) break; await sleep(1000) }
    }
  })
  // Two windows stay; two leave for 5 to 60 seconds every 1 to 4 minutes, one of them without a word.
  const moving = [2, 3].map(async (n) => {
    const c = clients[n]
    while (Date.now() < until) {
      await sleep(60_000 + Math.random() * 180_000)
      await sleep(1500); settle(c, false); c.on = false; c.request.destroy()
      await sleep(5_000 + Math.random() * 55_000)
      if (Date.now() < until) connect(c)
    }
  })
  // The reads windows make meanwhile.
  const reading = (async () => {
    for (let i = 0; Date.now() < until; i++) {
      const routes = [`workspaces/${server.w}/instance/api/session?${q({ directory: repo, parentID: "null", limit: 200, order: "desc" })}`, `api/workspaces/${server.w}/worktrees`, `api/workspaces/${server.w}/pending-requests?${q({ directories: repo })}`, `api/workspaces/${server.w}/missions/v3/summaries`, "api/storage/state/ui", `workspaces/${server.w}/instance/api/session/${[...sessions.keys()][i % 10]}/message?limit=50`]
      const r = await server.ask(routes[i % routes.length]).catch((e) => ({ status: e.name }))
      if (r.status !== 200) fault(`read ${routes[i % routes.length].slice(0, 90)}: ${r.status}`)
      await sleep(1000)
    }
  })()
  const track = results.track = []
  // CN_SQUEEZE=3-8 leaves the server one processor between those minutes, as a PC full of builds does.
  const [tight, loose] = (process.env.CN_SQUEEZE ?? "").split("-").map(Number)
  const cores = (mask) => { say("processors of the server:", mask); spawn("pwsh", ["-NoProfile", "-Command", `(Get-Process -Id ${server.pid}).ProcessorAffinity = [IntPtr]${mask}L`], { windowsHide: true, stdio: "ignore" }) }
  for (let minute = 0; Date.now() < until; minute++) {
    const s = await sample(server.pid)
    if (server.ended) { fault("the server ended"); break }
    if (s.cpu === track.at(-1)?.cpu) fault("the server stood still for a minute: something suspended it, or it is stuck")
    if (minute === tight) cores("0x10000"); if (minute === loose) cores("0xFFFF0000")
    track.push({ minute, ...s }); if (minute % 5 === 0) say(minute, await meter("load"), s, "heard", heard, clients.map((c) => `${c.events}/${c.connects}`)); keep()
    for (let i = 0; i < 60 && Date.now() < until; i++) {
      await sleep(1000); for (const c of clients) if (c.on) settle(c, false)
      // Older ones are settled by everyone connected.
      for (const [id, s] of said) { const least = Math.min(...clients.filter((c) => c.on).map((c) => c.next.get(id) ?? s.from), s.from + s.list.length - 3000); if (least - s.from > 1000) { s.list.splice(0, least - s.from); s.from = least } }
    }
  }
  await Promise.all([...typing, reading]); await sleep(5000)
  for (const c of clients) { if (c.on) settle(c, true); for (const [id, left] of c.on ? c.queues : []) if (left.length) fault(`client ${c.n}: ${left.length} left unmatched in ${id}`) }
  for (const c of clients.slice(0, 2)) for (const [id, s] of said) { const at = c.next.get(id) ?? 0; if (at !== s.from + s.list.length) { c.missed += s.from + s.list.length - at; fault(`client ${c.n} never got the last ${s.from + s.list.length - at} of ${id}`) } }
  say("turns", [...sessions.values()].reduce((n, s) => n + s.turns, 0), "events said", heard, "kinds", kinds)
  for (const c of clients) { c.on = false; say({ client: c.n, connects: c.connects, events: c.events, missed: c.missed, doubled: c.doubled, folded: c.folded, resyncs: c.resyncs }); c.request.destroy() }
  await sleep(30_000)
  const s = await sample(server.pid); track.push({ minute: "after", ...s }); say("thirty seconds after everyone left", s)
  const mean = (list, key) => Math.round(list.reduce((n, x) => n + x[key], 0) / list.length)
  const timed = track.filter((x) => typeof x.minute === "number"), part = Math.max(1, Math.floor(timed.length / 6))
  for (const key of ["private", "ram", "handles", "threads"]) say(key, "by sixths of the run:", Array.from({ length: 6 }, (_, i) => mean(timed.slice(i * part, (i + 1) * part).length ? timed.slice(i * part, (i + 1) * part) : timed.slice(-1), key)))
  // A place held by a task that never ended would be missing here.
  await crowdOf(server, 250, "after the endurance")
  over = true; source.destroy(); void moving
  await server.stop()
}

// ---- 3. Killed while it writes
async function kills() {
  const times = number("CN_KILLS", 30)
  const server = new Server("blood", blood), dir = data("blood")
  await server.start(); await server.open([repo]); await server.missions()
  const sessions = (await server.good(`workspaces/${server.w}/instance/api/session?${q({ directory: repo, parentID: "null", limit: 50 })}`)).json.data.map((s) => s.id)
  const missions = []
  for (let i = 0; i < 2; i++) { const r = (await server.good(`api/workspaces/${server.w}/missions/v3`, { method: "POST", body: { title: "0", objective: "Kept", profiles: { coordinator: { model: { providerID: "trial", id: "trial" } } }, start: false, requestId: `kill-${i}` } })).json; missions.push(r.mission?.id ?? r.id ?? r.missionID) }
  // Each writer puts growing numbers in one place. Once answered a number is owed: afterwards a smaller one is a loss.
  const at = (o, ...keys) => keys.reduce((v, k) => v?.[k], o)
  const writers = [
    { name: "config.yaml", write: (n) => ["api/storage/config/ui", "PATCH", { trialCount: n, trialText: "x".repeat(n % 7 * 900) }], read: async () => (await server.good("api/storage/config/ui")).json.trialCount },
    { name: "state.yaml", write: (n) => ["api/storage/state/ui", "PATCH", { trialCount: n }], read: async () => (await server.good("api/storage/state/ui")).json.trialCount },
    { name: "state.yaml, second window", write: (n) => ["api/storage/state/ui", "PATCH", { trialOther: n }], read: async () => (await server.good("api/storage/state/ui")).json.trialOther },
    ...missions.map((id, i) => ({ name: `Mission ${i}`, write: (n) => [`api/workspaces/${server.w}/missions/v3/${id}`, "PATCH", { title: `${n}` }], read: async () => { const r = (await server.good(`api/workspaces/${server.w}/missions/v3/${id}`)).json; return Number(r.mission?.title ?? r.title) } })),
  ]
  // Only an agent adds to the memory: the entry edited is there from the start, as the store writes it.
  await server.good("api/memory/settings", { method: "PUT", body: { enabled: true } })
  const entry = "7d444840-9dc0-41d1-b245-5ffdce74fad2", now = new Date().toISOString()
  fs.mkdirSync(path.join(dir, "memory", "global"), { recursive: true })
  fs.writeFileSync(path.join(dir, "memory", "global", `${entry}.md`), `---\ntitle: Trial\ntype: fact\nid: ${entry}\ncreatedAt: ${now}\nupdatedAt: ${now}\nsessionId: ses_trial\n---\nentry 0`)
  const remembered = async () => { const { entry: e } = (await server.good("api/memory", { method: "POST", body: { operation: { action: "read", scope: "global", query: entry } } })).json; memory.revision = e.revision; return Number(/^entry (\d+)/.exec(e.text)[1]) }
  const memory = { name: "memory", write: (n) => ["api/memory", "POST", { operation: { action: "save", scope: "global", id: entry, revision: memory.revision, content: { title: "Trial", type: "fact", text: `entry ${n}` } } }], read: remembered, done: (r) => { memory.revision = r.json.revision } }
  await remembered(); writers.push(memory)
  // And these add something new each time: all that was answered must be found again.
  const adders = [
    { name: "sidecars", owed: new Set(), sent: new Set(), write: (n) => ["api/sidecars", "POST", { kind: "port", name: `trial ${n}`, port: 20_000 + n, insecure: true, prefixMode: "strip" }], limit: 60, key: (n) => `trial ${n}`, read: async () => (await server.good("api/sidecars")).text },
    { name: "favorites", owed: new Set(), sent: new Set(), write: (n) => [`api/workspaces/${server.w}/session-favorites/${sessions[n]}`, "PUT", { favorite: true }], limit: sessions.length, key: (n) => sessions[n], read: async () => (await server.good(`api/workspaces/${server.w}/session-favorites`)).text },
  ]
  for (const w of writers) Object.assign(w, { owed: 0, sent: 0 })
  for (const a of adders) a.n = 0
  let answered = 0, refused = {}
  const files = () => fs.readdirSync(dir, { recursive: true }).filter((f) => fs.statSync(path.join(dir, f), { throwIfNoEntry: false })?.isFile())
  const starts = []
  for (let k = 1; k <= times; k++) {
    let on = true
    const note = (r, name) => { if (r.status < 300) { answered++; return true } refused[`${name} ${r.status} ${r.text.slice(0, 120)}`] = (refused[`${name} ${r.status} ${r.text.slice(0, 120)}`] ?? 0) + 1; return false }
    const busy = [
      ...writers.map(async (w) => { while (on) { const n = ++w.sent; const [route, method, body] = w.write(n); try { const r = await server.ask(route, { method, body }); if (note(r, w.name)) { w.owed = n; w.done?.(r) } } catch {} } }),
      ...adders.map(async (a) => { while (on && a.n < Math.min(a.limit, Math.ceil((a.limit * k) / times))) { const n = a.n++; a.sent.add(n); const [route, method, body] = a.write(n); try { if (note(await server.ask(route, { method, body }), a.name)) a.owed.add(n) } catch {} } }),
    ]
    await sleep(50 + Math.random() * 1500)
    on = false
    await server.kill(); await Promise.all(busy)
    const before = files()
    for (const name of before.filter((f) => /\.(json|yaml)$/.test(f))) { const text = fs.readFileSync(path.join(dir, name)); if (!text.length || text.includes(0)) fault(`kill ${k}: ${name} is ${text.length ? "holed" : "empty"}`); if (name.endsWith(".json")) try { JSON.parse(text) } catch { fault(`kill ${k}: ${name} is not JSON`) } }
    starts.push(await server.start()); await server.open([repo]); await server.missions()
    for (const w of writers) { const now = Number(await w.read()); if (!(now >= w.owed && now <= w.sent)) fault(`kill ${k}: ${w.name} holds ${now}, ${w.owed} was answered and ${w.sent} sent`); w.owed = now; w.sent = Math.max(now, w.sent) }
    for (const a of adders) { const now = await a.read(); for (const n of a.owed) if (!now.includes(`"${a.key(n)}"`)) fault(`kill ${k}: ${a.name} lost ${a.key(n)}`) }
    say(k, k % 5 ? "" : await meter("load"), "killed; writes answered so far", answered, "temporary files left", before.filter((f) => /\.tmp|\.part|\.lock/.test(f)).length, writers.map((w) => `${w.owed}/${w.sent}`))
  }
  const { DatabaseSync } = await import("node:sqlite")
  await server.stop()
  for (const name of files().filter((f) => /\.(sqlite|db)$/.test(f))) { const db = new DatabaseSync(path.join(dir, name)); const r = Object.values(db.prepare("pragma integrity_check").get())[0]; say(name, "integrity", r); if (r !== "ok") fault(`${name}: ${r}`); db.close() }
  say("files left", files().filter((f) => !f.includes(".git"))); say("refused", refused); say("start after a kill, ms: median", Math.round(median(starts)), "worst", Math.round(Math.max(...starts)))
  results.answered = answered; results.starts = starts
}

// ---- 4. More callers than places
async function crowdOf(server, size, when) {
  const ask = (i, { hold = 0, route = "/api/meta" } = {}) => new Promise((done) => {
    const began = performance.now()
    const body = hold ? '{"trialCrowd":1}' : undefined
    const r = http.request(server.url + route, { agent: false, method: hold ? "PATCH" : "GET", headers: { cookie: server.cookie, ...(hold && { "content-type": "application/json", "content-length": body.length }) } }, (a) => {
      let text = ""; a.on("data", (d) => (text += d)); a.on("end", () => done({ i, status: a.statusCode, ms: performance.now() - began, text, retry: a.headers["retry-after"] })); a.on("error", (e) => done({ i, status: e.code, ms: performance.now() - began }))
    })
    r.on("error", (e) => done({ i, status: e.code, ms: performance.now() - began }))
    if (hold) { r.write(body.slice(0, 3)); setTimeout(() => r.end(body.slice(3)), hold) } else r.end()
  })
  const tell = (what, all) => {
    const by = {}; for (const a of all) by[a.status] = (by[a.status] ?? 0) + 1
    const times = all.map((a) => a.ms).sort((a, b) => a - b), odd = all.find((a) => a.status !== 200)
    say(when, what, by, `median ${Math.round(median(times))} ms, worst ${Math.round(times.at(-1))} ms`, odd ? `${odd.status} after ${Math.round(odd.ms)} ms: ${odd.text} retry-after ${odd.retry}` : "")
    return by
  }
  say(when, "machine:", await meter("load"))
  const all = (n, options) => Promise.all(Array.from({ length: n }, (_, i) => ask(i, options)))
  tell(`${size} short reads at once:`, await all(size))
  tell(`${size} reads through OpenCode at once:`, await all(size, { route: `/workspaces/${server.w}/instance/api/session?${q({ directory: repo, parentID: "null", limit: 20, order: "desc" })}` }))
  const slow = all(size, { hold: 20_000, route: "/api/storage/state/ui" })
  await sleep(1000)
  tell("one more short read, every place taken:", await all(1))
  tell(`${size} requests that take 20 s:`, await slow)
  const after = tell("then a short read:", await all(1))
  if (after[200] !== 1) fault(`${when}: no answer once the crowd left`)
  say(when, await sample(server.pid))
  for (const s of [15, 45, 60]) { await sleep(s * 1000); say(when, `after ${s} more seconds at rest`, await sample(server.pid)) }
}
async function crowd() {
  for (const [name, exe] of [["rust", rust], ["blood", blood]]) { const server = new Server(name, exe); await server.start(); await server.open([repo]); await crowdOf(server, number("CN_CLIENTS", 250), name); await server.stop() }
}

try {
  // The server that opened the projects: the one measured must be alone.
  await meter(`stop ${trial.url ? new URL(trial.url).port : 0}`)
  // It took the Missions of this OpenCode: they are for the servers measured.
  await sleep(500); fs.rmSync(path.join(root, "server", "missions.sqlite"), { force: true })
  await { scale, endure, kill: kills, crowd }[mode]()
} catch (e) { fault(e.stack) }
results.failures = failures
say(failures.length ? `${failures.length} FAULTS` : "ALL OK")
keep()
helper.stdin.end()
process.exit(0)
