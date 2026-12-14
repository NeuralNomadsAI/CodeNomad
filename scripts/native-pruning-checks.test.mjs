import assert from "node:assert/strict"
import { test } from "node:test"
import { OpenCode } from "@opencode/client"
import { checkPruneBatch, openStoppedPruningDatabase, pruningPages, pruningRpcWithdrawn } from "./native-pruning-checks.mjs"

test("Windows restart closes a mapped SQLite handle and returns only a readable connection", async () => {
  const mapped = Object.assign(new Error("disk I/O error"), { errcode: 1546 })
  let closed = false, readable = false
  const first = { prepare() { throw mapped }, close() { closed = true } }
  const next = { prepare: () => ({ get() { readable = true } }) }
  const db = await openStoppedPruningDatabase(() => closed ? next : first, "win32")
  assert.equal(db, next)
  assert.equal(readable, true)
})

test("restart surfaces persistent truncate errors and never retries other I/O failures", { timeout: 5_000 }, async () => {
  for (const [platform, errcode] of [["linux", 1546], ["win32", 10], ["win32", 1546]]) {
    const failure = Object.assign(new Error("disk I/O error"), { errcode })
    let attempts = 0
    await assert.rejects(openStoppedPruningDatabase(() => { attempts++; throw failure }, platform), error => error === failure)
    if (platform === "win32" && errcode === 1546) assert(attempts > 1)
    else assert.equal(attempts, 1)
  }
})

for (const method of ["history", "images", "outline"]) {
  test(`${method} stops before requesting a repeated cursor`, async () => {
    const cursors = method === "outline"
      ? [{ after: 1, through: 3 }, { after: 2, through: 3 }, { through: 3, after: 1 }]
      : ["a", "b", "a"]
    const requests = []
    const rpc = async (name, input) => {
      assert.equal(name, method)
      requests.push(input)
      return { cursor: cursors[requests.length - 1] ?? null }
    }
    const input = { sessionID: "ses_fixture" }
    await assert.rejects(Array.fromAsync(pruningPages(rpc, method, input)), /repeated a nonterminal cursor/)
    assert.deepEqual(requests, [input, { ...input, cursor: cursors[0] }, { ...input, cursor: cursors[1] }])
  })
}

test("each scan includes the terminal page and can reuse a previous scan's cursors", async () => {
  const pages = [{ cursor: "next" }, { cursor: null }]
  const rpc = async (_, { cursor }) => pages[cursor ? 1 : 0]
  for (let scan = 0; scan < 2; scan++) assert.deepEqual(await Array.fromAsync(pruningPages(rpc, "images")), pages)
})

const candidates = ["msg_a", "msg_b"].map(messageID => ({ messageID, toolCount: 1, reasoningCount: 1, revision: "a".repeat(64) }))
const batch = { sessionID: "ses_fixture", candidates }
const receipts = candidates.map(({ messageID }) => ({
  messageID, result: { status: "pruned", messageID, removedCount: 2, revision: "b".repeat(64) },
}))

test("identical retries cannot certify an empty or misattributed prune batch", async () => {
  const [first, second] = receipts
  for (const results of [
    [], [first], [first, first], [{ ...first, result: second.result }, second],
    [first, { ...second, result: { status: "blocked", reason: "unavailable" } }],
    [first, { ...second, result: { ...second.result, removedCount: 1 } }],
  ]) {
    await assert.rejects(checkPruneBatch(async () => ({ results }), batch), assert.AssertionError)
  }
})

test("the retry must reproduce every receipt", async () => {
  let calls = 0
  await checkPruneBatch(async (method, input) => {
    assert.equal(method, "pruneBatch")
    assert.deepEqual(input, batch)
    calls++
    return { results: structuredClone(receipts) }
  }, batch)
  assert.equal(calls, 2)
  const replies = [receipts, []]
  await assert.rejects(checkPruneBatch(async () => ({ results: replies.shift() }), batch), /identical retries/)
})

test("a timeout after lease expiry is not evidence that the RPC was withdrawn", async () => {
  const timeout = new Error("RPC preview timed out")
  await assert.rejects(pruningRpcWithdrawn(async () => { throw timeout }), error => error === timeout)
})

test("only a declared unavailable RPC proves withdrawal", async () => {
  const probe = type => {
    const client = OpenCode.make({ baseUrl: "http://fixture.invalid",
      fetch: async () => Response.json({ _tag: "RpcError", type, message: "fixture" }, { status: 400 }) })
    return pruningRpcWithdrawn(() => client.rpc.call({ rpcID: "codenomad.session-pruning", method: "preview", input: {}, location: { directory: "/fixture" } }))
  }
  assert.equal(await pruningRpcWithdrawn(async () => ({ output: {} })), false)
  assert.equal(await probe("rpc.unavailable"), true)
  await assert.rejects(probe("rpc.method_not_found"), error => error.type === "rpc.method_not_found")
})
