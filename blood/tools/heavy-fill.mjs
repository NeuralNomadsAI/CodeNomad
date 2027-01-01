// Fills the isolated trial of try.ps1 with heavy use: a conversation of 2,000 messages with long code and
// 300 tool calls, 500 conversations in the list, ten projects. The same numbers give the same content.
// With HEAVY_LARGE set, the main project is one of a year of use: 19,197 sessions, 18,893 of them subagents, in 212 checkouts.
// try.ps1 runs it twice: once OpenCode answers, then once the server does, to open the projects.
import fs from "node:fs"
import path from "node:path"
import { execFileSync } from "node:child_process"

const { TRY_ROOT: root, TRY_REPO: main, TRY_OPENCODE: opencode, TRY_AUTH: authorization, TRY_SERVER: server, TRY_PASSWORD: password } = process.env
const large = !!process.env.HEAVY_LARGE
const MESSAGES = 2000, TOOLS = 300, SESSIONS = large ? 302 : 500, TABS = 10, OTHERS = 20, SUBAGENTS = large ? 18893 : 0, CHECKOUTS = large ? 212 : 1
const folders = [main, ...Array.from({ length: TABS - 1 }, (_, i) => path.join(root, `project-${String(i + 2).padStart(2, "0")}`))]

async function call(base, headers, method, route, body) {
  const r = await fetch(base + route, { method, headers: { ...headers, "content-type": "application/json" }, body: body && JSON.stringify(body) })
  const text = await r.text()
  if (!r.ok) throw Error(`${method} ${route}: ${r.status} ${text.slice(0, 400)}`)
  return { value: text ? JSON.parse(text) : undefined, cookie: r.headers.get("set-cookie")?.split(";")[0] }
}

// The second run: the server has the projects open, as after a day of work.
if (server) {
  const { cookie } = await call(server, {}, "POST", "/api/auth/login", { username: "codenomad", password })
  for (const path of folders) await call(server, { cookie }, "POST", "/api/workspaces", { path })
  // English labels for the measuring script, and the projects on the start screen.
  await call(server, { cookie }, "PATCH", "/api/storage/config/ui", { settings: { locale: "en" } })
  await call(server, { cookie }, "PATCH", "/api/storage/state/ui", { recentFolders: folders.map((path, i) => ({ path, lastAccessed: Date.now() - i * 1000 })) })
  process.exit(0)
}

let seed = 42
const random = (n) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return (seed >>> 8) % n }
const WORDS = "the list keeps its place while rows above it grow so the anchor must be measured again before the next frame reads a stale height from the cache and every caller sees one source of truth for the scroll offset".split(" ")
const words = (n) => Array.from({ length: n }, () => WORDS[random(WORDS.length)]).join(" ")
const sentence = (n) => { const s = words(n); return s[0].toUpperCase() + s.slice(1) + "." }
const NAMES = ["anchor", "offset", "height", "viewport", "session", "window", "cursor", "buffer", "layout", "scroll"]
const name = () => NAMES[random(NAMES.length)]
function code(lines) {
  const out = []
  for (let i = 0; out.length < lines; i++) {
    out.push(`/// ${sentence(8)}`, `pub fn ${name()}_${i}(rows: &[Row], ${name()}: usize, limit: f32) -> Result<f32, Error> {`,
      `    let mut total = ${random(900)}.0;`, `    for (index, row) in rows.iter().enumerate().skip(${random(40)}) {`,
      `        if row.${name()} > limit && index % ${2 + random(9)} == 0 { total += row.height * 0.${random(99)}; } // ${words(5)}`,
      `        log::debug!("{index}: {} of {total:.2}", row.${name()});`, "    }", "    Ok(total)", "}", "")
  }
  return out.slice(0, lines).join("\n")
}
const answer = (i) => [
  `## ${sentence(5)}`, sentence(40), `- **${name()}**: ${sentence(12)}\n- \`${name()}.rs\`: ${sentence(14)}\n- ${sentence(18)}`,
  i % 4 === 0 ? "```rust\n" + code(i % 40 === 0 ? 600 : 40 + random(80)) + "\n```" : sentence(50),
  i % 7 === 0 ? "| Step | State | Cost |\n| --- | --- | --- |\n" + Array.from({ length: 6 }, () => `| ${words(2)} | ${words(1)} | ${random(500)} ms |`).join("\n") : sentence(30),
  i % 5 === 0 ? `> ${sentence(16)}\n\n1. ${sentence(9)}\n2. ${sentence(9)}` : sentence(25),
].join("\n\n")
function tool(i, at) {
  const file = `src/${name()}_${i}.rs`
  const [kind, input, text, metadata] = [
    ["shell", { command: `cargo test ${name()}`, description: words(4) }, Array.from({ length: 60 }, (_, n) => `test ${name()}::case_${n} ... ok`).join("\n"), { status: "completed", truncated: false, exit: 0 }],
    ["read", { filePath: file, offset: 1, limit: 200 }, code(200), {}],
    ["edit", { filePath: file, oldString: words(6), newString: words(9) }, "Edit applied.", { diff: `--- a/${file}\n+++ b/${file}\n@@ -1,40 +1,40 @@\n` + code(40).split("\n").map((l, n) => (n % 3 ? " " : n % 2 ? "+" : "-") + l).join("\n") }],
  ][i % 3]
  return { type: "tool", id: `call_${i}`, name: kind, executed: false, state: { status: "completed", input, content: [{ type: "text", text }], metadata }, time: { created: at, ran: at + 5, completed: at + 400 } }
}

const now = Date.now()
const tokens = { input: 900, output: 300, reasoning: 0, cache: { read: 0, write: 0 } }
// Identifiers sort in the order of the messages.
let serial = 0
const id = (kind) => `${kind}_${(now - 90 * 86400_000 + ++serial).toString(16).padStart(12, "0")}${String(serial).padStart(14, "0")}`
function conversation(count, tools, end) {
  const rows = []
  for (let i = 0; i < count; i++) {
    const at = end - (count - i) * 30_000
    if (i % 2 === 0) { rows.push({ id: id("msg"), type: "user", time: { created: at }, text: `${sentence(20)}\n\n${sentence(12)}` }); continue }
    const turn = (i - 1) / 2, turns = count / 2
    const used = Math.floor((turn + 1) * tools / turns) > Math.floor(turn * tools / turns)
    rows.push({ id: id("msg"), type: "assistant", agent: "build", model: { id: "trial", providerID: "trial" }, time: { created: at, firstToken: at + 200, streamed: at + 2000, completed: at + 2500 },
      content: [...(used ? [{ type: "text", text: sentence(12) }, tool(turn, at)] : []), { type: "text", text: answer(turn) }], finish: "stop", rawFinish: "stop", cost: 0, tokens })
  }
  return rows
}
const daemon = (method, route, body) => call(opencode, { authorization }, method, route, body).then((r) => r.value)
async function keep(directory, title, messages, updated) {
  const info = { ...template.info, id: id("ses"), title, outcome: "succeeded", time: { created: updated - 3600_000, updated, idle: updated } }
  await daemon("POST", "/api/experimental/session/import", { info, messages, location: { directory } })
}

// Straight into the database: the import takes one session at a time. Each is a copy of a conversation of two messages,
// under a conversation or, one in ten, under another subagent, in the same checkout.
async function subagents() {
  const { DatabaseSync } = await import("node:sqlite")
  const db = new DatabaseSync(path.join(root, "opencode.db"), { timeout: 30_000 })
  const all = db.prepare("select s.* from session_v2 s join project p on p.id = s.project_id where p.worktree = ? order by s.id").all(main.replaceAll("\\", "/"))
  const model = all.find((s) => s.title.endsWith(" 50"))
  const messages = db.prepare("select * from session_message where session_id = ? order by seq").all(model.id)
  const insert = (table, row) => db.prepare(`insert into ${table} (${Object.keys(row)}) values (${Object.keys(row).map(() => "?")})`).run(...Object.values(row))
  db.exec("begin immediate")
  for (let i = 0; i < SUBAGENTS; i++) {
    const parent = all[random(i % 10 ? SESSIONS : all.length)], at = now - random(90 * 86400) * 1000
    const row = { ...model, id: id("ses"), slug: `${model.slug}-${i}`, parent_id: parent.id, directory: parent.directory, path: parent.path, agent: "general",
      title: `${sentence(5).slice(0, -1)} ${i} (@general subagent)`, time_created: at - 60_000, time_updated: at, time_idle: at }
    insert("session_v2", row)
    insert("event_sequence", { aggregate_id: row.id, seq: 20, owner_id: null })
    for (const m of messages) insert("session_message", { ...m, id: id("msg"), session_id: row.id, time_created: at, time_updated: at })
    all.push(row)
  }
  db.exec("commit")
  db.close()
}

for (const folder of folders.slice(1)) {
  fs.mkdirSync(folder)
  fs.writeFileSync(path.join(folder, "README.md"), `# ${path.basename(folder)}\n`)
}
const checkouts = [main]
for (let i = 1; i < CHECKOUTS; i++) {
  checkouts.push(path.join(main, ".codenomad", "worktrees", `feature-${i}`))
  execFileSync("git", ["-C", main, "worktree", "add", "-q", "-b", `feature-${i}`, checkouts[i]], { windowsHide: true })
}
const { data: first } = await daemon("POST", "/api/session", { title: "template", location: { directory: main } })
const { data: template } = await daemon("GET", `/api/experimental/session/${first.id}/export`)
await daemon("DELETE", `/api/session/${first.id}`)
const heavy = conversation(MESSAGES, TOOLS, now - 60_000)
const work = []
for (let i = 1; i < SESSIONS; i++) work.push([i < 40 ? main : checkouts[i % CHECKOUTS], `${sentence(4).slice(0, -1)} ${i}`, conversation(i < 40 ? 20 : 2, i < 40 ? 4 : 0, now - i * 3600_000), now - i * 3600_000])
for (const folder of folders.slice(1)) for (let i = 1; i <= OTHERS; i++) work.push([folder, `${path.basename(folder)} ${i}`, conversation(20, 4, now - i * 7200_000), now - i * 7200_000])
await Promise.all(Array.from({ length: 8 }, async () => { for (let w; (w = work.shift()); ) await keep(...w) }))
// Last, so the list shows it first.
await keep(main, "Heavy conversation", heavy, now)
if (SUBAGENTS) await subagents()
console.log(`${heavy.length} messages, ${heavy.reduce((n, m) => n + (m.content ?? []).filter((c) => c.type === "tool").length, 0)} tool calls, ${Math.round(JSON.stringify(heavy).length / 1024)} KB; ${SESSIONS} conversations; ${folders.length} projects; ${SUBAGENTS} subagents; ${CHECKOUTS} checkouts`)
