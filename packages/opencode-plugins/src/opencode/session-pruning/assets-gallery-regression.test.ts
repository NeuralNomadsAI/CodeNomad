import assert from "node:assert/strict"
import { test } from "node:test"
import { assetsResultSchema } from "./assets-contract"
import { listGalleryImages } from "./assets-gallery"
import { imagesResultSchema } from "./assets-gallery-contract"
import { A_CALL, A_NOTICE, A_READ, galleryKey, openFixture, sha, signal, type Fixture } from "./assets-gallery-fixture"
import { listSessionAssets } from "./assets-store"

function icon() {
  const f = openFixture("plain")
  f.raw.prepare("DELETE FROM session_message WHERE seq > ?").run(A_READ)
  return f
}

async function firstGeneration(f: Fixture) {
  const entry = (await f.walk()).all.find(item => item.kind === "generation" && item.target.messageID === f.row(A_CALL).id)
  assert(entry?.kind === "generation")
  return entry
}

function codeModeIcon() {
  const f = icon()
  const call = f.call()
  const execute = {
    type: "tool", name: "execute", id: call.id, time: call.time,
    state: { status: "completed", metadata: { toolCalls: [{ tool: "generate_image", status: "completed", input: call.state.input }] } },
  }
  f.update(f.row(A_CALL).id, { content: [execute] })
  const retry = () => {
    const ran = f.row(A_READ).time_created + 1000
    f.insert("msg_retry", "assistant", 15, ran, { content: [{ ...execute, id: "retry", time: { ran, completed: ran + 1 } }] })
    f.noticeFor(16, "retry", ran + 10)
  }
  return { f, retry, job: call.state.metadata.jobID, direct: call }
}

function delayedNotice(older: number, between: number) {
  const { f, job, direct } = codeModeIcon()
  const time = f.row(A_NOTICE).time_created
  f.raw.prepare("UPDATE session_message SET seq=seq+? WHERE seq>=?").run(between, A_NOTICE)
  for (let n = 0; n < between; n++) f.insert(`msg_intermediate_${n}`, "assistant", A_CALL + 1 + n, time - between + n, { content: [] })
  f.raw.exec("UPDATE session_message SET seq=seq+100")
  for (let n = 0; n < older; n++) f.insert(`msg_older_${n}`, "assistant", n + 1, n, { content: [] })
  return { f, job, direct, read: 100 + A_READ + between }
}

for (const kind of ["execute", "direct"]) {
  test(`a late ${kind} notice cannot identify a second generation at the pairing boundary`, async () => {
    for (const between of [31, 32]) {
      const { f, job, direct, read } = delayedNotice(0, between)
      try {
        const second = f.json(100 + A_CALL).content[0]
        second.id = "second"
        second.time.ran++
        second.state.metadata.toolCalls[0].input.prompt = "second prompt"
        if (kind === "direct") f.update(f.row(100 + A_CALL).id, { content: [direct] })
        const id = `msg_intermediate_${between - 1}`
        f.update(id, { content: [second] })
        const verify = async (window: number) => {
          const { all } = await f.walk(true, window)
          const retry = all.find(item => item.target.messageID === id)
          const image = all.find(item => item.kind === "image")
          assert(retry?.kind === "generation" && image?.kind === "image")
          assert.equal(retry.outcome, "unknown")
          assert.notEqual(retry.key, galleryKey(f.sessionID, job))
          assert.deepEqual([image.origin, image.generationKey, image.prompt], ["unverifiable", undefined, undefined])
          return retry.target
        }
        const target = await verify(32)
        const refused = { status: "refused", reason: "unverifiable" }
        assert.deepEqual(await f.reference(target), refused)
        assert.deepEqual(await f.reference(f.readTarget(read)), refused)
        assert.deepEqual(await verify(1), target)
        for (let n = 0; n < 31; n++) f.insert(`msg_later_${n}`, "assistant", 200 + n, Date.now(), { content: [] })
        assert.deepEqual(await verify(32), target)
      } finally { f.close() }
    }
  })
}

for (const size of [65536, 65537]) test(`a ${size}-byte intervening projection has one decision across pages and references`, async () => {
  const { f, job, read } = delayedNotice(0, 1)
  try {
    const toolCalls = Array.from({ length: 60 }, (_, n) => ({
      tool: "generate_image", status: "completed", input: { path: `${n}-${"x".repeat(990)}.png` },
    }))
    const part = { type: "tool", name: "execute", time: { ran: 1 }, state: { status: "completed", metadata: { jobID: null, path: null, toolCalls } } }
    toolCalls[0].input.path += "x".repeat(size - Buffer.byteLength(JSON.stringify([part])))
    f.update("msg_intermediate_0", { content: [part] })
    const items = async (window: number) => {
      const { all } = await f.walk(true, window)
      const generation = all.find(item => item.target.messageID === f.row(100 + A_CALL).id)
      const image = all.find(item => item.kind === "image")
      assert(generation?.kind === "generation" && image?.kind === "image")
      return { generation, image }
    }
    const together = await items(32), proven = size === 65536
    assert.equal(together.generation.outcome, proven ? "completed" : "unknown")
    assert.equal(together.image.origin, proven ? "proven" : "unverifiable")
    assert.equal(together.image.generationKey, proven ? galleryKey(f.sessionID, job) : undefined)
    for (const target of [together.generation.target, f.readTarget(read)])
      assert.equal((await f.reference(target)).status, proven ? "path" : "refused")
    assert.deepEqual(await items(1), together)
    for (let n = 0; n < 30; n++) f.insert(`msg_later_${n}`, "assistant", 200 + n, Date.now(), { content: [] })
    assert.deepEqual(await items(32), together)
    f.raw.exec("DELETE FROM session_message WHERE id='msg_later_29'")
    assert.deepEqual(await items(32), together)
  } finally { f.close() }
})

for (const [older, between] of [[31, 1], [32, 1], [31, 2], [31, 12], [31, 30]]) {
  test(`Code Mode single-row page identity with ${older} prior and ${between} intervening messages`, async () => {
    const { f, job } = delayedNotice(older, between)
    try {
      const generation = (await f.walk()).all.find(item => item.kind === "generation")
      assert(generation?.kind === "generation" && generation.outcome === "completed")
      assert.equal(generation.key, galleryKey(f.sessionID, job))
      assert.deepEqual((await f.walk(false, 1)).all.find(item => item.kind === "generation"), generation)
    } finally { f.close() }
  })

  test(`Code Mode reference with ${older} prior and ${between} intervening messages`, async () => {
    const { f } = delayedNotice(older, between)
    try {
      const generation = (await f.walk()).all.find(item => item.kind === "generation")
      assert(generation?.kind === "generation" && generation.outcome === "completed")
      f.loads.length = 0
      assert.deepEqual(await f.reference(generation.target), { status: "path", path: ".codenomad/design/icon/icon-a.png" })
      assert.equal(f.loads.filter(load => load.args.includes("msg_intermediate_0")).length, 1)
    } finally { f.close() }
  })
}

for (const between of [1, 2]) test(`a Code Mode notice delayed by ${between} messages keeps the read linked across full pages`, async () => {
  const { f, job, read } = delayedNotice(63, between)
  try {
    const append = (n: number) => f.insert(`msg_later_${n}`, "assistant", 200 + n, Date.now(), { content: [] })
    for (let n = 0; n < 30 - between; n++) append(n)
    const generation = (await f.walk()).all.find(item => item.kind === "generation")
    assert(generation?.kind === "generation" && generation.outcome === "completed")
    assert.equal(generation.key, galleryKey(f.sessionID, job))
    append(30 - between)
    const { all } = await f.walk()
    const image = all.find(item => item.kind === "image")
    assert(image?.kind === "image" && image.origin === "proven" && image.generationKey === generation.key)
    assert.deepEqual(all.find(item => item.kind === "generation"), generation)
    // An older read on the generation's page must not consume its notice budget.
    f.update("msg_older_32", f.json(read))
    assert.deepEqual((await f.walk()).all.find(item => item.kind === "generation"), generation)
  } finally { f.close() }
})

test("a read at the end of a continuation keeps the 64th proof row for its Code Mode writer", async () => {
  const { f, job } = delayedNotice(31, 0)
  try {
    const other = f.json(100 + A_CALL).content[0]
    other.id = "other"
    other.state.metadata.toolCalls[0].input.path = "other.png"
    f.insert("msg_other", "assistant", 150, Date.now(), { content: [other] })
    for (let n = 0; n < 30; n++) f.insert(`msg_later_${n}`, "assistant", 200 + n, Date.now(), { content: [] })
    const image = (await f.walk()).all.find(item => item.kind === "image")
    assert(image?.kind === "image" && image.origin === "proven" && image.generationKey === galleryKey(f.sessionID, job))
    for (let n = 0; n < 32; n++) f.insert(`msg_new_${n}`, "assistant", 300 + n, Date.now(), { content: [] })
    assert.deepEqual((await f.walk()).all.find(item => item.kind === "image"), image)
  } finally { f.close() }
})

test("a gap before a Code Mode notice leaves a previously resolved reference unverifiable", async () => {
  const { f } = codeModeIcon()
  try {
    const { target } = await firstGeneration(f)
    f.raw.prepare("UPDATE session_message SET seq=seq+100 WHERE seq>=?").run(A_NOTICE)
    for (let n = 0; n < 33; n++) f.insert(`msg_gap_${n}`, "assistant", 10 + n, n, { content: [] })
    assert.deepEqual(await f.reference(target), { status: "refused", reason: "unverifiable" })
    const paged = async () => (await f.walk(false, 1)).all.find(item => item.kind === "generation")
    const unresolved = await paged()
    assert.equal(unresolved?.outcome, "unknown")
    assert.deepEqual(await firstGeneration(f), unresolved)
    f.raw.exec("DELETE FROM session_message WHERE id='msg_gap_32'")
    assert.deepEqual((await paged())?.target, target)
  } finally { f.close() }
})

test("the forward scan projects only writer metadata and stops at its byte limit", async () => {
  const { f, job } = delayedNotice(31, 3)
  try {
    const first = await listGalleryImages(f.db, f.scope, undefined, false, signal(), 4)
    assert(first.status === "page" && first.cursor)
    const page = async () => {
      f.loads.length = 0
      const result = await listGalleryImages(f.db, f.scope, first.cursor!, false, signal(), 1)
      assert(result.status === "page" && result.entries[0]?.kind === "generation")
      assert(!f.loads.some(load => load.args.some(arg => String(arg).startsWith("msg_intermediate_"))))
      return result.entries[0]
    }
    const large = (size: number) => {
      const text = { type: "text", text: "" }
      const message = { content: [{ type: "tool", name: "execute", state: { content: [text] } }] }
      text.text = "x".repeat(size - Buffer.byteLength(JSON.stringify(message)))
      return message
    }
    f.update("msg_intermediate_0", large(11 * 1024 * 1024))
    f.update("msg_intermediate_1", large(11 * 1024 * 1024))
    f.update("msg_intermediate_2", large(10 * 1024 * 1024))
    assert.equal((await page()).key, galleryKey(f.sessionID, job))
    assert.equal((await f.walk()).all.find(item => item.kind === "generation")?.key, galleryKey(f.sessionID, job))
    f.update("msg_intermediate_2", large(10 * 1024 * 1024 + 1))
    assert.equal((await page()).outcome, "unknown")
    assert.equal((await f.walk()).all.find(item => item.kind === "generation")?.outcome, "unknown")
  } finally { f.close() }
})

for (const duplicateJob of [false, true]) test(`repeated execute IDs preserve their own notice intervals (duplicate job: ${duplicateJob})`, async () => {
  const { f, job } = codeModeIcon()
  try {
    const first = f.json(A_CALL).content[0], time = f.row(A_NOTICE).time_created
    const next = (id: string, ran: number) => ({ ...first, id, time: { ran, completed: ran + 1 } })
    const content = [first, next("second", time + 10)]
    f.noticeFor(15, "second", time + 15)
    if (duplicateJob) {
      content.push(next(first.id, time + 20))
      f.insert("msg_third_notice", "synthetic", 16, time + 25, f.json(15))
    } else content[1].id = first.id
    f.update(f.row(A_CALL).id, { content })
    const entries = (await f.walk()).all.filter(item => item.kind === "generation")
    assert.deepEqual(entries.map(item => item.outcome), duplicateJob ? ["completed", "unknown", "unknown"] : ["completed", "completed"])
    assert.equal(new Set(entries.map(item => item.key)).size, content.length)
    assert.equal(entries[0].key, galleryKey(f.sessionID, job))
    if (duplicateJob) {
      assert.deepEqual(await f.reference(entries[2].target), { status: "refused", reason: "unverifiable" })
    } else {
      assert.equal(entries[1].key, galleryKey(f.sessionID, "second"))
      assert.equal(entries[1].target.digest, sha(`${first.id}\0${0}\0second`))
      assert.equal((await f.reference(entries[1].target)).status, "path")
    }
  } finally { f.close() }
})

test("a pending writer with the same part ID cannot be skipped by a generation reference", async () => {
  const f = icon()
  try {
    const { target } = await firstGeneration(f)
    const pending = f.call()
    pending.state.metadata.jobID = "pending"
    f.update(target.messageID, { content: [f.call(), pending] })
    assert.deepEqual(await f.reference(target), { status: "refused", reason: "unverifiable" })
  } finally { f.close() }
})

test("empty job IDs cannot identify a Code Mode or competing direct generation", async () => {
  const { f, direct } = codeModeIcon()
  try {
    const notice = f.json(A_NOTICE)
    notice.metadata.jobID = ""
    f.update(f.row(A_NOTICE).id, notice)
    const execute = f.json(A_CALL).content[0]
    direct.id = "direct"
    direct.state.metadata.jobID = ""
    f.update(f.row(A_CALL).id, { content: [execute, direct] })
    const entries = (await f.walk()).all.filter(item => item.kind === "generation")
    assert.deepEqual(entries.map(item => [item.tool, item.outcome]), [["completed", "unknown"], ["unknown", "none"]])
    for (const entry of entries) assert.deepEqual(await f.reference(entry.target), { status: "refused", reason: "unverifiable" })
    f.update(f.row(A_CALL).id, { content: [execute] })
    assert.equal((await firstGeneration(f)).outcome, "unknown")
  } finally { f.close() }
})

test("two direct parts cannot both claim a single job notice", async () => {
  const f = icon()
  try {
    const second = f.call()
    second.id = "second"
    f.update(f.row(A_CALL).id, { content: [f.call(), second] })
    const entries = (await f.walk()).all.filter(item => item.kind === "generation")
    assert.deepEqual(entries.map(item => item.outcome), ["unknown", "unknown"])
    assert.notEqual(entries[0].key, entries[1].key)
    assert.equal(entries[1].target.digest, sha(`${second.id}\0${second.state.metadata.jobID}`))
    for (const entry of entries) assert.deepEqual(await f.reference(entry.target), { status: "refused", reason: "unverifiable" })
  } finally { f.close() }
})

test("a Code Mode job repeated in separate notice intervals identifies neither generation", async () => {
  const { f, retry, job } = codeModeIcon()
  try {
    retry()
    const generations = async (window: number) => (await f.walk(false, window)).all.filter(item => item.kind === "generation")
    const distinct = await generations(32)
    assert.deepEqual(distinct.map(item => item.key), [galleryKey(f.sessionID, "retry"), galleryKey(f.sessionID, job)])
    assert.equal((await f.reference(distinct[0].target)).status, "path")
    const duplicate = f.json(16)
    duplicate.metadata.jobID = job
    f.update(f.row(16).id, duplicate)
    for (const window of [1, 32]) {
      const entries = await generations(window)
      assert.deepEqual(entries.map(item => item.outcome), ["unknown", "unknown"])
      assert.notEqual(entries[0].key, entries[1].key)
      for (const entry of entries) {
        assert.notEqual(entry.key, galleryKey(f.sessionID, job))
        assert.deepEqual(await f.reference(entry.target), { status: "refused", reason: "unverifiable" })
      }
    }
  } finally { f.close() }
})

test("simultaneous completed notices for one file leave both direct references ambiguous", async () => {
  const f = icon()
  try {
    const other = f.call(), time = f.row(A_NOTICE).time_created
    other.id = "parallel"
    other.state.metadata.jobID = "parallel"
    f.insert("msg_parallel", "assistant", A_CALL + 1, other.time.ran, { content: [other] })
    f.noticeFor(A_NOTICE - 1, "parallel", time - 1)
    const entries = (await f.walk()).all.filter(item => item.kind === "generation")
    assert.equal(entries.length, 2)
    assert.equal((await f.reference(entries[1].target)).status, "path")
    assert.deepEqual(await f.reference(entries[0].target), { status: "refused", reason: "changed" })
    f.raw.prepare("UPDATE session_message SET time_created=? WHERE seq=?").run(time, A_NOTICE - 1)
    for (const entry of entries)
      assert.deepEqual(await f.reference(entry.target), { status: "refused", reason: "unverifiable" })
  } finally { f.close() }
})

test("a later Code Mode generation of the same file leaves the first job stable across pages", async () => {
  const { f, retry, job } = codeModeIcon()
  try {
    const first = await firstGeneration(f)
    assert.equal(first.outcome, "completed")
    assert.equal(first.key, galleryKey(f.sessionID, job))
    retry()
    f.fillers(29)
    assert.deepEqual(await firstGeneration(f), first)
    // The 33rd assistant message moves only the first generation onto the next page.
    f.insert("msg_last", "assistant", 230, Date.now(), { content: [{ type: "text", text: "ok" }] })
    const { all, pages } = await f.walk()
    assert.equal(pages, 2)
    const image = all.find(entry => entry.kind === "image")
    assert(image?.kind === "image" && image.generationKey === first.key)
    assert.deepEqual(all.find(entry => entry.target.messageID === first.target.messageID), first)
  } finally { f.close() }
})

test("a missing Code Mode notice cannot be replaced by a retry's notice from another page", async () => {
  const { f, retry } = codeModeIcon()
  try {
    retry()
    f.raw.prepare("DELETE FROM session_message WHERE seq=?").run(A_NOTICE)
    const { all } = await f.walk(false, 1)
    const first = all.find(entry => entry.target.messageID === f.row(A_CALL).id)
    assert(first?.kind === "generation")
    assert.equal(first.outcome, "unknown")
    assert.notEqual(first.key, galleryKey(f.sessionID, "retry"))
    // The retry itself now falls beyond the proof budget. Its notice is still visible.
    f.raw.prepare("UPDATE session_message SET seq=seq+100 WHERE seq>=15").run()
    f.fillers(62, 20)
    assert.deepEqual(await firstGeneration(f), first)
  } finally { f.close() }
})

test("a cancellation notice cannot establish that a previous write finished before the new generation", async () => {
  const f = icon()
  try {
    const { target } = await firstGeneration(f)
    const previous = f.call(), ran = f.row(4).time_created - 30
    previous.id = "previous"
    previous.state.metadata.jobID = "previous"
    previous.time = { created: ran, ran, completed: ran + 1 }
    f.insert("msg_previous", "assistant", 2, ran, { content: [previous] })
    const notice = f.json(A_NOTICE)
    notice.metadata.jobID = "previous"
    notice.metadata.state = "error"
    notice.text = "Image job ended"
    f.insert("msg_notice", "synthetic", 3, ran + 10, notice)
    assert.equal((await f.reference(target)).status, "path")
    notice.metadata.state = "cancelled"
    f.update("msg_notice", notice)
    const refused = { status: "refused", reason: "unverifiable" }
    assert.deepEqual(await f.reference(f.readTarget()), refused)
    assert.deepEqual(await f.reference(target), refused)
  } finally { f.close() }
})

test("a gallery label cut at 128 UTF-16 units remains valid Unicode on the images wire", async () => {
  const f = icon()
  try {
    const read = f.json(A_READ)
    for (const n of [126, 127]) {
      f.fileOf(read).name = "a".repeat(n) + "😀.png"
      f.update(f.row(A_READ).id, read)
      const page = imagesResultSchema.parse(await listGalleryImages(f.db, f.scope, undefined, false, signal()))
      assert(page.status === "page")
      const image = page.entries.find(entry => entry.kind === "image")
      assert(image?.kind === "image" && image.label)
      assert.doesNotMatch(JSON.stringify(image.label), /\\ud83d/i)
    }
  } finally { f.close() }
})

for (const field of ["name", "tool", "model"] as const) {
  test(`a ${field} cut at 256 UTF-16 units remains valid Unicode`, async () => {
    const f = icon()
    try {
      for (const n of [254, 255]) {
        const prefix = field === "name" ? "images/subdir/" : ""
        const name = prefix + "a".repeat(n - prefix.length) + "😀"
        let value: string | undefined
        if (field === "model") {
          const call = f.json(A_CALL)
          call.content[0].state.metadata.model = name
          f.update(f.row(A_CALL).id, call)
          const page = imagesResultSchema.parse(await listGalleryImages(f.db, f.scope, undefined, true, signal()))
          assert(page.status === "page")
          value = page.entries.find(item => item.kind === "generation")?.model
        } else {
          const read = f.json(A_READ)
          if (field === "name") f.fileOf(read).name = name + ".png"
          else read.content[0].name = name
          f.update(f.row(A_READ).id, read)
          const page = assetsResultSchema.parse(await listSessionAssets(f.db, f.scope, undefined, signal()))
          assert(page.status === "page")
          value = page.entries[0]?.[field]
        }
        assert(value)
        assert.doesNotMatch(JSON.stringify(value), /\\ud83d/i)
      }
    } finally { f.close() }
  })
}

test("the fallback name for an unnamed file fits the assets RPC schema even for a long tool name", async () => {
  const f = icon()
  try {
    const read = f.json(A_READ)
    read.content[f.readPart(read)].name = "a".repeat(256)
    const listedName = async () => {
      f.update(f.row(A_READ).id, read)
      const page = assetsResultSchema.parse(await listSessionAssets(f.db, f.scope, undefined, signal()))
      assert(page.status === "page" && page.entries.length === 1)
      return page.entries[0].name
    }
    const file = read.content[0].state.content[1]
    assert.equal(await listedName(), file.name)
    delete file.name
    assert.equal(await listedName(), "a".repeat(252) + " · 2")
  } finally { f.close() }
})
