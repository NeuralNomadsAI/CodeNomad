// A Blood server beside a Rust one, both on one OpenCode where ten agents work. Everything Blood asks of OpenCode, and
// every command it runs of it, goes through here and is written down. First as a companion, whose window closes while
// everything works; then without the option, to show that the same look does find what a companion must not do, and killed.
// With CN_ALONE instead: the other CodeNomad goes away while Blood works beside it, and Blood does its work in place.
// With CN_HANDOVER instead: a real Rust server is killed while its Missions work, Blood goes on with them in its folder, and it comes back in the middle of a step.
import { execFileSync, spawn } from "node:child_process"
import { createHash } from "node:crypto"
import fs from "node:fs"
import http from "node:http"
import net from "node:net"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"

const pause = (ms) => new Promise((done) => setTimeout(done, ms))
async function until(what, look, seconds = 120) {
  for (let i = 0; i < seconds * 4; i++) { const v = await look(); if (v) return v; await pause(250) }
  throw new Error(`timed out: ${what}`)
}
let failed = 0
const verdict = (ok, name, detail = "") => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`) }

const trial = await until("try.json", () => { try { return JSON.parse(fs.readFileSync("try.json", "utf8")) } catch {} })
const { root, repository, url: rust } = trial
const seconds = Number(process.env.CN_SECONDS)
const serviceFile = path.join(process.env.XDG_STATE_HOME, "opencode", "service.json")
const service = JSON.parse(fs.readFileSync(serviceFile, "utf8"))
const origin = new URL(service.url)
const authorization = "Basic " + Buffer.from(`opencode:${service.password}`).toString("base64")
const openCode = async (route, body) => {
  const r = await fetch(origin.origin + route, { method: body ? "POST" : "GET", headers: { authorization, "content-type": "application/json" }, body: body && JSON.stringify(body) })
  if (!r.ok) throw new Error(`OpenCode ${route}: ${r.status} ${(await r.text()).slice(0, 300)}`)
  const said = await r.json().catch(() => ({}))
  return said.data ?? said
}

// ---- What Blood says to OpenCode

const asked = []
const between = http.createServer((req, res) => {
  asked.push(`${req.method} ${req.url.split("?")[0]}`)
  const far = http.request({ host: origin.hostname, port: origin.port, method: req.method, path: req.url, headers: req.headers }, (r) => { res.writeHead(r.statusCode, r.headers); r.pipe(res) })
  far.on("error", () => res.destroy())
  res.on("close", () => far.destroy())
  req.pipe(far)
})
between.on("upgrade", (req, near, head) => {
  asked.push(`SOCKET ${req.url.split("?")[0]} ${new URL(req.url, origin).searchParams.get("name") ?? ""}`)
  const far = net.connect(origin.port, origin.hostname, () => {
    far.write(`${req.method} ${req.url} HTTP/1.1\r\n${req.rawHeaders.reduce((all, h, i) => all + h + (i % 2 ? "\r\n" : ": "), "")}\r\n`)
    far.write(head); far.pipe(near); near.pipe(far)
  })
  for (const s of [near, far]) s.on("error", () => { near.destroy(); far.destroy() })
})
await new Promise((done) => between.listen(0, "127.0.0.1", done))
const command = path.join(root, "opencode-seen.cmd")
fs.writeFileSync(command, `@echo off\r\necho %*>>"${root}\\commands.log"\r\nif "%1 %2"=="service status" (echo http://127.0.0.1:${between.address().port}& exit /b 0)\r\n"${process.env.CN_OPENCODE}" %*\r\n`)
const commands = () => { try { return fs.readFileSync(path.join(root, "commands.log"), "utf8").trim().split(/\r?\n/) } catch { return [] } }

// ---- The servers

async function client(base, sign) {
  const r = await fetch(base + sign.path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(sign.body) })
  if (!r.ok) throw new Error(`${base} sign-in: ${r.status}`)
  const cookie = r.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ")
  const call = async (method, route, body) => {
    const from = Date.now()
    const a = await fetch(`${base}/${route}`, { method, headers: { cookie, ...(body && { "content-type": "application/json" }) }, body: body && JSON.stringify(body), signal: AbortSignal.timeout(120_000) })
    const text = await a.text()
    let value = text
    try { value = JSON.parse(text) } catch {}
    return { status: a.status, value, text, ms: Date.now() - from }
  }
  call.cookie = cookie
  // The stream a window keeps open. What it says of the Missions is kept.
  call.listen = async () => {
    const heard = []
    const a = await fetch(`${base}/api/events?clientId=proof&connectionId=proof`, { headers: { cookie } })
    ;(async () => { for await (const part of a.body.pipeThrough(new TextDecoderStream())) heard.push(...part.split("\n").filter((l) => l.includes("rpc.codenomad.missions.changed") && l.includes("missionID"))) })().catch(() => {})
    return heard
  }
  return call
}
// What the Rust server publishes for the desktop, which this trial starts without: its address, and a token that opens a session.
const usual = path.join(process.env.USERPROFILE, ".config", "codenomad", "runtime.json")
async function publish() {
  const door = http.createServer(async (req, res) => {
    if (req.url === "/api/auth/token") {
      const r = await fetch(rust + "/api/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: "codenomad", password: trial.password }) })
      return res.writeHead(r.status, { "set-cookie": r.headers.getSetCookie() }).end("{}")
    }
    const far = http.request(rust + req.url, { method: req.method, headers: { ...req.headers, host: new URL(rust).host, ...(req.headers.origin && { origin: rust }) } }, (r) => { res.writeHead(r.statusCode, r.headers); r.pipe(res) })
    far.on("error", () => res.destroy())
    res.on("close", () => far.destroy())
    req.pipe(far)
  })
  await new Promise((done) => door.listen(0, "127.0.0.1", done))
  const r = await fetch(rust + "/api/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: "codenomad", password: trial.password }) })
  fs.mkdirSync(path.dirname(usual), { recursive: true })
  fs.writeFileSync(usual, JSON.stringify({ version: 1, pid: process.pid, startId: "trial", url: `http://127.0.0.1:${door.address().port}`, attachToken: "trial", cookieName: r.headers.getSetCookie()[0].split("=")[0] }))
}
const bloodFolder = path.join(process.env.USERPROFILE, ".config", "codenomad-blood")
// `try.ps1` turns on the engine of the Missions, which the application does not.
const blood = (companion, env) => daemon(process.env.CN_BLOOD, bloodFolder, `blood-${companion}`, ["--opencode", command, ...(companion ? ["--companion"] : [])], { CODENOMAD_MISSIONS_ENGINE: "", ...env })
async function daemon(exe, folder, name, options, env) {
  const args = ["serve", ...options, "--desktop-daemon", "--unrestricted-root", "--https", "true", "--http", "true", "--http-port", "0", "--https-port", "0"]
  // A window of the application: it holds this file until it closes.
  const held = path.join(root, `window-${name}.lock`)
  const window = spawn("pwsh.exe", ["-NoProfile", "-Command", `$f=[IO.File]::Open('${held}','OpenOrCreate','ReadWrite','None');'held';Start-Sleep 3600`], { windowsHide: true, stdio: ["ignore", "pipe", "inherit"] })
  await new Promise((done) => window.stdout.once("data", done))
  const child = spawn(exe, args, { cwd: root, windowsHide: true, stdio: ["ignore", fs.openSync(path.join(root, `${name}.log`), "w"), fs.openSync(path.join(root, `${name}.err`), "w")],
    env: { ...process.env, CODENOMAD_WINDOW_LOCK: held, CNRS_FIXTURE_NO_USER_PATH: "1", CODENOMAD_PROFILE_CONFIG_IDENTITY: path.join(folder, "config.yaml").toLowerCase(), ...env } })
  const record = await until(`the server ${name}`, () => {
    if (child.exitCode !== null) throw new Error(`${name} stopped: ${fs.readFileSync(path.join(root, `${name}.err`), "utf8").slice(-800)}`)
    try { const r = JSON.parse(fs.readFileSync(path.join(folder, "runtime.json"), "utf8")); return r.pid === child.pid && r } catch {}
  })
  const base = (record.url ?? record.baseUrl ?? `http://127.0.0.1:${record.httpPort ?? record.port}`).replace(/\/$/, "")
  const call = await client(base, { path: "/api/auth/token", body: { token: record.attachToken } })
  return { child, window, base, call, cookie: call.cookie }
}

// ---- What must not change

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex").slice(0, 16)
function files(folder, skip = /(^|[\\/])(logs|\.git)[\\/]|\.lock$/) {
  const out = {}
  for (const entry of fs.existsSync(folder) ? fs.readdirSync(folder, { recursive: true, withFileTypes: true }) : []) {
    const at = path.join(entry.parentPath, entry.name), name = path.relative(folder, at)
    if (!entry.isFile() || skip.test(name)) continue
    try { out[name] = sha(fs.readFileSync(at)) } catch { out[name] = "held" }
  }
  return out
}
const git = (...args) => execFileSync("git", ["-C", repository, ...args], { encoding: "utf8", windowsHide: true, maxBuffer: 1 << 26, env: { ...process.env, GIT_OPTIONAL_LOCKS: "0" } })
const tasks = () => execFileSync("schtasks.exe", ["/query", "/fo", "csv", "/nh"], { encoding: "latin1", windowsHide: true, maxBuffer: 1 << 26 }).split(/\r?\n/).map((l) => l.split('","')[0]).filter((n) => /codenomad/i.test(n)).sort()
const entries = (id) => openCode(`/api/experimental/session/${id}/instructions/entries`)
async function look(id) {
  const info = await openCode("/api/info")
  return {
    // Its Missions are counted below: one is made from Blood.
    "the Rust server's folder": files(path.join(root, "server"), /(^|[\\/])(logs|\.git|memory\.lock[^\\/]*)[\\/]|\.lock$|missions\.sqlite/),
    "OpenCode's configuration": { ...files(process.env.OPENCODE_CONFIG_DIR), ...files(path.join(process.env.XDG_CONFIG_HOME, "opencode")) },
    "OpenCode's process": { pid: info.pid, version: info.version, file: sha(fs.readFileSync(serviceFile)) },
    "Git: checkouts, branches, configuration, exclusions": { list: sha(git("worktree", "list", "--porcelain")), refs: sha(git("for-each-ref")), config: sha(fs.readFileSync(path.join(repository, ".git", "config"))), exclude: sha(fs.readFileSync(path.join(repository, ".git", "info", "exclude"))) },
    "scheduled tasks": tasks(),
    "the memory titles of a conversation at work": await entries(id),
  }
}
function compare(before, after) {
  for (const name of Object.keys(before)) {
    const [a, b] = [before[name], after[name]]
    const changed = [...new Set([...Object.keys(a), ...Object.keys(b)])].filter((k) => JSON.stringify(a[k]) !== JSON.stringify(b[k]))
    verdict(!changed.length, `unchanged, ${name}`, changed.length ? changed.slice(0, 8).join(", ") : Array.isArray(a) ? `${a.length}` : `${Object.keys(a).length} compared`)
  }
}

// What only one of two servers may do.
const NOT_TWICE = [/^SOCKET .*client-mcp/, /instructions\/entries/, /\/environment$/, /\/synthetic$/, /^(POST|PUT|DELETE) \/api\/(credential|integration)/]
const twice = () => asked.filter((line) => NOT_TWICE.some((rule) => rule.test(line)))
const count = (lines) => Object.entries(Object.groupBy(lines, (l) => l.replace(/ses_\w+/, "<id>"))).map(([l, all]) => `${l} x${all.length}`).join(", ")
const prompts = async (id) => (await openCode(`/api/session/${id}/message?limit=200&order=desc`)).filter((m) => m.type === "user" || m.type === "synthetic").map((m) => m.text)

async function round(companion, id) {
  asked.length = 0
  fs.rmSync(path.join(root, "commands.log"), { force: true })
  const b = await blood(companion)
  const opened = await b.call("POST", "api/workspaces", { path: repository })
  if (opened.status >= 300) throw new Error(`Blood did not open the project: ${opened.status} ${opened.text.slice(0, 300)}`)
  const tab = opened.value.id
  const list = await b.call("GET", `workspaces/${tab}/instance/api/session?limit=200`)
  const trees = await b.call("GET", `api/workspaces/${tab}/worktrees`)
  const heard = await b.call.listen()
  let missions
  if (companion) {
    await pause(8000)
    const made = await b.call("POST", `api/workspaces/${tab}/missions/v3`, { title: "From Blood", objective: "Nothing to do", template: "custom", start: false })
    missions = { made, seen: await b.call("GET", `api/workspaces/${tab}/missions/v3/summaries`), heard }
  }
  // What a user does in the window: one message, in a conversation the Rust server also follows.
  const sent = await b.call("POST", `workspaces/${tab}/instance/api/session/${id}/prompt`, { text: "an answer asked from Blood" })
  const started = Date.now()
  while (Date.now() - started < (companion ? seconds : 30) * 1000) {
    await b.call("GET", `workspaces/${tab}/instance/api/session/${id}/message?limit=20`)
    await pause(1000)
  }
  // Its window closes, or it is killed, while it works.
  const closing = Date.now()
  ;(companion ? b.window : b.child).kill()
  await until("its end", () => b.child.exitCode !== null || b.child.signalCode !== null)
  const ended = Date.now() - closing
  b.window.kill()
  console.log(`     opened ${list.status} ${list.value?.data?.length ?? "?"} sessions in ${list.ms} ms, ${trees.status} ${trees.value?.worktrees?.length ?? "?"} checkouts in ${trees.ms} ms; message ${sent.status}; ${asked.length} requests`)
  console.log(`     changes it asked of OpenCode: ${count(asked.filter((l) => !l.startsWith("GET "))) || "none"}`)
  return { sent, missions, list, trees, ended }
}

// ---- The other CodeNomad goes away

/** What a conversation of `b` gets from the agents' tools. */
async function agentTools(b, tab, id) {
  const sent = await b.call("POST", `workspaces/${tab}/instance/api/session/${id}/prompt`, { text: "agent tools" })
  if (sent.status >= 300) return { sent: `${sent.status} ${sent.text.slice(0, 200)}` }
  return until("the tools' answers", async () => {
    const said = JSON.stringify(await openCode(`/api/session/${id}/message?limit=200&order=desc`))
    const at = said.lastIndexOf("ANSWERS {")
    if (at < 0) return said.includes("The history has one commit") && { none: "the model was offered no tool, or its call failed" }
    // Inside the texts of a JSON answer: unescaped as often as it was escaped.
    for (let text = said.slice(at + 8), i = 0; i < 4; i++, text = text.replaceAll('\\"', '"').replaceAll("\\\\", "\\")) {
      for (let end = text.indexOf("}"); end > 0 && end < 20_000; end = text.indexOf("}", end + 1)) try { return JSON.parse(text.slice(0, end + 1)) } catch {}
    }
  }, 90)
}
async function alone(server) {
  const folder = path.dirname(usual)
  if (process.env.CN_PROFILE) fs.cpSync(process.env.CN_PROFILE, folder, { recursive: true })
  const own = await server("POST", "api/workspaces", { path: repository })
  // Refused until it has taken those of the plugin.
  await until("a Mission of the Rust server", async () => (await server("POST", `api/workspaces/${own.value.id}/missions/v3`, { title: "Left by Rust", objective: "Nothing to do", template: "custom", start: false })).status < 300, 90)
  const session = (await openCode("/api/session", { location: { directory: repository }, title: "Watched" })).id
  await publish()
  const b = await blood(false)
  const mine = () => fs.readFileSync(path.join(bloodFolder, "logs", "server.log"), "utf8")
  const tab = (await b.call("POST", "api/workspaces", { path: repository })).value.id
  const ask = (route) => b.call("GET", `api/workspaces/${tab}/${route}`)
  const pid = JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")).pid
  await pause(8000)
  verdict(!twice().length && !(await ask("missions/v3/summaries")).text.includes("readOnly"), "beside the other CodeNomad, a companion", count(twice()))
  const before = await b.call("GET", `workspaces/${tab}/instance/api/session?limit=5`)
  // A command an agent leaves running: Blood has no terminal of its own.
  const shell = (await openCode(`/api/shell?${new URLSearchParams({ "location[directory]": repository })}`, { command: "ping -n 600 127.0.0.1", cwd: repository })).id
  const listed = async () => (await b.call("GET", `workspaces/${tab}/instance/api/shell?${new URLSearchParams({ "location[directory]": repository })}`)).text
  const ran = (await listed()).includes(shell)
  const busy = await b.call("POST", `workspaces/${tab}/instance/api/session/${session}/prompt`, { text: "a long slow answer" })
  const stays = { clientId: "stays", connectionId: "stays" }
  const stream = fetch(`${b.base}/api/events?${new URLSearchParams(stays)}`, { headers: { cookie: b.cookie } }).then(async (r) => {
    try { for await (const part of r.body) if (Buffer.from(part).includes("codenomad.client.ping")) b.call("POST", "api/client-connections/pong", stays).catch(() => {}) } catch {}
    return Date.now()
  })
  let cut = 0; stream.then((at) => (cut = at))

  // A conversation refused on quota, that the other CodeNomad would restart soon. The trial's own Rust server goes on: it forgets this one.
  const stopped = (await openCode("/api/session", { location: { directory: repository }, title: "Stopped", model: { providerID: "trial", id: "trial" } })).id
  await openCode(`/api/session/${stopped}/prompt`, { text: "refused on quota" })
  const refusal = await until("the refusal", async () => { return (await openCode(`/api/session/${stopped}/message?limit=20&order=desc`)).find((m) => m.error) }, 90)
  console.log(`     refused: ${JSON.stringify(refusal.error).slice(0, 160)}`)
  await pause(3000)
  console.log(`     the Rust server forgets it: ${(await server("DELETE", `api/quota-waits/${stopped}`)).status}`)

  // It closes as the real one does: its record goes, and its files stay, its Missions' journal included.
  for (const name of ["missions.sqlite", "missions.sqlite-wal"]) if (fs.existsSync(path.join(root, "server", name))) fs.copyFileSync(path.join(root, "server", name), path.join(folder, name))
  const waits = path.join(folder, "quota-waits.json"), at = Date.now() + 3_600_000
  fs.writeFileSync(waits, JSON.stringify({ [session]: { at, due: at, tries: 0, integration: "trial", usage_only: false, provider: "trial", model: "trial" },
    [stopped]: { at: Date.now() + 90_000, due: Date.now() + 90_000, tries: 0, integration: "trial", usage_only: true, provider: "trial", model: "trial" } }))
  fs.rmSync(usual)
  const left = files(folder), from = Date.now()
  await pause(40_000)
  verdict(!mine().includes("takes over"), "not at once: an update or a restart takes less than a minute")
  await until("the change", () => mine().includes("takes over"), 60)
  console.log(`     whole after ${Math.round((Date.now() - from) / 1000)} s`)
  await pause(8000)
  verdict(!cut && b.child.exitCode === null && JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")).pid === pid, "the same process, and the stream of its window was not cut")
  const during = await b.call("GET", `workspaces/${tab}/instance/api/session?limit=5`)
  verdict(before.status === 200 && busy.status < 300 && during.status === 200, "its project stays open, the agent at work too", `${before.status} ${busy.status} ${during.status}`)
  const still = await listed()
  verdict(ran && still.includes(shell) && still.includes("running"), "a command left running still runs", `${ran} ${still.slice(0, 160)}`)
  const scripts = path.join(folder, "panel-scripts.json")
  if (fs.existsSync(scripts)) {
    const had = JSON.parse(fs.readFileSync(scripts, "utf8")).records.length, has = await b.call("GET", "api/panel-scripts")
    const rows = Array.isArray(has.value) ? has.value : Object.values(has.value ?? {}).find(Array.isArray)
    verdict(had > 0 && rows?.length >= had, "its extensions are here", `${rows?.length} of ${had}`)
  }

  await b.call("PATCH", "api/storage/config/server", { memoryEnabled: true, environmentVariables: { CN_PROOF: "blood" } })
  const other = (await openCode("/api/session", { location: { directory: repository }, title: "Tools" })).id
  const said = await agentTools(b, tab, other)
  for (const [name, text] of Object.entries(said)) console.log(`     ${name}: ${text.replaceAll("\n", " ").slice(0, 150)}`)
  for (const name of ["help", "memory list", "memory save", "direct publish", "session_search", "preview targets"]) verdict(said[name] && !said[name].startsWith("FAILED"), `the agents' ${name} answers`)
  verdict(asked.some((l) => l.endsWith("/environment")), "a conversation gets its variables")
  const titles = JSON.stringify(await entries(other))
  verdict(titles.includes("codenomad.memory") && titles.includes("codenomad.browser"), "it is told of memory and of the preview")
  const direct = await b.call("GET", "api/direct/threads")
  verdict(direct.text.includes("Hello from a trial"), "the message is in Direct", `${direct.status}`)
  const taken = (() => { try { return fs.readFileSync(path.join(bloodFolder, "quota-waits.json"), "utf8") } catch { return "" } })()
  verdict(taken.includes(session), "the conversation it left waiting for a quota waits here")
  const again = await until("the restart after the quota", async () => (await openCode(`/api/session/${stopped}/message?limit=20`)).some((m) => m.metadata?.source === "codenomad.quota-restart"), 120).catch(() => false)
  verdict(again && asked.some((l) => l === `POST /api/session/${stopped}/synthetic`), "the other, whose time came, is restarted by Blood", `${again}; ${asked.filter((l) => l.startsWith("POST") && l.includes(stopped)).join(", ")}`)

  const list = await ask("missions/v3/summaries"), row = list.value?.missions?.find((m) => m.title === "Left by Rust")
  const shown = row && await ask(`missions/v3/${row.id}/map`)
  const refused = await b.call("POST", `api/workspaces/${tab}/missions/v3`, { title: "No", objective: "No", template: "custom", start: false })
  verdict(list.value?.readOnly === true && shown?.status === 200 && refused.status === 503, "its Missions are seen, and not changed", `${list.status} ${list.text.slice(0, 160)}; ${shown?.status} ${refused.status}`)
  const now = files(folder), changed = [...new Set([...Object.keys(left), ...Object.keys(now)])].filter((k) => left[k] !== now[k])
  verdict(!changed.length, "its folder is as it left it", changed.length ? changed.join(", ") : `${Object.keys(now).length} files`)

  // And it comes back.
  await publish()
  await until("a companion again", async () => { try { const r = JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")); return r.pid !== pid && r.url === b.base } catch {} }, 60)
  verdict(true, "when it comes back, Blood is a companion again, at the same address")
  b.window.kill()
  await pause(5000)
}

// The model of the trial runs a Mission of three steps in subagents, 40 s each for a "slow" one.
async function handover() {
  const folder = path.dirname(usual), other = (name) => daemon(process.env.CN_RUST, folder, name, [], { CODENOMAD_MISSIONS_ENGINE: "server" })
  // The trial's own server took the Missions of this OpenCode: it leaves them to the one of the usual folder.
  execFileSync("pwsh.exe", ["-NoProfile", "-Command", `Get-NetTCPConnection -State Listen -LocalPort ${new URL(rust).port} | % { Stop-Process -Id $_.OwningProcess -Force }`], { windowsHide: true })
  await pause(1000)
  for (const name of fs.readdirSync(path.join(root, "server"))) if (name.startsWith("missions.sqlite")) fs.rmSync(path.join(root, "server", name))
  const sql = (text, ...values) => { const db = new DatabaseSync(path.join(folder, "missions.sqlite"), { readOnly: true, timeout: 5000 }); try { return db.prepare(text).all(...values) } finally { db.close() } }
  const model = { profiles: { coordinator: { model: { providerID: "trial", id: "trial" } } } }
  const open = async (s) => (await s.call("POST", "api/workspaces", { path: repository })).value.id
  const start = async (s, tab, title) => {
    const made = await until(`Mission ${title}`, async () => { const r = await s.call("POST", `api/workspaces/${tab}/missions/v3`, { title, objective: "A slow mission", ...model, start: true, requestId: title.replaceAll(" ", "-") }); last = r; return r.status < 300 && r }, 90).catch((e) => { throw new Error(`${e.message}: ${last?.status} ${last?.text.slice(0, 300)}`) })
    return sql("SELECT id FROM mission WHERE title = ?", title)[0].id
  }
  let last
  const works = (id) => until("a step at work", () => sql("SELECT 1 FROM attempt a JOIN pass p ON p.id = a.pass WHERE p.mission = ? AND a.ended IS NULL AND a.session IS NOT NULL", id).length, 120)
  const ends = (id) => until("the end of a Mission", () => sql("SELECT outcome FROM pass WHERE mission = ? AND ended IS NOT NULL", id)[0]?.outcome, 300)
  const launches = () => sql("SELECT p.started, p.outcome FROM pass p JOIN mission m ON m.id = p.mission WHERE m.title = 'Calendar' ORDER BY p.started")

  let r = await other("rust-1")
  const there = await open(r)
  // Refused until it has taken those of the plugin.
  await until("the Missions of Rust", async () => (await r.call("GET", `api/workspaces/${there}/missions/v3/summaries`)).status === 200, 90)
  const made = await r.call("POST", `api/workspaces/${there}/missions/calendars`, { paused: false, configuration: { title: "Calendar", objective: "A quick mission", ...model, schedules: [{ id: "often", enabled: true, name: "Often", kind: "mission", trigger: { type: "every", every: "45 seconds" } }] } })
  if (made.status >= 300) throw new Error(`the calendar: ${made.status} ${made.text.slice(0, 300)}`)
  await until("a launch by Rust before", () => launches().some((p) => p.outcome === "completed"), 120)
  const first = await start(r, there, "Left by Rust")
  await works(first)
  const b = await blood(false, { CODENOMAD_MISSIONS_ALONE: "1" }), tab = await open(b), log = () => fs.readFileSync(path.join(bloodFolder, "logs", "server.log"), "utf8")
  const pid = JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")).pid
  const steps = () => sql("SELECT a.step FROM attempt a JOIN pass p ON p.id = a.pass WHERE p.mission = ? AND a.ended IS NOT NULL", first).length
  const before = steps()
  r.child.kill("SIGKILL"); r.window.kill()
  const killed = Date.now()
  await pause(1000)
  const skip = /(^|[\\/])(logs|\.git)[\\/]|\.lock$|missions\.sqlite/, left = files(folder, skip)
  await until("the change", () => log().includes("takes over"), 120)
  const alone = Date.now()
  verdict(before < 3 && await ends(first) === "completed", "a Mission that Rust left in the middle of a step is finished by Blood", `${before} of 3 steps before; ${Math.round((Date.now() - killed) / 1000)} s after`)
  const second = await start(b, tab, "From Blood")
  await works(second)
  await until("a launch while alone", () => launches().some((p) => p.started > alone && p.outcome === "completed"), 120)
  const now = files(folder, skip), changed = [...new Set([...Object.keys(left), ...Object.keys(now)])].filter((k) => left[k] !== now[k])
  verdict(!changed.length, "nothing else changed in Rust's folder", changed.join(", ") || `${Object.keys(now).length} files`)
  const middle = sql("SELECT 1 FROM pass WHERE mission = ? AND ended IS NULL", second).length === 1
  r = await other("rust-2")
  const back = Date.now(), home = await open(r)
  await until("a companion again", () => { try { return JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")).pid !== pid } catch {} }, 60)
  console.log(`     a companion ${Math.round((Date.now() - back) / 1000)} s after Rust answers`)
  verdict(middle && await ends(second) === "completed", "a Mission that Blood left in the middle of a step is finished by Rust")
  await until("a launch by Rust", () => launches().some((p) => p.started > back + 10_000 && p.outcome === "completed"), 120)
  const calendar = sql("SELECT id FROM mission WHERE title = 'Calendar'")[0].id, { due } = sql("SELECT due FROM rule")[0]
  const off = await r.call("PATCH", `api/workspaces/${home}/missions/v3/${calendar}`, { scheduleEnabled: false })
  await until("the last launch", () => !sql("SELECT 1 FROM pass WHERE ended IS NULL").length, 120)
  // Blood started again: a window signs in with the token it leaves, and opens its project again.
  const call = await client(b.base, { path: "/api/auth/token", body: { token: JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")).attachToken } })
  const [mine, theirs] = [await call("GET", `api/workspaces/${await open({ call })}/missions/v3/summaries`), await r.call("GET", `api/workspaces/${home}/missions/v3/summaries`)]
  verdict(off.status < 300 && mine.status === 200 && mine.text === theirs.text, "both show the same Missions", `${off.status} ${mine.status} ${theirs.status}`)

  // What OpenCode holds, against the record.
  const turns = sql("SELECT message, session, sent FROM turn"), problems = []
  for (const session of new Set(turns.map((t) => t.session))) {
    const got = (await openCode(`/api/session/${session}/message?limit=200`)).filter((m) => m.metadata?.missionID).map((m) => m.id), wanted = turns.filter((t) => t.session === session).map((t) => t.message)
    if (got.length !== new Set(got).size || got.length !== wanted.length || wanted.some((id) => !got.includes(id))) problems.push(`${session}: ${got} for ${wanted}`)
    const workers = (await openCode(`/api/session?parentID=${session}&limit=200`)).length, attempts = sql("SELECT a.id FROM attempt a WHERE a.pass IN (SELECT pass FROM turn WHERE session = ?)", session).length
    if (workers !== attempts) problems.push(`${session}: ${workers} subagents for ${attempts} steps`)
  }
  verdict(!problems.length && turns.length > 6 && turns.every((t) => t.sent), "each turn and each step is in OpenCode once", problems.join("; ") || `${turns.length} turns`)
  const again = sql("SELECT pass, step FROM attempt WHERE number > 1")
  verdict(!again.length, "no step was done again", JSON.stringify(again))
  // Its times are 45 s apart from the first. One that passed while nobody served is launched late, once.
  const all = launches(), times = all.map((p) => Math.ceil((due - p.started) / 45_000))
  const by = [all.filter((p) => p.started < killed), all.filter((p) => p.started >= alone && p.started < back), all.filter((p) => p.started >= back)].map((l) => l.length)
  verdict(by.every(Boolean) && new Set(times).size === times.length && all.every((p) => p.outcome === "completed"), "the calendar launches under Rust, then Blood, then Rust, never twice", `${by}; times ${times.map((t) => times[0] - t)}`)
  for (const line of log().split("\n").filter((l) => /WARN|ERROR/.test(l) && /ission/.test(l)).slice(-8)) console.log(`     ${line.trim().slice(0, 220)}`)
  b.window.kill(); r.window.kill(); r.child.kill()
  await pause(5000)
}

try {
  if (process.env.CN_HANDOVER) {
    await handover()
    console.log(failed ? `${failed} failed` : "passed")
    process.exit(failed ? 1 : 0)
  }
  const server = await client(rust, { path: "/api/auth/login", body: { username: "codenomad", password: trial.password } })
  await server("PATCH", "api/storage/config/server", { memoryEnabled: true, environmentVariables: { CN_PROOF: "rust" } })
  const note = path.join(root, "server", "memory", "global")
  fs.mkdirSync(note, { recursive: true })
  fs.writeFileSync(path.join(note, "essai-un.md"), "---\ntitle: A memory of the Rust server\ntype: fact\nid: essai-un\ncreatedAt: 2026-11-01T10:00:00.000Z\nupdatedAt: 2026-11-01T10:00:00.000Z\nsessionId: ses_0\n---\nKept.")
  if (process.env.CN_ALONE) {
    await alone(server)
    console.log(failed ? `${failed} failed` : "passed")
    process.exit(failed ? 1 : 0)
  }
  const project = await server("POST", "api/workspaces", { path: repository })
  if (project.status >= 300) throw new Error(`the Rust server did not open the project: ${project.status}`)
  const watched = await openCode("/api/session", { location: { directory: repository }, title: "Watched" })
  const agents = spawn(process.execPath, [path.join(import.meta.dirname, "try-scale.mjs"), "work", serviceFile, repository, `${seconds + 240}`], { windowsHide: true, stdio: ["ignore", "inherit", "inherit"] })
  const ended = new Promise((done) => agents.on("exit", done))
  const known = await server("POST", "api/memory", { operation: { action: "list", scope: "global" }, context: { workspaceId: project.value.id, directory: repository } })
  if (!known.text.includes("A memory of the Rust server")) throw new Error(`the Rust server does not read its memory: ${known.status} ${known.text.slice(0, 300)}`)
  // The titles are written as a turn starts, if the Rust server answers in time: on a busy machine, the next turn does it.
  let asks = 0
  await until("the Rust server's titles", async () => {
    const sent = await server("POST", `workspaces/${project.value.id}/instance/api/session/${watched.id}/prompt`, { text: "an answer asked from Rust" })
    // Nothing was sent: the machine is busy.
    if (sent.text.includes("before_send")) return
    if (sent.status >= 300) throw new Error(`the Rust server refused a message: ${sent.status} ${sent.text.slice(0, 200)}`)
    asks++
    await pause(15_000)
    return JSON.stringify(await entries(watched.id)).includes("A memory of the Rust server")
  })
  await pause(10_000)

  await publish()
  const before = await look(watched.id)
  const first = await round(true, watched.id)
  await pause(5000)
  compare(before, await look(watched.id))
  verdict(!twice().length, "nothing done twice: no tools, titles, variables, restarts or accounts", count(twice()))
  const own = commands().filter((l) => !/^(service (status|get password|--help)|debug paths|--version)/.test(l))
  verdict(!own.length, "no command but questions to OpenCode", own.join(" | ") || [...new Set(commands())].join(", "))
  verdict(first.list.status === 200 && first.trees.status === 200 && first.sent.status < 300, "Blood lists, reads and sends beside the Rust server")
  const there = await server("GET", `api/workspaces/${project.value.id}/missions/v3/summaries`)
  const { made, seen, heard } = first.missions
  verdict(made.status < 300 && there.text === seen.text && there.text.split("From Blood").length === 2, "a Mission made from Blood is once in the Rust server, which lists the same", `${made.status} ${made.text.slice(0, 120)}; ${there.status} ${seen.status}`)
  verdict(heard.length > 0 && new Set(heard).size === heard.length, "its changes reach Blood's windows, once each", `${heard.length}`)
  verdict(first.ended < 8000, "the Blood server ends with its window, a project open and the agents at work", `${first.ended} ms`)
  const texts = await until("the answer", async () => { const all = await prompts(watched.id); return all.length > asks && all })
  verdict(texts.filter((t) => t.includes("from Blood")).length === 1 && texts.length === asks + 1, "each message is in the conversation once", `${texts.length} for ${asks + 1} sent`)
  const alive = await server("GET", `workspaces/${project.value.id}/instance/api/session?limit=5`)
  verdict(alive.status === 200, "the Rust server goes on after Blood")

  // The same without the option: what was looked for is there.
  if (process.env.CN_CONTROL) {
  fs.rmSync(usual)
  await round(false, watched.id)
  verdict(twice().some((l) => l.includes("client-mcp")) && twice().some((l) => l.includes("/environment")), "without --companion, the same look finds it", count(twice()))
  }
  agents.kill()
  await ended
} catch (e) { failed++; console.log(`FAIL ${e.stack}`) }
console.log(failed ? `${failed} failed` : "passed")
process.exit(failed ? 1 : 0)
