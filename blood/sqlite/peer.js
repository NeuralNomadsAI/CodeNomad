// Another program with the database open, as OpenCode has: bun:sqlite, WAL, no patience.
// Commits for `ms`, each row a transaction, and tells what it met. Any wait would be a failure:
// its busy timeout is 0.
import { Database } from "bun:sqlite"
const [path, ms] = [process.argv[2], Number(process.argv[3])]
const db = new Database(path, { create: true })
db.exec("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=0; PRAGMA wal_autocheckpoint=50")
db.exec("CREATE TABLE IF NOT EXISTS item(id INTEGER PRIMARY KEY, body TEXT); CREATE TABLE IF NOT EXISTS total(n INTEGER)")
db.exec("INSERT INTO total SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM total)")
console.log("ready")
const insert = db.prepare("INSERT INTO item(body) VALUES (?)"), count = db.prepare("UPDATE total SET n = n + 1")
let commits = 0, busy = 0, slowest = 0
const end = performance.now() + ms
while (performance.now() < end) {
  const start = performance.now()
  try {
    db.transaction(() => { insert.run("x".repeat(2000)); count.run() }).immediate()
    commits++
  } catch (error) {
    if (!String(error.code).startsWith("SQLITE_BUSY")) throw error
    busy++
  }
  slowest = Math.max(slowest, performance.now() - start)
  if (commits % 20 === 0) await Bun.sleep(1)
}
console.log([commits, busy, Math.round(slowest)].join(" "))
db.close()
