import assert from "node:assert/strict"
import { setTimeout as delay } from "node:timers/promises"
import { isRpcError } from "@opencode/client"
import { fixturePaginationGuard } from "./native-fixture-guards.mjs"

// Windows may still have the daemon's -shm mapped after supervisor exit.
// Retry only the schema read (SQLITE_IOERR_TRUNCATE), before the caller writes.
export async function openStoppedPruningDatabase(open, platform = process.platform) {
  for (let attempt = 0; ; attempt++) {
    let db
    try {
      db = open()
      db.prepare("SELECT 1 FROM sqlite_schema LIMIT 1").get()
      return db
    } catch (error) {
      db?.close()
      if (platform !== "win32" || error?.errcode !== 1546 || attempt >= 40) throw error
      await delay(50)
    }
  }
}

export async function* pruningPages(rpc, method, input = {}) {
  const acceptCursor = fixturePaginationGuard()
  let cursor
  do {
    const page = await rpc(method, cursor ? { ...input, cursor } : input)
    cursor = page.cursor
    if (cursor) acceptCursor(method === "outline" ? `${cursor.after}:${cursor.through}` : cursor)
    yield page
  } while (cursor)
}

export async function checkPruneBatch(rpc, input) {
  const result = await rpc("pruneBatch", input)
  assert.equal(result.results.length, input.candidates.length, "one prune receipt per candidate")
  for (const [index, { messageID, result: receipt }] of result.results.entries()) {
    const candidate = input.candidates[index]
    assert.equal(messageID, candidate.messageID)
    assert.equal(receipt.status, "pruned", JSON.stringify(receipt))
    assert.equal(receipt.messageID, messageID)
    assert.equal(receipt.removedCount, candidate.toolCount + candidate.reasoningCount)
  }
  assert.deepEqual(await rpc("pruneBatch", input), result, "batch receipts survive identical retries")
}

export async function pruningRpcWithdrawn(preview) {
  try {
    await preview()
    return false
  } catch (error) {
    if (isRpcError(error) && error.type === "rpc.unavailable") return true
    throw error
  }
}
