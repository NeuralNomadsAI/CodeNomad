// A server as slow to list worktrees as one on a large repository, for try.ps1 -Slow: passes everything to the server,
// holds its worktree answers, and writes when each request was answered.
// node try-slow.mjs <server url> <ms> <port file> <log>
import http from "node:http"
import fs from "node:fs"

const [target, hold, portFile, log] = process.argv.slice(2)
const server = http.createServer((asked, answer) => {
  const upstream = new URL(asked.url, target)
  const started = Date.now()
  const slow = asked.method === "GET" && /\/worktrees$/.test(upstream.pathname)
  const passed = http.request(upstream, { method: asked.method, headers: { ...asked.headers, host: upstream.host } }, (got) => {
    setTimeout(() => {
      answer.writeHead(got.statusCode, got.headers)
      // An event stream says nothing for a while: its headers must not wait for its first words.
      answer.flushHeaders()
      got.pipe(answer)
      got.on("end", () => {
        fs.appendFileSync(log, `${Date.now()} ${Date.now() - started} ${got.statusCode} ${upstream.pathname.split("/").slice(-2).join("/")}${upstream.search}\n`)
      })
    }, slow ? Math.max(0, Number(hold) - (Date.now() - started)) : 0)
  })
  passed.on("error", () => answer.destroy())
  answer.on("close", () => passed.destroy())
  asked.pipe(passed)
})
server.listen(0, "127.0.0.1", () => fs.writeFileSync(portFile, String(server.address().port)))
