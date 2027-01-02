// A Blood server beside a Rust one, both on one OpenCode where ten agents work. Everything Blood asks of OpenCode, and
// every command it runs of it, goes through here and is written down. First as a companion, whose window closes while
// everything works; then without the option, to show that the same look does find what a companion must not do, and killed.
import { execFileSync, spawn } from "node:child_process"
import { createHash } from "node:crypto"
import fs from "node:fs"
import http from "node:http"
import net from "node:net"
import path from "node:path"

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
async function blood(companion) {
  const args = ["serve", ...(companion ? ["--companion"] : []), "--desktop-daemon", "--unrestricted-root", "--https", "true", "--http", "true", "--http-port", "0", "--https-port", "0", "--opencode", command]
  // A window of the application: it holds this file until it closes.
  const held = path.join(root, `window-${companion}.lock`)
  const window = spawn("pwsh.exe", ["-NoProfile", "-Command", `$f=[IO.File]::Open('${held}','OpenOrCreate','ReadWrite','None');'held';Start-Sleep 3600`], { windowsHide: true, stdio: ["ignore", "pipe", "inherit"] })
  await new Promise((done) => window.stdout.once("data", done))
  const child = spawn(process.env.CN_BLOOD, args, { cwd: root, windowsHide: true, stdio: ["ignore", fs.openSync(path.join(root, `blood-${companion}.log`), "w"), fs.openSync(path.join(root, `blood-${companion}.err`), "w")],
    env: { ...process.env, CODENOMAD_WINDOW_LOCK: held, CNRS_FIXTURE_NO_USER_PATH: "1", CODENOMAD_PROFILE_CONFIG_IDENTITY: path.join(bloodFolder, "config.yaml").toLowerCase() } })
  const record = await until("the Blood server", () => {
    if (child.exitCode !== null) throw new Error(`Blood stopped: ${fs.readFileSync(path.join(root, `blood-${companion}.err`), "utf8").slice(-800)}`)
    try { const r = JSON.parse(fs.readFileSync(path.join(bloodFolder, "runtime.json"), "utf8")); return r.pid === child.pid && r } catch {}
  })
  const base = (record.url ?? record.baseUrl ?? `http://127.0.0.1:${record.httpPort ?? record.port}`).replace(/\/$/, "")
  return { child, window, base, call: await client(base, { path: "/api/auth/token", body: { token: record.attachToken } }) }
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
    "the Rust server's folder": files(path.join(root, "server"), /(^|[\\/])(logs|\.git)[\\/]|\.lock$|missions\.sqlite/),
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

try {
  const server = await client(rust, { path: "/api/auth/login", body: { username: "codenomad", password: trial.password } })
  await server("PATCH", "api/storage/config/server", { memoryEnabled: true, environmentVariables: { CN_PROOF: "rust" } })
  const note = path.join(root, "server", "memory", "global")
  fs.mkdirSync(note, { recursive: true })
  fs.writeFileSync(path.join(note, "essai-un.md"), "---\ntitle: A memory of the Rust server\ntype: fact\nid: essai-un\ncreatedAt: 2026-11-01T10:00:00.000Z\nupdatedAt: 2026-11-01T10:00:00.000Z\nsessionId: ses_0\n---\nKept.")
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
