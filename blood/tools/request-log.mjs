// A plain-HTTP relay between an application and its server that writes what is asked, one JSON line per request:
// when it began and ended, method, path, status, bytes sent and received. An event stream or a socket adds a
// line every ten seconds with the bytes since the last one. try.ps1 -Log puts it in front of the server and of OpenCode.
// node request-log.mjs <server port> <listening port> <file>
import fs from "node:fs"
import http from "node:http"
import net from "node:net"

const [to, listen, file] = process.argv.slice(2)
const out = fs.createWriteStream(file, { flags: "a" })
const write = (line) => out.write(JSON.stringify(line) + "\n")
const host = `127.0.0.1:${to}`
const ours = (headers) => ({ ...headers, host, ...(headers.origin ? { origin: `http://${host}` } : {}) })

// Counts a long answer as it goes.
function every(line, total) {
  let last = 0
  return setInterval(() => { write({ ...line, part: true, at: Date.now(), received: total() - last }); last = total() }, 10_000)
}

const server = http.createServer((request, response) => {
  const line = { at: Date.now(), method: request.method, path: request.url, sent: 0 }
  let received = 0, ticking
  const up = http.request({ host: "127.0.0.1", port: to, method: request.method, path: request.url, headers: ours(request.headers), agent: false }, (answer) => {
    line.status = answer.statusCode
    if (String(answer.headers["content-type"]).startsWith("text/event-stream")) ticking = every({ method: line.method, path: line.path }, () => received)
    response.writeHead(answer.statusCode, answer.headers)
    answer.on("data", (d) => { received += d.length })
    answer.pipe(response)
  })
  request.on("data", (d) => { line.sent += d.length })
  request.pipe(up)
  up.on("error", () => response.destroy())
  response.on("close", () => { clearInterval(ticking); up.destroy(); write({ ...line, end: Date.now(), received, stream: !!ticking }) })
})

server.on("upgrade", (request, socket, head) => {
  const line = { at: Date.now(), method: "UPGRADE", path: request.url, sent: 0 }
  let received = 0
  const up = net.connect(+to, "127.0.0.1", () => {
    const headers = Object.entries(ours(request.headers)).map(([k, v]) => `${k}: ${v}\r\n`).join("")
    up.write(`${request.method} ${request.url} HTTP/1.1\r\n${headers}\r\n`)
    up.write(head)
    socket.pipe(up)
    up.pipe(socket)
  })
  const ticking = every({ method: line.method, path: line.path }, () => received)
  socket.on("data", (d) => { line.sent += d.length })
  up.on("data", (d) => { received += d.length })
  const done = () => { clearInterval(ticking); socket.destroy(); up.destroy(); if (!line.end) write({ ...line, end: (line.end = Date.now()), received, stream: true }) }
  for (const s of [socket, up]) s.on("close", done).on("error", done)
})
server.listen(+listen, "127.0.0.1")
