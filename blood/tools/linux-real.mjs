// The one-file program on Linux with a real OpenCode, in a throwaway home on a virtual screen: the window comes back on a project
// with an unsent prompt, sends it at a key, shows the answer as it streams, and finds the conversation again once reopened. Then the
// same beside a real Rust server, whose files must stay as they are.
// Usage: node tools/linux-real.mjs <codenomad> <opencode> <pictures folder> [<codenomad-rs>]    Needs Xvfb, xdotool, import and git.
import { spawn, execFileSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"

const [program, opencode, pictures, rust] = process.argv.slice(2).map((p) => path.resolve(p))
const pause = (ms) => new Promise((done) => setTimeout(done, ms))
let failed = 0
const say = (ok, what, more = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${what}${more ? `: ${more}` : ""}`); if (!ok) failed++ }
async function until(what, test, seconds = 60) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await pause(100)) try { const got = await test(); if (got) return got } catch {}
  throw new Error(`no ${what} after ${seconds} s`)
}
fs.mkdirSync(pictures, { recursive: true })
let display = 95
while (fs.existsSync(`/tmp/.X11-unix/X${display}`)) display++
const all = []
const start = (file, args, env, log) => {
  const out = fs.openSync(log, "a")
  const child = spawn(file, args, { env, stdio: ["ignore", out, out] })
  all.push(child)
  return child
}
const ended = (child) => child.exitCode !== null || child.signalCode !== null

async function round(name, beside) {
  console.log(`-- ${name}`)
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "real-")), at = (...p) => path.join(home, ...p)
  const repository = at("trial-repository")
  fs.mkdirSync(at("bin"), { recursive: true })
  fs.symlinkSync(opencode, at("bin", "opencode"))
  // Nothing inherited: a PATH with Windows folders would find the OpenCode of the user.
  const env = { HOME: home, USER: "trial", LANG: "C.UTF-8", PATH: `${at("bin")}:/usr/bin:/bin`, DISPLAY: `:${display}`, XDG_RUNTIME_DIR: home,
    OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_AUTOUPDATE: "1", CODENOMAD_REMOTE_CONTROL: "disabled" }
  const git = (...args) => execFileSync("git", ["-C", repository, "-c", "user.name=Trial", "-c", "user.email=trial@example.invalid", ...args], { env })
  fs.mkdirSync(repository)
  git("init", "-q"); fs.writeFileSync(path.join(repository, "README.md"), "# Trial repository\n"); git("add", "."); git("commit", "-qm", "first commit")
  start(process.execPath, [path.join(import.meta.dirname, "try-model.mjs"), at("model.port")], env, at("model.log"))
  const port = (await until("trial model", () => fs.readFileSync(at("model.port"), "utf8"))).trim()
  env.OPENCODE_CONFIG_CONTENT = JSON.stringify({ update: "disable", model: "trial/trial", enabled_providers: ["trial"], disabled_providers: ["opencode"],
    providers: { trial: { package: "@opencode/ai/providers/openai-compatible", settings: { baseURL: `http://127.0.0.1:${port}/v1`, apiKey: "none" }, models: { trial: {} } } } })

  // The windows of the Rust application: a project, and a prompt typed there and not sent.
  const theirs = at(".local", "share", "CodeNomad", "rune", "default"), folder = at(".config", "codenomad")
  fs.mkdirSync(theirs, { recursive: true }); fs.mkdirSync(folder, { recursive: true })
  fs.writeFileSync(path.join(theirs, "state.json"), JSON.stringify({ session: { activeTabIndex: 0, tabs: [{ kind: "workspace", folder: repository, drafts: { __no_session_draft__: "a slow long answer" } }] } }))
  fs.writeFileSync(path.join(theirs, "windows-v1.json"), JSON.stringify({ version: 1, windows: ["main"], active: "main" }))
  let other
  if (beside) {
    other = start(beside, ["serve", "--config", path.join(folder, "config.yaml"), "--http=true", "--https=false", "--http-port", "0", "--workspace-root", home], { ...env, CODENOMAD_SERVER_PASSWORD: crypto.randomUUID() }, at("rust.log"))
    const url = await until("Rust server", () => fs.readFileSync(at("rust.log"), "utf8").match(/http:\/\/127\.0\.0\.1:\d+/)?.[0])
    // Its desktop application leaves this record; the trial starts the server alone.
    fs.writeFileSync(path.join(folder, "runtime.json"), JSON.stringify({ version: 1, pid: other.pid, startId: "trial", url, serverVersion: "2.2.0", cookieName: "codenomad_session" }))
    say(!ended(other), "the Rust server serves")
  }
  const files = () => Object.fromEntries(fs.readdirSync(folder, { recursive: true, withFileTypes: true }).filter((e) => e.isFile() && !/logs|\.lock$|sqlite/.test(path.join(e.parentPath, e.name)))
    .map((e) => path.join(e.parentPath, e.name)).map((f) => [path.relative(folder, f), crypto.createHash("sha256").update(fs.readFileSync(f)).digest("hex")]))
  await pause(beside ? 5000 : 0)
  const left = files()

  const shot = (file) => execFileSync("import", ["-window", "root", path.join(pictures, `${name}-${file}.png`)], { env })
  const x = (...args) => execFileSync("xdotool", args, { env }).toString().trim()
  const record = () => JSON.parse(fs.readFileSync(at(".config", "codenomad-blood", "runtime.json"), "utf8"))
  async function open() {
    const from = Date.now(), window = start(program, [], env, at("window.log"))
    const id = await until("window", () => x("search", "--onlyvisible", "--name", "CodeNomad").split("\n")[0], 60)
    const r = await until("server", () => { const r = record(); process.kill(r.pid, 0); return r })
    console.log(`     opened in ${Date.now() - from} ms`)
    const answer = await fetch(`${r.url}/api/auth/token`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ token: r.attachToken }) })
    const cookie = answer.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ")
    return { window, id, pid: r.pid, get: async (route) => (await fetch(`${r.url}/${route}`, { headers: { cookie }, signal: AbortSignal.timeout(20_000) })).json() }
  }
  const service = () => JSON.parse(fs.readFileSync(at(".local", "state", "opencode", "service.json"), "utf8"))
  const openCode = async (route) => (await fetch(new URL(route, service().url), { headers: { authorization: `Basic ${btoa(`opencode:${service().password}`)}` }, signal: AbortSignal.timeout(20_000) })).json()
  const talk = async () => { const s = (await openCode(`/api/session?limit=5&directory=${encodeURIComponent(repository)}`)).data[0]; return s && { ...s, said: JSON.stringify(await openCode(`/api/session/${s.id}/message?limit=50&order=desc`)) } }
  try {
    let w = await open()
    const project = await until("project on the server", async () => JSON.stringify(await w.get("api/workspaces")).includes(repository), 90)
    say(project, "the project opens, with the OpenCode of this computer", `OpenCode ${service().version ?? ""}`)
    await pause(4000); shot("1-project")
    x("windowfocus", "--sync", w.id)
    const box = Object.fromEntries(x("getwindowgeometry", "--shell", w.id).split("\n").map((l) => l.split("=")))
    x("mousemove", String(+box.X + Math.round(box.WIDTH / 2)), String(+box.Y + box.HEIGHT - 90), "click", "1"); await pause(300)
    x("key", "Return")
    await until("conversation", talk, 30)
    await until("first words", async () => (await talk()).said.includes("Here is what I see"), 30)
    await pause(1500); shot("2-streams")
    const early = (await talk()).said.length
    await pause(3000); shot("3-streams")
    say((await talk()).said.length > early, "the prompt left at a key, and its answer streams")
    await until("end of the answer", async () => { const a = (await talk()).said.length; await pause(3000); return (await talk()).said.length === a }, 180)
    shot("4-answered")
    const before = await talk()
    w.window.kill(); await until("end of the server", () => { try { process.kill(w.pid, 0) } catch { return true } }, 30)
    say(true, "closing the window ends its server")
    w = await open(); await pause(6000); shot("5-again")
    say((await talk()).id === before.id, "opened again on the same conversation")
    w.window.kill(); await pause(5000)
    if (beside) {
      const now = files(), changed = [...new Set([...Object.keys(left), ...Object.keys(now)])].filter((k) => left[k] !== now[k])
      say(!ended(other) && !changed.length, "the Rust server goes on, its files as they were", changed.join(", "))
    }
  } catch (e) {
    say(false, e.message); try { shot("failed") } catch {}
    for (const log of ["window.log", ".config/codenomad-blood/logs/server.log", "rust.log"]) try { console.log(`--- ${log}\n${fs.readFileSync(at(log), "utf8").slice(-1500)}`) } catch {}
  }
  for (const child of all.splice(1)) if (!ended(child)) child.kill()
  // Its OpenCode runs as a service of this home only.
  try { process.kill(service().pid) } catch {}
  await pause(2000); fs.rmSync(home, { recursive: true, force: true })
}

start("Xvfb", [`:${display}`, "-screen", "0", "1400x900x24"], { PATH: "/usr/bin:/bin" }, "/dev/null")
await pause(1500)
await round("alone")
if (rust) await round("beside", rust)
all[0].kill()
console.log(failed ? `${failed} failed` : "passed")
process.exit(failed ? 1 : 0)