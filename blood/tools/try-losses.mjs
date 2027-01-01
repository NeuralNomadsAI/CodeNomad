// Opens the application of try-losses.ps1 and stands between it and its server. Its second port takes orders:
// /cut closes every connection, /hold leaves them open and silent as after a sleep.
import net from "node:net"
import http from "node:http"
import fs from "node:fs"
import { spawn } from "node:child_process"

const target = Number(new URL(process.argv[2]).port)
const pairs = new Set()
const proxy = net.createServer((near) => {
  const far = net.connect(target, "127.0.0.1")
  const pair = { near, far, held: false }
  pairs.add(pair)
  const end = () => {
    if (pair.held) return
    near.destroy()
    far.destroy()
    pairs.delete(pair)
  }
  for (const s of [near, far]) s.on("error", end).on("close", end)
  // The server only answers to its own address; both ports have five digits.
  near.on("data", (d) => { if (!pair.held) far.write(Buffer.from(d.toString("latin1").replaceAll(`127.0.0.1:${proxy.address().port}`, `127.0.0.1:${target}`), "latin1")) })
  far.pipe(near)
})
const orders = http.createServer((req, res) => {
  for (const pair of [...pairs]) {
    if (req.url === "/cut") { pair.near.destroy(); pair.far.destroy() }
    if (req.url === "/hold") { pair.held = true; pair.far.unpipe(); pair.far.destroy() }
  }
  res.end(String(pairs.size))
})
proxy.listen(0, "127.0.0.1", () => orders.listen(0, "127.0.0.1", () => {
  fs.writeFileSync(process.argv[3], String(orders.address().port))
  spawn(process.argv[4], [`http://127.0.0.1:${proxy.address().port}`], { stdio: "inherit" }).on("exit", (code) => process.exit(code ?? 1))
}))
