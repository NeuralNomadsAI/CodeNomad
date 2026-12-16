import assert from "node:assert/strict"
import { createHash, randomUUID } from "node:crypto"
import { writeFileSync } from "node:fs"
import { createServer } from "node:http"
import path from "node:path"

const listeners = new Map()
const route = /^\/__codenomad_fixture\/([0-9a-f-]{36})\/([0-9a-f-]{36})$/

// Only fixture-owned mocks and PID-attested relays expose the bootstrap challenge.
export function fixtureEndpoint(handler) {
  const proofs = new Map()
  const server = createServer((req, res) => {
    const challenge = req.method === "GET" && route.exec(req.url)
    if (!challenge) return handler(req, res)
    const secret = proofs.get(challenge[1])
    if (!secret) { res.writeHead(404).end(); return }
    proofs.delete(challenge[1])
    res.end(createHash("sha256").update(secret + ":" + challenge[2]).digest("hex"))
  })
  server.once("listening", () => {
    const { address, port } = server.address()
    if (address !== "127.0.0.1") return
    const origin = `http://${address}:${port}`
    listeners.set(origin, proofs)
    server.once("close", () => { if (listeners.get(origin) === proofs) listeners.delete(origin) })
  })
  return server
}

export function authorizeFixtureEndpoint(env, root) {
  const proofs = listeners.get(new URL(env.CNRS_FIXTURE_URL).origin)
  assert(proofs, "The fixture endpoint must be an owned mock or attested relay")
  const id = randomUUID()
  const secret = randomUUID()
  const file = path.join(root, `.fixture-daemon-${id}.json`)
  writeFileSync(file, JSON.stringify({ id, secret }), { flag: "wx", mode: 0o600 })
  proofs.set(id, secret)
  env.CNRS_FIXTURE_PROOF = file
}
