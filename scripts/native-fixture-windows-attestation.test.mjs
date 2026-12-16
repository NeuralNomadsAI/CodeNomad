import assert from "node:assert/strict"
import { once } from "node:events"
import { Agent, createServer, get } from "node:http"
import test from "node:test"
import { createAttestedFetch, createAttestedRelay } from "./native-fixture-http.mjs"
import { startFixtureSocketAttestation } from "./native-fixture-windows-attestation.mjs"

test("the Windows relay forwards only between owned sockets and reuses a verified upstream connection", {
  skip: process.platform !== "win32",
}, async () => {
  const sockets = new Set()
  let requests = 0
  const daemon = createServer((request, response) => {
    sockets.add(request.socket)
    requests++
    response.end("fixture")
  })
  const client = new Agent({ keepAlive: true })
  const status = origin => new Promise((resolve, reject) => {
    const request = get(origin, { agent: client, signal: AbortSignal.timeout(10_000) }, response => {
      response.resume()
      response.on("end", () => resolve(response.statusCode))
      response.on("error", reject)
    })
    request.on("error", reject)
  })
  const relays = []
  let attestation, direct
  try {
    daemon.listen(0, "127.0.0.1")
    await once(daemon, "listening")
    const origin = `http://127.0.0.1:${daemon.address().port}`
    const wrongPid = process.pid === 1 ? 2 : 1
    const wrong = await createAttestedRelay(origin, wrongPid)
    relays.push(wrong)
    assert.equal(await status(wrong.origin), 502)
    attestation = startFixtureSocketAttestation()
    const relay = await createAttestedRelay(origin, process.pid, { requireClientAttestation: true, socketAttestation: attestation })
    relays.push(relay)
    assert.equal(await status(relay.origin), 403)
    assert.equal(requests, 0)
    await relay.allowClientPid(process.pid)
    assert.equal(await status(relay.origin), 200)
    assert.equal(await status(relay.origin), 200)
    assert.deepEqual([requests, sockets.size], [2, 1])
    await relay.close()
    direct = createAttestedFetch(origin, daemon.address().port, process.pid, attestation)
    assert.equal(await (await direct(origin)).text(), "fixture", "A fresh direct socket can still use the shared helper after the relay closes")
  } finally {
    client.destroy()
    await direct?.close()
    await Promise.all(relays.map(relay => relay.close()))
    await attestation?.close()
    await new Promise(resolve => daemon.close(resolve))
  }
})
