// A trial at the size of a large project, with invented names: thousands of sessions, nearly all of them subagents, in
// hundreds of checkouts, in seconds and without messages (heavy-fill.mjs writes some, in minutes); then agents that work
// at once. Only a trial's throwaway profile is ever given to it.
// try.ps1 -Fill try-scale.mjs
// node try-scale.mjs work <service.json> <repository> <seconds> [agents]
import fs from "node:fs"
import path from "node:path"
import { execFileSync } from "node:child_process"

const [what, source, repository = process.env.TRY_REPO, ...counts] = process.argv.slice(2)
const pause = (ms) => new Promise((done) => setTimeout(done, ms))

async function fill(sessions = 19200, checkouts = 212) {
  // The second run is for what the server holds.
  if (process.env.TRY_SERVER) return
  const made = await fetch(`${process.env.TRY_OPENCODE}/api/session`, {
    method: "POST", headers: { authorization: process.env.TRY_AUTH, "content-type": "application/json" },
    body: JSON.stringify({ location: { directory: repository }, title: "An old conversation" }),
  })
  if (!made.ok) throw new Error(`${made.status} ${await made.text()}`)
  // Git reads a linked checkout from four small files: writing them takes a second, `git worktree add` minutes.
  const git = path.join(repository, ".git")
  const head = execFileSync("git", ["-C", repository, "rev-parse", "HEAD"], { encoding: "utf8" }).trim()
  const folders = [repository]
  const refs = []
  for (let i = 1; i < checkouts; i++) {
    const name = `feature-${i}`
    const folder = path.join(repository, ".codenomad", "worktrees", name)
    const own = path.join(git, "worktrees", name)
    fs.mkdirSync(folder, { recursive: true })
    fs.mkdirSync(own, { recursive: true })
    fs.writeFileSync(path.join(folder, ".git"), `gitdir: ${own.replaceAll("\\", "/")}\n`)
    fs.copyFileSync(path.join(repository, "README.md"), path.join(folder, "README.md"))
    fs.copyFileSync(path.join(git, "index"), path.join(own, "index"))
    fs.writeFileSync(path.join(own, "gitdir"), `${path.join(folder, ".git").replaceAll("\\", "/")}\n`)
    fs.writeFileSync(path.join(own, "commondir"), "../..\n")
    fs.writeFileSync(path.join(own, "HEAD"), `ref: refs/heads/${name}\n`)
    refs.push(`${head} refs/heads/${name}`)
    folders.push(folder)
  }
  fs.appendFileSync(path.join(git, "info", "exclude"), ".codenomad/\n")
  fs.writeFileSync(path.join(git, "packed-refs"), `# pack-refs with: peeled fully-peeled sorted \n${refs.sort((a, b) => a.slice(41) < b.slice(41) ? -1 : 1).join("\n")}\n`)

  const { DatabaseSync } = await import("node:sqlite")
  const db = new DatabaseSync(path.join(process.env.TRY_ROOT, "opencode.db"))
  db.exec("PRAGMA busy_timeout = 10000")
  // Copies of a session OpenCode made itself, so that every other column is as it wants it.
  const row = db.prepare("SELECT * FROM session_v2 ORDER BY time_created LIMIT 1").get()
  const names = Object.keys(row)
  const add = db.prepare(`INSERT INTO session_v2 (${names.map((n) => `"${n}"`).join(",")}) VALUES (${names.map(() => "?").join(",")})`)
  const words = ["Review the payment form", "Look for slow queries", "Write the release notes", "Check the French texts", "Fix the flaky test", "Compare two parsers", "Read the crash report"]
  const id = (i) => `ses_scale${String(i).padStart(21, "0")}`
  db.exec("BEGIN IMMEDIATE")
  for (let i = 0; i < sessions; i++) {
    const main = i - (i % 60)
    const time = row.time_created - 60_000 * (i + 1)
    const folder = folders[(i * 7) % folders.length].replaceAll("\\", "/")
    add.run(...names.map((n) => ({
      id: id(i), parent_id: i === main ? null : id(main), slug: `scale-${i}`, directory: folder, title: `${words[i % words.length]} ${i}`,
      time_created: time, time_updated: time, time_idle: time, idle_outcome: i % 25 === 3 ? "interrupted" : "succeeded",
      time_archived: i % 60 === 0 && i % 7 === 3 ? time : null,
    }[n] ?? (["parent_id", "time_archived"].includes(n) ? null : row[n]))))
  }
  db.exec("COMMIT")
  db.close()
  console.log(`${sessions} sessions, ${checkouts} checkouts`)
}

async function work(seconds, agents = 10) {
  const service = JSON.parse(fs.readFileSync(source, "utf8"))
  const headers = { authorization: "Basic " + Buffer.from(`opencode:${service.password}`).toString("base64"), "content-type": "application/json" }
  const ask = async (route, body) => {
    const answer = await fetch(service.url.replace(/\/$/, "") + route, { method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body) })
    if (!answer.ok) throw new Error(`${route}: ${answer.status} ${await answer.text()}`)
    return (await answer.json()).data
  }
  const end = Date.now() + seconds * 1000
  let turns = 0
  await Promise.all(Array.from({ length: agents }, async (_, n) => {
    const session = await ask("/api/session", { location: { directory: repository }, title: `Agent ${n + 1}` })
    while (Date.now() < end) {
      // Half stream without a pause; the others start and end turns, and subagents, all the time.
      await ask(`/api/session/${session.id}/prompt`, { text: n % 2 ? "a long answer" : n % 4 ? "explore" : "an answer" })
      const sent = Date.now()
      await pause(300)
      while (Date.now() < end && Date.now() - sent < 60_000 && (await ask(`/api/session/${session.id}/message?limit=1&order=desc`))[0]?.type !== "idle") await pause(300)
      turns++
    }
  }))
  console.log(`${agents} agents, ${turns} turns`)
}

await (what === "work" ? work : fill)(...counts.map(Number))
