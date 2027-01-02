// The whole user journey through the single Linux program, with a real OpenCode and the scripted model, in a throwaway home on a
// screen nobody sees. Each step is checked in the window's elements and in what OpenCode, the server, Git or the disk recorded,
// prints one line and leaves a picture. Exit code 1 when a step failed. On Windows: journey.ps1.
// Usage: node tools/linux-journey.mjs <codenomad> <opencode> <pictures folder> [--gnome] [--beside <codenomad-rs>] [--scale <seconds>] [--only <words>]
// With --scale, a project of 19,200 conversations and 212 worktrees (try-scale.mjs) instead of the daily steps: how long each thing
// takes to show, and what ten agents cost during these seconds.
// Needs Node 20.11, Xvfb, openbox, xdotool, xclip, ImageMagick's import, git, dbus-daemon and python3 with gi. With --gnome, a real GNOME on Wayland
// instead of Xvfb and openbox, without a screen either (gnome-shell 46 and gjs), and the notifications are its own.
import { spawn, execFileSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"

const words = process.argv.slice(2)
const option = (name) => { const i = words.indexOf(name); return i < 0 ? undefined : words.splice(i, 2)[1] }
const rust = option("--beside"), only = option("--only"), scale = option("--scale"), gnome = words.includes("--gnome") && words.splice(words.indexOf("--gnome"), 1)
const [program, opencode, pictures] = words.map((p) => path.resolve(p))
const pause = (ms) => new Promise((done) => setTimeout(done, ms))
const home = fs.mkdtempSync(path.join(os.tmpdir(), "journey-")), at = (...p) => path.join(home, ...p)
const repository = at("trial-repository"), data = at(".config", "codenomad-blood"), trees = at("trees")
fs.mkdirSync(pictures, { recursive: true })
for (const d of ["bin", "trees", "run", "trial-repository"]) fs.mkdirSync(at(d), { mode: 0o700 })
fs.symlinkSync(opencode, at("bin", "opencode"))
let display = 95
while (fs.existsSync(`/tmp/.X11-unix/X${display}`)) display++
// Nothing inherited: a PATH with Windows folders would find the OpenCode of the user.
const env = { HOME: home, USER: "trial", LANG: "C.UTF-8", PATH: `${at("bin")}:/usr/bin:/bin`, DISPLAY: `:${display}`, XDG_RUNTIME_DIR: at("run"),
  GDK_BACKEND: "x11", BLOOD_UI_TREE: trees, OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_AUTOUPDATE: "1", CODENOMAD_REMOTE_CONTROL: "disabled", ...(!scale && { CODENOMAD_DRAW_TWICE: "1" }) }

// Alone, this server runs the Missions, as it will once it replaces the Rust one.
if (!rust) env.CODENOMAD_MISSIONS_ENGINE = "server"
// The terminal this user chose: it says where it was opened.
env.TERMINAL = at("bin", "trial-terminal")
fs.writeFileSync(env.TERMINAL, `#!/bin/sh\npwd >"${at("terminal.log")}"\n`, { mode: 0o755 })

const all = []
function start(file, args, log, more = {}) {
  const out = fs.openSync(at(log), "a")
  const child = spawn(file, args, { env: { ...env, ...more }, cwd: home, stdio: ["ignore", out, out] })
  all.push(child)
  return child
}
const ended = (child) => child.exitCode !== null || child.signalCode !== null
const alive = (pid) => { try { process.kill(pid, 0); return true } catch { return false } }
async function until(what, test, seconds = 60) {
  let last = ""
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await pause(200)) try { const got = await test(); if (got) return got } catch (e) { last = `: ${e.message}` }
  throw new Error(`no ${what} after ${seconds} s${last}`)
}

// The window: its elements from BLOOD_UI_TREE, the pointer and the keyboard from the X server.
const x = (...args) => gnome && by_gnome(...args) || execFileSync("xdotool", args, { env, stdio: ["ignore", "pipe", "pipe"] }).toString().trim()
let app, acted = 0, hurried = false
function tree(title = "CodeNomad") {
  for (const f of fs.readdirSync(trees).filter((f) => f.startsWith(`${app.pid}-`) && f.endsWith(".tree")).sort()) {
    const [name, ...lines] = fs.readFileSync(path.join(trees, f), "utf8").split("\n")
    if (name !== title) continue
    return lines.filter(Boolean).map((l) => l.split("\t")).map(([id, parent, role, flags, left, top, w, h, label, value]) =>
      ({ id, parent, role: +role, flags: +flags, x: +left, y: +top, w: +w, h: +h, label, value }))
  }
  return []
}
// Elements with this name, or else a name starting with it, what can be pressed before the words beside it.
function find(name, title) {
  const said = name.toLowerCase(), all = tree(title), same = all.filter((n) => n.label.toLowerCase() === said)
  return (same.length ? same : all.filter((n) => n.label.toLowerCase().startsWith(said))).sort((a, b) => (a.role === 6) - (b.role === 6))
}
const has = (name, title) => find(name, title).length > 0
const seen = (name, title) => until(`'${name}'`, () => has(name, title))
const windowOf = (title) => x("search", "--onlyvisible", "--name", `^${title}$`).split("\n")[0]
function focus(title = "CodeNomad") { const id = windowOf(title); x("windowactivate", "--sync", id); return id }
// `over` is what the pointer goes to first, for a button that shows under it. A wide line is pressed near its start: its own buttons are at the end.
async function press(name, { nth = 0, title = "CodeNomad", last = false, over, only_go = false, wheel = false } = {}) {
  if (over) await press(over, { title, only_go: true })
  await until(`'${name}' to press`, async () => {
    const n = find(name, title).filter((n) => n.w > 0 && n.h > 0 && !(n.flags & 8)).at(last ? -1 : nth)
    if (!n) {
      // Further down a long page.
      if (wheel) { const all = tree(title)[0]; x("mousemove", "--window", focus(title), String(Math.round(all.w / 2)), String(Math.round(all.h / 2)), "click", "--repeat", "3", "5") }
      return false
    }
    x("mousemove", "--window", focus(title), String(Math.round(n.x + Math.min(n.w / 2, 60))), String(Math.round(n.y + n.h / 2)))
    await pause(250); if (!only_go) { acted = performance.now(); x("click", "1"); if (!hurried) await pause(250) }
    return true
  })
}
const type = (text) => x("type", "--delay", "8", text)
const key = async (...keys) => { for (const k of keys) { x("key", k); await pause(80) } }
let picture = 0
// What GNOME itself knows and does, through the trial's own extension.
const bus_call = (...args) => execFileSync("gdbus", ["call", "--session", "--dest", "org.gnome.Shell", ...args], { env, stdio: ["ignore", "pipe", "pipe"] }).toString()
const shell = (code) => JSON.parse(Buffer.from(bus_call("--object-path", "/org/gnome/Shell", "--method", "org.gnome.Shell.Eval", `trial.json(${code})`).match(/^\(true, '"(.*)"'\)/)[1], "base64"))
// GNOME lets no program move its pointer or type: these calls of xdotool go through it.
function by_gnome(what, ...rest) {
  const named = (id) => execFileSync("xdotool", ["getwindowname", id], { env }).toString().trim(), say = (name, ...args) => { shell(`trial.${name}(${args.map((a) => JSON.stringify(a)).join(", ")})`); return true }
  if (what === "mousemove") { const [, id, left, top, wheel] = rest; say("move", named(id), +left, +top); return wheel ? say("wheel", 3) : true }
  if (what === "click") return say("click")
  if (what === "type") return say("type", rest.at(-1))
  if (what === "windowactivate") return say("focus", named(rest.at(-1)))
  if (what === "getactivewindow") return shell("trial.front()")
  return what === "key" && say("key", rest[0])
}
const layout = (variant) => gnome ? execFileSync("gsettings", ["set", "org.gnome.desktop.input-sources", "sources", `[('xkb', 'us${variant && `+${variant}`}')]`], { env })
  : execFileSync("setxkbmap", ["-layout", "us", "-variant", variant], { env })
const shot = (name) => {
  const file = path.join(pictures, `${String(++picture).padStart(2, "0")}-${name}.png`)
  try { if (gnome) bus_call("--object-path", "/org/gnome/Shell/Screenshot", "--method", "org.gnome.Shell.Screenshot.Screenshot", "false", "false", file); else execFileSync("import", ["-window", "root", file], { env }) } catch {}
}

// What OpenCode, the server and Git recorded.
const service = () => JSON.parse(fs.readFileSync(at(".local", "state", "opencode", "service.json"), "utf8"))
async function api(route, body) {
  const said = await fetch(new URL(route, service().url), { method: body ? "POST" : "GET", body: body && JSON.stringify(body), signal: AbortSignal.timeout(20_000),
    headers: { authorization: `Basic ${btoa(`opencode:${service().password}`)}`, "content-type": "application/json" } })
  if (!said.ok) throw new Error(`${route}: ${said.status} ${await said.text()}`)
  return (await said.json()).data
}
const session = async (title) => (await api("/api/session?limit=100")).find((s) => s.title === title)
const messages = async (title) => api(`/api/session/${(await session(title)).id}/message?limit=50`)
const record = () => JSON.parse(fs.readFileSync(path.join(data, "runtime.json"), "utf8"))
async function server(route) {
  const r = record()
  const login = await fetch(`${r.url}/api/auth/token`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ token: r.attachToken }) })
  const cookie = login.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ")
  return (await fetch(`${r.url}/${route}`, { headers: { cookie }, signal: AbortSignal.timeout(20_000) })).json()
}
const git = (...args) => execFileSync("git", ["-C", repository, "-c", "user.name=Trial", "-c", "user.email=trial@example.invalid", ...args], { env }).toString()
const config = () => { try { return fs.readFileSync(path.join(data, "config.yaml"), "utf8") } catch { return "" } }
const notices = () => { if (gnome) return shell("trial.notices()"); try { return fs.readFileSync(at("notices.log"), "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) } catch { return [] } }

async function open(seconds = 60) {
  const from = Date.now()
  app = start(program, [], "app.log")
  await until("window", () => { if (ended(app)) throw new Error("the application stopped"); return windowOf("CodeNomad") }, seconds)
  const shown = Date.now() - from
  await until("its server", () => alive(record().pid) && record(), seconds)
  return `window in ${shown} ms, server in ${Date.now() - from} ms`
}
async function close() {
  const { pid } = record()
  focus(); await key("alt+F4")
  await until("end of the application", () => ended(app), 20)
  await until("end of its server", () => !alive(pid), 20)
}
async function send(title, prompt) {
  await press("Message"); type(prompt); await key("Return")
  await until(`'${prompt}' in OpenCode`, async () => (await messages(title)).some((m) => m.type === "user" && m.text === prompt))
}
async function wait_end(title, prompt, outcome) {
  await until(`'${outcome}' end of '${prompt}'`, async () => {
    const said = await messages(title), asked = said.find((m) => m.type === "user" && m.text === prompt)
    return said.some((m) => m.type === "idle" && m.time.created >= asked.time.created && m.outcome === outcome)
  }, 120)
  await until("window at rest", () => !has("Working"))
}
// Processor time of a process and of its children that ended, in ms; memory in MB.
const spent = (pid) => { const f = fs.readFileSync(`/proc/${pid}/stat`, "utf8").split(") ")[1].split(" "); return (+f[11] + +f[12]) * 10 }
const memory = (pid) => Math.round(+/^Pss:\s+(\d+)/m.exec(fs.readFileSync(`/proc/${pid}/smaps_rollup`, "utf8"))[1] / 1024)

let failed = 0, skipped = false
const first = "First trial session", second = "Second trial session"
async function step(name, run, needed = false) {
  if (skipped || only && !needed && !name.includes(only)) return
  const from = Date.now()
  try { const note = await run(); console.log(`ok    ${name}${typeof note === "string" ? ` (${note})` : ""}, ${Math.round((Date.now() - from) / 1000)} s`) }
  catch (e) {
    failed++; console.log(`FAIL  ${name}: ${e.message}`); shot("failed")
    fs.writeFileSync(path.join(pictures, `${String(picture).padStart(2, "0")}-failed.tree`), fs.readdirSync(trees).map((f) => `== ${f}\n${fs.readFileSync(path.join(trees, f), "utf8")}`).join("\n"))
    if (needed) throw new Error("stop")
  }
}

let other, left
// A Rust CodeNomad on the same account keeps its files as they are.
const theirs = () => Object.fromEntries(fs.readdirSync(at(".config", "codenomad"), { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => path.join(e.parentPath, e.name))
  .filter((f) => !/logs|\.lock$|sqlite/.test(f)).map((f) => [path.relative(home, f), crypto.createHash("sha256").update(fs.readFileSync(f)).digest("hex")]))
try {
  // OpenCode's service has one port for the whole computer: a second one waits for it without a word.
  if (await fetch("http://127.0.0.1:49374").then(() => true, () => false)) throw new Error("another OpenCode runs on this computer, maybe another trial's")
  const bus = start("dbus-daemon", ["--session", "--nofork", `--address=unix:path=${at("run", "bus")}`], "bus.log")
  env.DBUS_SESSION_BUS_ADDRESS = `unix:path=${at("run", "bus")}`
  await until("session bus", () => !ended(bus) && fs.existsSync(at("run", "bus")), 15)
  if (gnome) {
    const mine = at(".local", "share", "gnome-shell", "extensions", "trial@codenomad"); fs.mkdirSync(mine, { recursive: true })
    fs.writeFileSync(path.join(mine, "metadata.json"), JSON.stringify({ uuid: "trial@codenomad", name: "trial", description: "trial", "shell-version": ["46"] }))
    fs.copyFileSync(path.join(import.meta.dirname, "linux-gnome.js"), path.join(mine, "extension.js"))
    execFileSync("gsettings", ["set", "org.gnome.shell", "enabled-extensions", "['trial@codenomad']"], { env })
    delete env.DISPLAY
    start("gnome-shell", ["--headless", "--wayland", "--virtual-monitor", "1400x900"], "gnome.log")
    env.DISPLAY = await until("GNOME", () => fs.readFileSync(at("gnome.log"), "utf8").match(/public X11 display (:\d+)/)?.[1], 30)
    Object.assign(env, { WAYLAND_DISPLAY: "wayland-0", XDG_SESSION_TYPE: "wayland", XDG_CURRENT_DESKTOP: "GNOME", XAUTHORITY: at("run", fs.readdirSync(at("run")).find((f) => f.startsWith(".mutter-Xwaylandauth"))) })
    await until("its desktop", () => shell("trial.ready()"), 30)
  } else {
    start("Xvfb", [env.DISPLAY, "-screen", "0", "1400x900x24"], "screen.log")
    await until("screen", () => fs.existsSync(`/tmp/.X11-unix/X${display}`), 15)
    start("openbox", [], "openbox.log")
    start("python3", [path.join(import.meta.dirname, "linux-notices.py"), at("notices.log")], "notices.err")
  }
  git("init", "-q", "-b", "main"); fs.writeFileSync(path.join(repository, "README.md"), "# Trial repository\n"); git("add", "."); git("commit", "-qm", "first commit")
  start(process.execPath, [path.join(import.meta.dirname, "try-model.mjs"), at("model.port")], "model.log")
  const port = (await until("trial model", () => fs.readFileSync(at("model.port"), "utf8"))).trim()
  env.OPENCODE_CONFIG_CONTENT = JSON.stringify({ update: "disable", model: "trial/trial", enabled_providers: ["trial"], disabled_providers: ["opencode"],
    permissions: [{ action: "shell", resource: "*", effect: "ask" }, { action: "edit", resource: "*", effect: "ask" }],
    providers: { trial: { package: "@opencode/ai/providers/openai-compatible", settings: { baseURL: `http://127.0.0.1:${port}/v1`, apiKey: "none" }, models: { trial: {}, trial2: {} } } } })
  if (rust) await step("a Rust CodeNomad serves on this account", async () => {
    const folder = at(".config", "codenomad"); fs.mkdirSync(folder, { recursive: true })
    other = start(path.resolve(rust), ["serve", "--config", path.join(folder, "config.yaml"), "--http=true", "--https=false", "--http-port", "0", "--workspace-root", home], "rust.log", { CODENOMAD_SERVER_PASSWORD: crypto.randomUUID() })
    const url = await until("its address", () => fs.readFileSync(at("rust.log"), "utf8").match(/http:\/\/127\.0\.0\.1:\d+/)?.[0])
    // Its desktop application leaves this record; the trial starts the server alone.
    fs.writeFileSync(path.join(folder, "runtime.json"), JSON.stringify({ version: 1, pid: other.pid, startId: "trial", url, serverVersion: "2.2.0", cookieName: "codenomad_session" }))
    await pause(5000); left = theirs()
  }, true)

  if (scale) await step("19,200 conversations in 212 worktrees", async () => {
    start(opencode, ["serve", "--service"], "opencode.log"); await until("OpenCode", () => service().url, 30)
    const folder = at(".local", "share", "opencode"), base = fs.readdirSync(folder).find((f) => /^opencode.*\.db$/.test(f))
    if (base !== "opencode.db") throw new Error(`its database is ${base}`)
    const { url, password } = service()
    return execFileSync(process.execPath, [path.join(import.meta.dirname, "try-scale.mjs"), "fill", "-", repository], { env: { ...env, TRY_ROOT: folder, TRY_OPENCODE: url.replace(/\/$/, ""), TRY_AUTH: `Basic ${btoa(`opencode:${password}`)}` } }).toString().trim()
  }, true)
  await step("first start", async () => { const took = await open(); await seen("Browse for a folder"); shot("start"); return took }, true)
  await step("open the repository", async () => {
    await press("Browse for a folder"); await press("trial-repository"); await press("Open")
    await until("workspace on the server", async () => JSON.stringify(await server("api/workspaces")).includes(repository), 90)
    await seen("Message"); shot("repository")
    return `OpenCode ${service().version ?? ""}`
  }, true)
  await step("conversations made elsewhere come into the sidebar", async () => {
    for (const title of [first, second]) await api("/api/session", { location: { directory: repository }, title })
    await seen(first); await seen(second); shot("sidebar")
  }, true)
  if (scale) {
    // From the click or the last key to what it shows, looked at every 20 ms.
    const takes = async (act, shown) => {
      hurried = true
      try { await act() } finally { hurried = false }
      while (!shown()) { if (performance.now() - acted > 30_000) throw new Error("nothing after 30 s"); await pause(20) }
      return `${Math.round(performance.now() - acted)} ms`
    }
    await step("start again on the project", async () => { await close(); const from = Date.now(), took = await open(); await seen(first); return `${took}, its conversations in ${Date.now() - from} ms` })
    await step(`${scale} s with ten agents`, async () => {
      const cost = () => [spent(app.pid), spent(record().pid), spent(service().pid)], before = cost(), from = Date.now()
      const agents = start(process.execPath, [path.join(import.meta.dirname, "try-scale.mjs"), "work", at(".local", "state", "opencode", "service.json"), repository, scale], "agents.log")
      await until("end of the agents", () => ended(agents), +scale + 90)
      const part = cost().map((c, i) => `${((c - before[i]) / (Date.now() - from) * 100).toFixed(1)} %`), said = fs.readFileSync(at("agents.log"), "utf8").trim()
      if (agents.exitCode) throw new Error(said.slice(0, 300))
      shot("agents"); return `${said}; of one core: window ${part[0]}, server ${part[1]}, OpenCode ${part[2]}; ${memory(app.pid)} MB and ${memory(record().pid)} MB`
    })
    for (const [name, act, shown] of [
      ["Files", () => press("Files"), () => has("README.md")],
      ["Git", () => press("Changes"), () => has("Staged Changes")],
      ["212 worktrees to choose from", () => press("Worktree to browse"), () => has("feature-1")],
      ["Missions", async () => { await key("Escape"); await press("Missions") }, () => has("Filter missions")],
      ["a conversation", async () => { await press("Status"); await press(first) }, () => has("Permissions")],
      ["a search among the conversations", async () => { await press("Search sessions"); await pause(500); acted = performance.now(); type("queries 1") }, () => has("Look for slow queries")],
    ]) await step(name, async () => { const took = await takes(act, shown); shot(name.replace(/\W+/g, "-")); return took })
    skipped = true
  }
  await step("send a prompt and see the answer stream", async () => {
    await press(first); await send(first, "a long answer")
    await until("part of the answer while it runs", () => has("Working") && has("RUST")); shot("streaming")
    await wait_end(first, "a long answer", "succeeded"); shot("answered")
  })
  await step("a prompt that calls a tool", async () => {
    await press(first); await send(first, "use a tool"); await seen("shell Read the history"); await press("Allow Once")
    await wait_end(first, "use a tool", "succeeded")
    if (!(await messages(first)).some((m) => m.content?.some?.((c) => c.type === "tool" && c.state.status === "completed"))) throw new Error("OpenCode has no completed tool call")
    shot("tool")
  })
  await step("stop a slow answer", async () => {
    await press(second); await send(second, "a slow long answer")
    await until("answer running", async () => has("Working") && (await messages(second)).some((m) => m.type === "assistant"))
    await press("Stop session"); await wait_end(second, "a slow long answer", "interrupted"); shot("stopped")
  })
  await step("switch conversations", async () => {
    await press(first); await seen("shell Read the history")
    await press(second); await until("the other conversation", () => !has("shell Read the history"))
    await press(first); await seen("shell Read the history")
  })
  await step("Files", async () => {
    fs.appendFileSync(path.join(repository, "README.md"), "Edited during the journey.\n"); fs.writeFileSync(path.join(repository, "journey-notes.md"), "new file\n")
    await press("Files"); await seen("journey-notes.md"); await seen("README.md"); shot("files")
  })
  await step("Git", async () => {
    await press("Changes"); await seen("Staged Changes"); await seen("journey-notes.md"); await press("Stage file", { over: "README.md" })
    await until("a staged file", () => /^[AM] /m.test(git("status", "--porcelain"))); shot("git")
  })
  await step("make a worktree and remove it", async () => {
    await press("Worktree to browse"); await press("+ Create worktree"); await press("Name"); type("journey-tree"); await press("Create and use worktree")
    await until("the worktree in Git", () => /journey-tree/.test(git("worktree", "list"))); shot("worktree")
    await press("Worktree to browse"); await press("Delete worktree"); await pause(500); await press("Delete worktree", { last: true })
    await until("the worktree gone", () => !/journey-tree/.test(git("worktree", "list")))
  })
  await step("a terminal in the project", async () => {
    await press("Message"); await key("ctrl+shift+p"); await seen("Command Palette"); type("Open Terminal Here"); await key("Return")
    const where = await until("terminal", () => fs.readFileSync(at("terminal.log"), "utf8").trim(), 15)
    if (where !== repository) throw new Error(`it opened in ${where}`)
  })
  await step("copy and paste with other programs", async () => {
    await press("Message"); type("kept for the clipboard"); await key("ctrl+a", "ctrl+c")
    const taken = await until("the words outside", () => execFileSync("xclip", ["-selection", "clipboard", "-o"], { env, timeout: 3000, stdio: ["ignore", "pipe", "ignore"] }).toString())
    if (taken !== "kept for the clipboard") throw new Error(`another program gets '${taken}'`)
    const given = spawn("xclip", ["-selection", "clipboard", "-i"], { env, stdio: ["pipe", "ignore", "ignore"] }); given.stdin.end("pasted é from outside"); await pause(500)
    await key("ctrl+a", "ctrl+v"); await until("the pasted words", () => tree().some((n) => n.value.includes("pasted é from outside")), 10)
    await key("ctrl+a", "Delete")
  })
  await step("accent keys", async () => {
    layout("intl"); await pause(500)
    await press("Message"); await key("dead_acute", "e", "dead_circumflex", "o")
    await until("'éô' in the prompt", () => tree().some((n) => n.value.includes("éô")), 10)
    await key("ctrl+a", "Delete"); layout("")
  })
  await step("Settings write their file", async () => {
    const before = config()
    await key("ctrl+comma"); await until("Settings", () => has("Settings sections", "Settings")); shot("settings")
    await press("Advanced", { title: "Settings" }); await press("Focus existing window on second launch", { title: "Settings", wheel: true })
    await until("the choice in config.yaml", () => config() !== before && /focusExistingWindowOnSecondLaunch: true/.test(config()), 15)
    focus("Settings"); await key("alt+F4"); await until("Settings closed", () => !tree("Settings").length)
  })
  await step(rust ? "notifications are left to the Rust CodeNomad" : "a notification while the window is behind", async () => {
    await press(first); await press("Message"); type("a slow answer"); await key("Return")
    const cover = start("python3", ["-c", "import gi; gi.require_version('Gtk','3.0'); from gi.repository import Gtk; w=Gtk.Window(title='Cover'); w.show(); Gtk.main()"], "cover.log")
    try {
      await until("the other window", () => windowOf("Cover")); focus("Cover")
      if (rust) {
        await wait_end(first, "a slow answer", "succeeded"); await pause(5000)
        if (notices().length) throw new Error(`told '${notices()[0].summary}'`)
        return
      }
      const told = await until("notification", () => notices().find((n) => n.summary === path.basename(repository)), 90)
      if (gnome) shell("trial.open_notice()"); else fs.writeFileSync(at("notices.log.click"), "")
      await until("the window in front after a click on it", () => x("getactivewindow", "getwindowname") === "CodeNomad", 10); shot("notified")
      return `'${told.summary}' '${told.body}'`
    } finally { cover.kill() }
  })
  await step("a second launch brings the window forward", async () => {
    const cover = start("python3", ["-c", "import gi; gi.require_version('Gtk','3.0'); from gi.repository import Gtk; w=Gtk.Window(title='Cover'); w.show(); Gtk.main()"], "cover.log")
    try {
      await until("the other window", () => windowOf("Cover")); focus("Cover")
      const again = start(program, [], "second.log")
      await until("end of the second launch", () => ended(again), 20)
      await until("the window in front", () => x("getactivewindow", "getwindowname") === "CodeNomad", 10)
    } finally { cover.kill() }
  })
  await step("a program that ends while it is written to ends neither the window nor the server", async () => {
    const pids = [app.pid, record().pid]; for (const pid of pids) process.kill(pid, "SIGPIPE")
    await pause(1000); if (!pids.every(alive)) throw new Error(pids.map(alive).join(", "))
  })
  await step("a server that dies is started again", async () => {
    const { pid } = record(); process.kill(pid, "SIGKILL"); const from = Date.now()
    await until("another server", () => record().pid !== pid && alive(record().pid), 30)
    await until("the window connected", () => has("Connected"), 30); const took = Date.now() - from
    await press(second); await send(second, "after the server"); await wait_end(second, "after the server", "succeeded"); await seen("after the server")
    return `connected in ${took} ms`
  })
  await step("close and reopen on the last conversation", async () => {
    await press(first); await seen("shell Read the history"); await close()
    const took = await open(); await seen("shell Read the history"); shot("reopened"); return took
  })
  skipped = false
  await step("idle", async () => {
    await pause(20_000)
    const { pid } = record(), before = [spent(app.pid), spent(pid)]
    await pause(10_000)
    return `window ${spent(app.pid) - before[0]} ms and server ${spent(pid) - before[1]} ms in 10 s; ${memory(app.pid)} MB and ${memory(pid)} MB`
  })
  await step("closing the window ends its server", close)
  await step("nothing is left outside its folders and those of OpenCode", () => {
    const known = /^(\.config\/(codenomad-blood|codenomad|\.codenomad|opencode)|\.local\/(share|state)\/(CodeNomad|codenomad|opencode)|\.cache\/(opencode|codenomad)|\.cache\/(mesa_shader_cache|openbox|gstreamer-1.0)|\.config\/dconf|\.local\/share\/gnome-shell)/
    const stray = fs.readdirSync(home, { recursive: true, withFileTypes: true }).filter((e) => !e.isDirectory()).map((e) => path.relative(home, path.join(e.parentPath, e.name))).filter((f) => f.startsWith(".") && !known.test(f))
    if (stray.length) throw new Error(stray.slice(0, 8).join(", "))
  })
  if (rust) await step("the Rust CodeNomad goes on, its files as they were", () => {
    const now = theirs(), changed = [...new Set([...Object.keys(left), ...Object.keys(now)])].filter((k) => left[k] !== now[k])
    if (ended(other) || changed.length) throw new Error(`changed: ${changed.join(", ")}`)
  })
  await step("application log", () => {
    const bad = fs.readFileSync(at("app.log"), "utf8").split("\n").find((l) => /panic|^\[fatal/.test(l))
    if (bad) throw new Error(bad)
  })
} catch (e) { if (e.message !== "stop") { failed++; console.log(`FAIL  journey: ${e.stack}`) } }
for (const f of ["gnome.log", "app.log", "rust.log", "notices.err"]) if (fs.existsSync(at(f))) fs.copyFileSync(at(f), path.join(pictures, f))
if (fs.existsSync(path.join(data, "logs"))) fs.cpSync(path.join(data, "logs"), path.join(pictures, "logs"), { recursive: true })
for (const child of all.reverse()) if (!ended(child)) child.kill()
// Its OpenCode runs as a service of this home only.
try { process.kill(service().pid) } catch {}
try { await until("end of the server", () => !alive(record().pid), 15) } catch { try { process.kill(record().pid) } catch {} }
await pause(1000); fs.rmSync(home, { recursive: true, force: true })
console.log(failed ? `${failed} failed; pictures in ${pictures}` : `all passed; pictures in ${pictures}`)
process.exit(failed ? 1 : 0)
