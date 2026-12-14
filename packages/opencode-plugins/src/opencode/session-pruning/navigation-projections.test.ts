import assert from "node:assert/strict"
import { mkdtempSync, rmSync } from "node:fs"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { readNavigationWindow, readSessionOutline } from "./navigation-store"
import { readOutlinePreviews } from "./outline-preview"
import { queryHistoryPage } from "./history-store"
import { queryRankedHistory } from "./history-ranked-store"
import { historyRankedInputSchema } from "./history-ranked-contract"

const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
const signal = new AbortController().signal
const tool = { type: "tool", name: "read", id: "c", state: { status: "completed", content: [] } }
const answer = { type: "text", text: "answer" }

function fixture(t: test.TestContext, filename = ":memory:", cleanup?: () => void) {
  const db = new DatabaseSync(filename)
  t.after(() => { db.close(); cleanup?.() })
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT);
    INSERT INTO session_v2 VALUES ('s','/repo','p',NULL,NULL);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT,time_updated INTEGER);
    CREATE UNIQUE INDEX session_seq ON session_message(session_id,seq);`)
  const insert = db.prepare("INSERT INTO session_message VALUES (?, 's', ?, ?, ?, 1)")
  const put = (seq: number, type: string, data: object) =>
    insert.run(`m${seq}`, type, seq, JSON.stringify({ time: { created: seq, completed: seq + 1 }, ...data }))
  return { db, put }
}

function addSplitTool(db: DatabaseSync, messageID: string) {
  splitStorage(db)
  db.prepare("INSERT INTO session_part VALUES(?,'s',0,'tool','c',1,1,?)").run(messageID, JSON.stringify(tool))
}

function splitStorage(db: DatabaseSync) {
  db.exec(`CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,
    type TEXT NOT NULL,call_id TEXT,time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,
    PRIMARY KEY(message_id,ordinal))`)
}

for (const prefix of [0, 1, 2]) {
  const store = ["inline", "mixed", "split"][prefix]
  function setup(t: test.TestContext) {
    const { db, put } = fixture(t)
    if (prefix) splitStorage(db)
    function step(seq: number, parts: Array<{ type: string; id?: string; [key: string]: unknown }>, extra = {}) {
      const count = prefix === 2 ? parts.length : prefix
      put(seq, "assistant", { content: parts.slice(count), tokens: { input: 30 }, cost: 0.25, ...extra })
      parts.slice(0, count).forEach((part, i) => {
        db.prepare("INSERT INTO session_part VALUES(?,'s',?,?,?,1,1,?)")
          .run(`m${seq}`, i * 7, part.type, part.id ?? null, JSON.stringify(part))
      })
    }
    return { db, put, step }
  }

  test(`page-head usage covers the prefix of a restored overlap (${store})`, async t => {
    const { db, put, step } = setup(t)
    for (let seq = 1; seq <= 121; seq++) {
      if (seq === 104) {
        const blank = { type: "text", text: "" }
        step(seq, [answer, ...Array(499).fill(blank), tool, ...Array(500).fill(blank)])
      }
      else put(seq, "assistant", { content: [answer], tokens: { input: 10 }, cost: 0.1 })
    }
    const filter = { hideSystem: true }
    const left = await readNavigationWindow(db, scope, { kind: "around", messageID: "m1" }, signal, true, filter)
    assert.equal(left.status, "window")
    assert.equal(left.messages.at(-1)!.id, "m120")
    assert.deepEqual((left.messages[103]!.content as object[])[500], tool)
    assert.equal(left.messages[104]!.priorTurnUsage, undefined)
    const right = await readNavigationWindow(db, scope, left.newer!, signal, true, filter)
    assert.equal(right.status, "window")
    assert.equal(right.messages[0]!.id, "m105")
    assert.deepEqual(right.messages[0]!.priorTurnUsage, {
      tokens: { input: 30, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.25,
    })
    assert.equal(right.messages[0]!.priorTurnComplete, true)
  })

  for (const role of ["system", "synthetic"]) test(`page-head usage separates filtered work across ${role} notices (${store})`, async t => {
    const { db, put, step } = setup(t)
    const filter = role === "system" ? { hideReasoning: true } : { hideSystem: true }
    const blank = { type: "text", text: "" }
    for (let i = 1; i < 104; i++) put(i, "assistant", { content: [answer] })
    step(104, [answer, ...Array(499).fill(blank), tool, ...Array(500).fill(blank)])
    for (let i = 105; i <= 120; i++) put(i, role, { text: "notice" })
    put(122, "assistant", { content: [answer], tokens: { input: 10 } })
    const left = await readNavigationWindow(db, scope, { kind: "around", messageID: "m1" }, signal, true, filter)
    assert.equal(left.status, "window")
    assert.equal(left.messages.at(-1)!.id, "m120")
    assert.equal(left.messages.at(-1)!.priorGapAfter, "m104")
    for (const hidden of [false, true]) {
      if (hidden) step(121, [{ type: "reasoning", text: role === "system" ? "hidden" : "" }], {
        tokens: { input: 7, output: 2, reasoning: 1, cache: { read: 3, write: 4 } }, cost: 0.125,
      })
      const right = await readNavigationWindow(db, scope, left.newer!, signal, true, filter)
      assert.equal(right.status, "window")
      assert.equal(right.messages[0]!.id, "m105")
      const final = right.messages[16]!
      assert.equal(final.id, "m122")
      assert.equal(final.priorTurnComplete, true)
      assert.equal(final.priorGapAfter, "m120")
      assert.equal((final.priorTurnUsage as { tokens: { input: number } }).tokens.input, hidden ? 37 : 30)
      assert.deepEqual(final.priorGapUsage, hidden
        ? { tokens: { input: 7, output: 2, reasoning: 1, cache: { read: 3, write: 4 } }, cost: 0.125 }
        : { tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0 })
    }
  })

  test(`a forced anchor and the next assistant share a notice cursor (${store})`, async t => {
    const { db, put, step } = setup(t)
    const filter = { hideTools: ["edit" as const] }
    step(1, [answer])
    step(2, [{ type: "reasoning", text: "" }])
    for (let seq = 3; seq <= 121; seq++) put(seq, "system", { text: "notice" })
    put(123, "assistant", { content: [answer], tokens: { input: 10 } })
    const left = await readNavigationWindow(db, scope, { kind: "around", messageID: "m2" }, signal, true, filter)
    assert.equal(left.status, "window")
    assert.equal(left.messages[1]!.id, "m2")
    assert.equal(left.messages.at(-1)!.priorGapAfter, "m2")
    for (const hidden of [false, true]) {
      if (hidden) step(122, [{ ...tool, name: "edit" }], { tokens: { input: 7 } })
      const right = await readNavigationWindow(db, scope, left.newer!, signal, true, filter)
      assert.equal(right.status, "window")
      const final = right.messages.at(-1)!
      assert.equal(final.priorGapAfter, left.messages.at(-1)!.id)
      assert.equal((final.priorGapUsage as { tokens: { input: number } }).tokens.input, hidden ? 7 : 0)
      assert.equal((final.priorTurnUsage as { tokens: { input: number } }).tokens.input, hidden ? 37 : 30)
    }
  })

  test(`filtered continuations retain their native tail fragment (${store})`, async t => {
    const { db, step } = setup(t)
    step(1, [tool])
    step(2, [...Array(1000).fill(answer), tool])
    step(3, [{ ...answer, synthetic: true }, { type: "file", name: "notes" }, answer,
      ...Array(998).fill({ type: "text", text: "" }), answer, tool])
    step(4, [...Array(1001).fill(answer), tool])
    step(5, [...Array(1002).fill(answer), tool])
    const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
    assert.equal(outline.status, "outline")
    for (const entry of outline.entries.slice(1)) {
      assert.equal(entry.layout, "T-TX")
      assert.equal(entry.omitted?.continues, true)
    }
    const page = await readNavigationWindow(db, scope, { kind: "around", messageID: "m2" }, signal, true, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.continuationPartIndex), [501, 1001, 502, 503])
    assert.equal((page.messages[0]!.content as unknown[]).length, 1000)
    assert.equal(page.messages[0]!.priorTurnComplete, true)
  })

  test(`off-page usage includes only work after the last answer or file (${store})`, async t => {
    const { db, put, step } = setup(t)
    put(1, "assistant", { content: [tool], tokens: { input: 120 } })
    for (let seq = 3; seq <= 202; seq++) put(seq, "assistant", { content: [answer], tokens: { input: 10 } })
    const file = { type: "file", name: "notes.txt" }
    const thought = { type: "reasoning", text: "thinking" }
    const empty = { type: "reasoning", text: "\u0085" }
    const own = { tokens: { input: 30, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.25 }
    for (const boundary of [answer, file]) {
      for (const work of [tool, thought, empty]) {
        for (const before of [true, false]) {
          if (prefix) db.exec("DELETE FROM session_part")
          db.exec("DELETE FROM session_message WHERE seq=2")
          step(2, before ? [work, boundary] : [boundary, work])
          const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, { hideAllTools: true, hideReasoning: true })
          assert.equal(page.status, "window")
          assert.equal(page.messages[0]!.id, "m3")
          assert.deepEqual(page.messages[0]!.priorTurnUsage, before || work === empty ? undefined : own)
        }
      }
    }
  })

  test(`literal and ranked search land on the retained native occurrence (${store})`, async t => {
    const { db, step } = setup(t)
    step(1, [{ ...answer, synthetic: true }, answer])
    step(2, [{ ...answer, ignored: true }, answer])
    step(3, [{ ...answer, synthetic: true }, answer], { time: { created: 3, completed: null } })
    step(4, [{ ...answer, ignored: true }])
    db.exec("ALTER TABLE session_message ADD COLUMN time_created INTEGER DEFAULT 1; ALTER TABLE session_v2 ADD COLUMN title TEXT")
    for (const includeTechnical of [false, true]) {
      const { hits } = await queryHistoryPage(db, scope, { purpose: "search", query: answer.text, includeTechnical }, signal)
      const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true)
      assert.equal(page.status, "window")
      assert.deepEqual(hits.map(h => [h.messageID, h.partIndex]), [["m3", 0], ["m2", 1], ["m1", 1]])
      const ranked = await queryRankedHistory(db, { directory: scope.directory, projectID: scope.projectID },
        historyRankedInputSchema.parse({ version: 1, query: answer.text, includeTechnical }), signal, async () => "owned")
      assert.equal(ranked.candidates, 3)
      assert.deepEqual(ranked.hits.map(h => [h.messageID, h.partIndex]).sort(), hits.map(h => [h.messageID, h.partIndex]).sort())
      for (const hit of hits) {
        const parts = page.messages.find(m => m.id === hit.messageID)!.content as Array<{ partIndex?: number }>
        assert.equal(parts[0]!.partIndex ?? 0, hit.partIndex)
      }
    }
  })
}

for (const split of [false, true]) test(`filtered usage crosses scan batches (${split ? "mixed" : "inline"})`, async t => {
  const { db, put } = fixture(t)
  put(0, "assistant", { content: [tool], tokens: { input: 1000 } })
  put(1, "user", { text: "start" })
  put(2, "assistant", { content: split ? [] : [tool], tokens: { input: 1 } })
  if (split) addSplitTool(db, "m2")
  for (let seq = 3; seq <= 257; seq++) put(seq, "assistant", { content: [tool], tokens: { input: 1 } })
  put(259, "assistant", { content: [answer] })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m1", "m259"])
    return (page.messages[1]!.priorTurnUsage as { tokens: { input: number } }).tokens.input
  }
  assert.equal(await usage(), 256)
  put(258, "assistant", { content: [tool], tokens: { input: 1 } })
  assert.equal(await usage(), 257)
})

test("filtered windows distinguish technical work after the last answer without adding display parts", async t => {
  const { db, put } = fixture(t)
  const blank = { type: "text", text: "\u0085\ufeff\u3000" }
  const empty = { type: "reasoning", text: "\u0085" }
  const file = { type: "file", name: "notes.txt" }
  const cases: [object[], number | undefined][] = [
    [[blank, tool], 1], [[blank], undefined], [[tool, blank], 0],
    [[answer, tool], 1], [[tool, answer], undefined], [[answer, tool, answer], undefined],
    [[blank, empty], 0], [[answer, empty], undefined], [[answer, { ...empty, text: "why" }], 1],
    [[tool, file], undefined], [[file, tool], 0], [[answer, tool, { ...answer, ignored: true }], 1],
  ]
  for (const [seq, [content]] of cases.entries()) put(seq, "assistant", { content, tokens: { input: 30 } })
  put(cases.length, "assistant", { time: { created: 1 }, content: [blank, tool] })
  const target = { kind: "latest" } as const
  for (const hide of [{ hideAllTools: true }, { hideTools: ["read" as const] }]) {
    const page = await readNavigationWindow(db, scope, target, signal, true, { ...hide, hideReasoning: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.hiddenTechnicalAfter), [...cases.map(([, after]) => after), undefined])
    assert.deepEqual(page.messages[0]!.content, [blank])
    assert.deepEqual(page.messages[2]!.content, [{ ...blank, partIndex: 1, textRunOrdinal: 0 }])
    assert.deepEqual(page.messages.at(-1)!.content, [blank, tool])
  }
})

for (const role of ["system", "compaction"]) test(`a ${role} notice leaves hidden usage for the next assistant`, async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [tool], tokens: { input: 120 }, cost: 0.25 })
  put(2, role, { content: [answer], summary: "notice" })
  put(3, "assistant", { content: [answer], tokens: { input: 10 } })
  put(4, "assistant", { content: [answer], tokens: { input: 20 } })
  for (const hideSystem of [false, true]) {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, { hideAllTools: true, hideSystem })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.at(-2)!.priorTurnUsage, {
      tokens: { input: 120, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.25,
    })
    assert.equal(page.messages.at(-1)!.priorTurnUsage, undefined)
  }
})

test("a hidden separator after a named file bounds the final answer independently of markers", async t => {
  const { db, put } = fixture(t)
  const file = { type: "file", name: "notes.txt" }
  const thought = { type: "reasoning", text: "thinking" }
  const empty = { type: "reasoning", text: "" }
  const steps = [[file, tool, answer], [file, thought, answer], [file, empty, answer], [tool, file, answer], [file, answer, tool]]
  steps.forEach((content, seq) => put(seq, "assistant", { content, tokens: { input: 30 } }))
  const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, { hideAllTools: true, hideReasoning: true })
  assert.equal(page.status, "window")
  assert.deepEqual(page.messages.map(m => m.separatedAnswer), [true, true, undefined, undefined, undefined])
  assert.deepEqual(page.messages[0]!.content, [file, { ...answer, partIndex: 2, textRunOrdinal: 0 }])
})

test("off-page usage crosses a visual BOM marker but stops at a real answer", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [tool], tokens: { input: 120 }, cost: 0.25 })
  put(2, "assistant", { content: [{ type: "text", text: "\u0085\ufeff\u3000" }, tool], tokens: { input: 30 }, cost: 0.5 })
  for (let i = 3; i <= 202; i++) put(i, "assistant", { content: [answer] })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.equal(page.messages[0]!.id, "m3")
    return page.messages[0]!.priorTurnUsage
  }
  assert.deepEqual(await usage(), {
    tokens: { input: 150, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.75,
  })
  db.prepare("UPDATE session_message SET data=json_set(data,'$.content',json(?)) WHERE seq=2").run(JSON.stringify([tool, answer]))
  assert.equal(await usage(), undefined)
})

test("the scan cap preserves a proven gap without publishing a partial turn", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [answer] })
  const hidden = { content: [{ type: "reasoning", text: "hidden" }], tokens: { input: 1 } }
  for (let seq = 2; seq <= 16264; seq++) put(seq, "assistant", hidden)
  for (let seq = 16265; seq <= 16368; seq++) put(seq, "assistant", { content: [tool], tokens: { input: 1 } })
  for (let seq = 16369; seq <= 16384; seq++) put(seq, "system", { text: "notice" })
  put(16385, "assistant", { ...hidden, tokens: { input: 7 }, cost: 0.125 })
  put(16386, "assistant", { content: [answer], tokens: { input: 10 } })
  const page = await readNavigationWindow(db, scope, { kind: "after", messageID: "m16384" }, signal, true, { hideReasoning: true })
  assert.equal(page.status, "window")
  const final = page.messages.at(-1)!
  assert.equal(final.priorTurnUsage, undefined)
  assert.equal(final.priorTurnComplete, undefined)
  assert.equal(final.priorGapAfter, "m16384")
  assert.deepEqual(final.priorGapUsage, {
    tokens: { input: 7, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.125,
  })
})

test("a forced anchor at the scan cap keeps both sides of the notice cursor independently", async t => {
  const { db, put } = fixture(t)
  const filter = { hideTools: ["edit" as const] }
  const edits = (input: number) => ({ content: [{ ...tool, name: "edit" }], tokens: { input } })
  put(1, "user", { text: "start" })
  for (let seq = 2; seq <= 16384; seq++) put(seq, "assistant", edits(1))
  put(16385, "assistant", { time: { created: 16385 }, content: [{ type: "reasoning", text: "" }] })
  const initial = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, filter)
  assert.equal(initial.status, "window")
  assert.deepEqual(initial.messages.map(m => m.id), ["m16385"])
  db.exec("UPDATE session_message SET data=json_set(data,'$.time.completed',16386,'$.tokens.input',30) WHERE seq=16385")
  for (let seq = 16386; seq <= 16504; seq++) put(seq, "system", { text: "notice" })
  put(16505, "assistant", edits(7))
  put(16506, "assistant", { content: [answer], tokens: { input: 10 } })
  const left = await readNavigationWindow(db, scope, { kind: "around", messageID: "m16385" }, signal, true, filter)
  assert.equal(left.status, "window")
  const input = (value: unknown) => (value as { tokens: { input: number } }).tokens.input
  assert.equal(input(left.messages[1]!.priorTurnUsage), 16383)
  const cursor = left.messages.at(-1)!
  assert.equal(cursor.priorGapAfter, "m16385")
  assert.equal(input(cursor.priorGapUsage), 0)
  const right = await readNavigationWindow(db, scope, left.newer!, signal, true, filter)
  assert.equal(right.status, "window")
  assert.equal(right.messages.length, 17)
  const final = right.messages.at(-1)!
  assert.equal(final.priorTurnUsage, undefined)
  assert.equal(final.priorTurnComplete, undefined)
  assert.equal(final.priorGapAfter, cursor.id)
  assert.equal(input(final.priorGapUsage), 7)
  // Move C across the overlap. Its left interval stays proven even when
  // the standalone right scan cannot reach the turn boundary.
  for (let seq = 16507; seq <= 16522; seq++) put(seq, "system", { text: "notice" })
  for (const notices of [118, 111, 103]) {
    db.prepare("DELETE FROM session_message WHERE seq>? AND seq<=16504").run(16385 + notices)
    const around = await readNavigationWindow(db, scope, { kind: "around", messageID: "m16385" }, signal, true, filter)
    assert.equal(around.status, "window")
    assert.equal(input(around.messages.find(m => m.id === "m16506")!.priorTurnUsage), 7)
    const after = await readNavigationWindow(db, scope, around.newer!, signal, true, filter)
    assert.equal(after.status, "window")
    const shared = after.messages[notices - 103]!
    assert.equal(shared.id, "m16506")
    assert.equal(shared.priorTurnUsage, undefined)
    assert.equal(shared.priorGapUsage, undefined)
  }
})

test("filtered usage at the scan limit requires a proven turn boundary", async t => {
  const { db, put } = fixture(t)
  const step = (input: number) => ({ content: [tool], tokens: { input } })
  for (let seq = 3; seq <= 16385; seq++) put(seq, "assistant", step(1))
  put(16386, "assistant", { content: [answer] })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m16386"])
    return page.messages[0]!.priorTurnUsage as { tokens: { input: number } } | undefined
  }
  assert.equal((await usage())?.tokens.input, 16383)
  put(2, "assistant", step(2))
  assert.equal((await usage())?.tokens.input, 16385)
  put(1, "assistant", step(19))
  assert.equal(await usage(), undefined)
  // The extra row may prove a boundary by role alone. Its body must never be evaluated.
  db.exec(`ALTER TABLE session_message RENAME TO stored;
    CREATE VIEW session_message AS SELECT id,session_id,type,seq,time_updated,
      CASE WHEN seq=1 THEN json('unreadable') ELSE data END AS data FROM stored`)
  assert.equal(await usage(), undefined)
  db.exec("UPDATE stored SET type='user' WHERE seq=1")
  assert.equal((await usage())?.tokens.input, 16385)
})

test("invalid inline parts invalidate the entire hidden usage, including mixed arrays", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [tool], tokens: { input: 19 } })
  put(2, "assistant", { content: [tool], tokens: { input: 37 } })
  put(3, "assistant", { content: [tool], tokens: { input: 2 } })
  put(4, "assistant", { content: [answer] })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m4"])
    return page.messages[0]!.priorTurnUsage as { tokens: { input: number } } | undefined
  }
  assert.equal((await usage())?.tokens.input, 58)
  const update = db.prepare("UPDATE session_message SET data=json_set(data,'$.content',json(?)) WHERE seq=2")
  for (const content of [[JSON.stringify(tool)], ["bad"], [true], [0], [null], [[]], [{}], [tool, false], [null, tool], null, tool]) {
    update.run(JSON.stringify(content))
    assert.equal(await usage(), undefined, JSON.stringify(content))
  }
})

test("filtered usage distinguishes absent counters from unreadable tokens and costs", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [tool], tokens: { input: 19 }, cost: 1 })
  put(3, "assistant", { content: [tool], tokens: { input: 2 }, cost: 3 })
  put(4, "assistant", { content: [answer] })
  const usage = async (step: object) => {
    db.exec("DELETE FROM session_message WHERE seq=2")
    put(2, "assistant", { content: [tool], ...step })
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m4"])
    return page.messages[0]!.priorTurnUsage
  }
  const total = (input: number, cost: number) => ({
    tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost,
  })
  assert.deepEqual(await usage({ tokens: { input: 37 }, cost: 2 }), total(58, 6))
  const invalid = [
    { tokens: null, cost: 2 }, { tokens: { input: "bad" }, cost: 2 },
    { tokens: {} }, { tokens: [] }, { tokens: "37" }, { tokens: { input: true } }, { tokens: { input: "37" } },
    { tokens: { input: 37, output: null } }, { tokens: { reasoning: -1 } }, { tokens: { input: 1.5 } },
    { tokens: { input: 37, cache: null } }, { tokens: { cache: { read: false } } }, { tokens: { cache: { write: "2" } } },
    ...[null, true, "2", -1].map(cost => ({ tokens: { input: 37 }, cost })),
  ]
  for (const step of invalid) assert.equal(await usage(step), undefined, JSON.stringify(step))
  assert.deepEqual(await usage({}), total(21, 4))
  assert.deepEqual(await usage({ tokens: { input: 37 } }), total(58, 4))
  assert.deepEqual(await usage({ cost: 0.25 }), total(21, 4.25))
})

for (const toolFirst of [true, false]) test(`filtered usage never reports a subtotal when the ${toolFirst ? "first" : "last"} hidden step exceeds the split limit`, async t => {
  const { db, put } = fixture(t)
  const other = toolFirst ? 23 : 3
  const toolSeq = toolFirst ? 1 : 2
  const output = "x".repeat(16 * 1024 * 1024)
  put(toolSeq, "assistant", { content: [{ ...tool, state: { ...tool.state, output } }], tokens: { input: 77 } })
  put(3 - toolSeq, "assistant", { content: [{ type: "reasoning", text: "hidden" }], tokens: { input: other } })
  put(3, "assistant", { content: [answer] })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true, hideReasoning: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m3"])
    return page.messages[0]!.priorTurnUsage as { tokens: { input: number } } | undefined
  }
  assert.equal((await usage())?.tokens.input, 77 + other)
  addSplitTool(db, `m${toolSeq}`)
  db.prepare("UPDATE session_message SET data=json_set(data,'$.content',json('[]')) WHERE seq=?").run(toolSeq)
  const setOutput = db.prepare("UPDATE session_part SET data=json_set(data,'$.state.output',?)")
  setOutput.run(output.slice(1024))
  assert.equal((await usage())?.tokens.input, 77 + other)
  setOutput.run(output)
  assert.equal(await usage(), undefined)
})

test("filtered usage validates split tools without rebuilding their hidden outputs", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [], tokens: { input: 11 }, cost: 0.25 })
  put(2, "assistant", { content: [tool], tokens: { input: 5 } })
  put(3, "assistant", { content: [answer] })
  addSplitTool(db, "m1")
  db.prepare("UPDATE session_part SET data=json_set(data,'$.state.output',?)").run("x".repeat(512 * 1024))
  // Only the hidden tool is split. Count bytes entering SQLite's content aggregate.
  let rebuilt = 0
  db.aggregate("json_group_array", {
    start: "",
    step: (parts, part) => {
      rebuilt += Buffer.byteLength(String(part))
      return parts ? `${parts},${part}` : String(part)
    },
    result: parts => `[${parts}]`,
  })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, { hideAllTools: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m3"])
    return page.messages[0]!.priorTurnUsage
  }
  assert.deepEqual(await usage(), { tokens: { input: 16, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, cost: 0.25 })
  assert.equal(rebuilt, 0)
  const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
  assert.equal(outline.status, "outline")
  assert.deepEqual(outline.entries.map(e => e.layout), ["X", "X", "T"])
  assert.equal(rebuilt, 0)
  for (const mutation of ["call_id='wrong'", "session_id='other'", "ordinal=-1", "data=json_set(data,'$.type','reasoning')"]) {
    db.exec(`UPDATE session_part SET ${mutation}`)
    assert.equal(await usage(), undefined, mutation)
    db.prepare("UPDATE session_part SET call_id='c',session_id='s',ordinal=0,data=?").run(JSON.stringify(tool))
  }
})

test("filtered usage can be cancelled inside a short expensive gap", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [], tokens: { input: 1 } })
  addSplitTool(db, "m1")
  put(2, "assistant", { content: [tool], tokens: { input: 2 } })
  put(3, "assistant", { content: [answer] })
  let now = 0
  t.mock.method(performance, "now", () => now += 100)
  const controller = new AbortController()
  setImmediate(() => controller.abort())
  await assert.rejects(readNavigationWindow(db, scope, { kind: "latest" }, controller.signal, true, { hideAllTools: true }),
    { name: "AbortError" })
  assert.equal(db.isTransaction, false)
})

test("filtered usage excludes a split tool with a string masquerading as an inline part", async t => {
  const { db, put } = fixture(t)
  const thought = { type: "reasoning", text: "hidden" }
  put(1, "assistant", { content: [JSON.stringify(thought)], tokens: { input: 77 } })
  addSplitTool(db, "m1")
  put(2, "assistant", { content: [answer] })
  const target = { kind: "latest" } as const
  assert.deepEqual(await readNavigationWindow(db, scope, target, signal), { status: "blocked", reason: "conflict" })
  const usage = async () => {
    const page = await readNavigationWindow(db, scope, target, signal, false, { hideAllTools: true, hideReasoning: true })
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m2"])
    return page.messages[0]!.priorTurnUsage as { tokens: { input: number } } | undefined
  }
  assert.equal(await usage(), undefined)
  db.prepare("UPDATE session_message SET data=json_set(data,'$.content[0]',json(?)) WHERE id='m1'").run(JSON.stringify(thought))
  db.prepare("UPDATE session_part SET data=json_set(data,'$.state.output',?)").run("x".repeat(16 * 1024 * 1024 - 1024))
  assert.equal((await usage())?.tokens.input, 77)
})

for (const flag of ["synthetic", "ignored"]) test(`unfiltered windows land on the answer after ${flag} prose`, async t => {
  const { db, put } = fixture(t)
  const context = { type: "text", text: "context", [flag]: true }
  put(1, "assistant", { content: [context, tool, answer] })
  put(2, "assistant", { content: [answer] })
  addSplitTool(db, "m2")
  db.exec("UPDATE session_part SET ordinal=1")
  db.prepare("INSERT INTO session_part VALUES('m2','s',0,'text',NULL,1,1,?)").run(JSON.stringify(context))
  const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
  assert.equal(outline.status, "outline")
  assert.deepEqual(outline.entries.map(e => e.layout), ["XT", "XT"])
  for (const reference of [false, true]) {
    const page = await readNavigationWindow(db, scope, { kind: "around", messageID: "m2" }, signal, reference)
    assert.equal(page.status, "window")
    assert.equal(page.messages.length, 2)
    for (const row of page.messages) assert.deepEqual(row.content, [
      { ...tool, partIndex: 1, toolOrdinal: 0 }, { ...answer, partIndex: 2, textRunOrdinal: 0 },
    ])
  }
})

for (const flag of ["synthetic", "ignored"]) test(`the display gap counts projected parts after removing ${flag} prose`, async t => {
  const { db, put } = fixture(t)
  const hidden = { ...answer, [flag]: true }
  const half = Array(500).fill(answer)
  put(1, "assistant", { content: [...half, hidden, ...half] })
  put(2, "assistant", { content: [...half, hidden, answer, ...half] })
  const blank = Array(499).fill({ type: "text", text: "" })
  put(3, "assistant", { content: [...blank.slice(1), { ...tool, id: "b", name: "edit" },
    { ...tool, id: "c2", name: "write" }, ...blank, { ...tool, id: "d", name: "grep" }] })
  addSplitTool(db, "m3")
  db.prepare("INSERT INTO session_part VALUES('m3','s',4,'text',NULL,1,1,?)").run(JSON.stringify(hidden))
  const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal)
  assert.equal(page.status, "window")
  assert.deepEqual(page.messages.map(m => (m.content as unknown[]).length), [1000, 1001, 1001])
  for (const mode of [true, "tools"] as const) {
    const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], mode)
    assert.equal(outline.status, "outline")
    assert.deepEqual(outline.entries.map(e => e.layout), ["T", "T-T", "XX-X"])
    assert.equal(outline.entries[0]!.omitted, undefined)
    assert.deepEqual(outline.entries[1]!.omitted, { text: 0, reasoning: 0, continues: true })
    if (mode === "tools") assert.deepEqual(outline.entries[2]!.toolNames, ["read", "edit", "grep"])
  }
})

test("only visible text, reasoning and tools separate native runs across an omission", async t => {
  const { db, put } = fixture(t)
  const hidden = { ...answer, synthetic: true }
  const separators = [
    { type: "file", name: "example.txt" }, { type: "skill" }, { type: "shell" }, { type: "subagent_report" },
    { type: "other" }, { type: "text", text: "\u00a0" }, { type: "reasoning", text: "" }, { ...answer, ignored: true },
  ]
  for (const [seq, separator] of separators.entries()) {
    put(seq, "assistant", { content: [hidden, { ...answer, text: "A" }, separator, { ...answer, text: "B" }, tool, answer] })
  }
  const thought = { type: "reasoning", text: "why" }
  put(separators.length, "assistant", { content: [hidden, thought, ...separators, thought, answer, thought, tool, thought] })
  put(separators.length + 1, "assistant", {
    content: [answer, tool, answer, thought, answer, { ...tool, id: "d", state: { status: "running" } }, answer],
  })
  const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
  assert.equal(outline.status, "outline")
  assert.deepEqual(outline.entries.map(e => e.layout), [...separators.map(() => "TXT"), "RTRXR", "TXTRTXT"])
  for (const filter of [undefined, { hideSystem: true }, { hideAllTools: true }]) {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, filter)
    assert.equal(page.status, "window")
    const parts = page.messages.map(m => m.content as Array<Record<string, unknown>>)
    for (const [i, separator] of separators.entries()) {
      const runs = parts[i]!.filter(p => p.type === "text" && p.textRunOrdinal !== undefined)
      assert.deepEqual(runs.map(p => [p.partIndex, p.textRunOrdinal]), [[1, 0], [3, 0], [5, 1]], separator.type)
    }
    assert.deepEqual(parts.at(-2)!.flatMap(p => p.reasoningRunOrdinal ?? []), [0, 0, 1, 2])
    if (filter?.hideAllTools) {
      assert.deepEqual(parts.at(-1)!.flatMap(p => p.textRunOrdinal ?? []), [1, 2, 3])
      assert.equal(parts.at(-1)!.find(p => p.id === "d")!.toolOrdinal, 1)
    }
  }
})

test("active text slots and native identities survive until completion at the display limit", async t => {
  const { db, put } = fixture(t)
  const half = Array(500).fill(answer)
  const hidden = { type: "text", text: "context", synthetic: true }
  const content = [...half, hidden, ...half]
  put(1, "assistant", { time: { created: 1 }, content })
  put(2, "assistant", { time: { created: 2, completed: null }, content: [{ ...answer, ignored: true }, tool, answer] })
  put(3, "assistant", { time: { created: 3, completed: null }, content: [hidden] })
  put(4, "assistant", { content })
  for (const filter of [undefined, { hideAllTools: true, hideReasoning: true }]) {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, filter)
    assert.equal(page.status, "window")
    assert.deepEqual(page.messages.map(m => m.id), ["m1", "m2", "m3", "m4"])
    assert.deepEqual(page.messages[0]!.content, content)
    assert.deepEqual(page.messages[1]!.content, [{ ...answer, ignored: true }, tool, answer])
    assert.deepEqual(page.messages[2]!.content, [hidden])
    assert.equal((page.messages[3]!.content as unknown[]).length, 1000)
  }
  for (const mode of [true, "tools"] as const) {
    const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], mode)
    assert.equal(outline.status, "outline")
    assert.deepEqual(outline.entries.map(e => [e.layout, e.text]), [["T-T", 1001], ["TXT", 2], ["T", 1], ["T", 1000]])
    assert.deepEqual(outline.entries[0]!.omitted, { text: 0, reasoning: 0, continues: true })
  }
})

test("Unicode whitespace uses the transcript's text and reasoning ordinals", async t => {
  const { db, put } = fixture(t)
  const hidden = { ...answer, synthetic: true }
  const space = { type: "text", text: "\u00a0" }
  put(1, "assistant", { content: [hidden, space, tool, answer] })
  put(2, "assistant", { content: [hidden, { type: "reasoning", text: "\u0085\u3000" }, tool, { type: "reasoning", text: "why" }] })
  put(3, "assistant", { content: [hidden, { type: "text", text: "\ufeff" }, tool, answer] })
  put(4, "assistant", { content: [space, tool], tokens: { input: 11 } })
  put(5, "assistant", { content: [answer] })
  const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
  assert.equal(outline.status, "outline")
  assert.deepEqual(outline.entries.map(e => [e.layout, e.text]), [["XT", 1], ["XR", 0], ["TXT", 2], ["X", 0], ["T", 1]])
  for (const filter of [undefined, { hideAllTools: true }]) {
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true, filter)
    assert.equal(page.status, "window")
    const tails = page.messages.map(m => (m.content as Array<Record<string, unknown>>).at(-1)!)
    assert.deepEqual(tails.slice(0, 3).map(p => p.textRunOrdinal ?? p.reasoningRunOrdinal), [0, 0, 1])
    if (filter) {
      assert.deepEqual(page.messages.map(m => m.id), ["m1", "m2", "m3", "m5"])
      assert.equal((page.messages.at(-1)!.priorTurnUsage as { tokens: { input: number } }).tokens.input, 11)
    }
  }
})

for (const flag of ["synthetic", "ignored"]) test(`filtered text ordinals ignore ${flag} prose like the outline`, async t => {
  const { db, put } = fixture(t)
  for (const seq of [1, 2]) put(seq, "assistant", { content: [{ type: "text", text: "context", [flag]: seq === 2 }, tool, answer] })
  const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], true)
  assert.equal(outline.status, "outline")
  assert.deepEqual(outline.entries.map(e => e.layout), ["TXT", "XT"])
  const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, false, { hideAllTools: true })
  assert.equal(page.status, "window")
  const tails = page.messages.map(m => (m.content as Array<{ partIndex?: number; textRunOrdinal?: number }>).at(-1)!)
  assert.deepEqual(tails.map(p => p.partIndex), [2, 2])
  assert.deepEqual(tails.map(p => p.textRunOrdinal), [1, 0])
  // Both client decoders admit every text part. Only the answer may claim marker T0.
  assert.deepEqual(page.messages[1]!.content, [{ ...answer, partIndex: 2, textRunOrdinal: 0 }])
})

test("an empty outline refresh at the sequence horizon emits reusable checkpoints", async t => {
  const { db, put } = fixture(t)
  put(1, "user", { text: "only" })
  const page = await readSessionOutline(db, scope, undefined, signal, 1)
  assert.equal(page.status, "outline")
  assert.deepEqual(page.entries, [])
  const known = page.checkpoints.map(({ after, through, digest }) => ({ after, through, digest }))
  const replay = await readSessionOutline(db, scope, undefined, signal, 1, known)
  assert.equal(replay.status, "outline", JSON.stringify({ known, replay }))
})

test("a supported reference attachment message retains its structural outline entry", async t => {
  const { db, put } = fixture(t)
  const file = { mime: "application/octet-stream", data: Buffer.alloc(6 * 1024 * 1024).toString("base64") }
  put(1, "user", { text: "files", files: [file] })
  assert.equal((await readSessionOutline(db, scope, undefined, signal, -1, [], true)).status, "outline")
  db.prepare("UPDATE session_message SET data=json_insert(data,'$.files[#]',json(?))").run(JSON.stringify(file))
  put(2, "assistant", { content: [answer] })
  for (const split of [false, true]) {
    if (split) addSplitTool(db, "m2")
    const page = await readNavigationWindow(db, scope, { kind: "latest" }, signal, true)
    assert.equal(page.status, "window")
    assert.ok(Buffer.byteLength(JSON.stringify(page)) < 4096)
    for (const layout of [false, true, "tools"] as const) {
      const outline = await readSessionOutline(db, scope, undefined, signal, -1, [], layout)
      assert.equal(outline.status, "outline", JSON.stringify({ split, layout, outline }))
      assert.deepEqual(outline.entries.map(e => [e.id, e.tools]), [["m1", 0], ["m2", split ? 1 : 0]])
    }
  }
})

test("one preview batch cannot mix two versions committed together", async t => {
  const dir = mkdtempSync(join(import.meta.dirname, ".navigation-"))
  const filename = join(dir, "previews.db")
  const { db, put } = fixture(t, filename, () => rmSync(dir, { recursive: true, force: true }))
  db.exec("PRAGMA journal_mode=WAL")
  put(1, "user", { text: "old" })
  put(2, "user", { text: "old" })
  const writer = new DatabaseSync(filename)
  // The reader yields after its first excerpt. A single commit replaces both rows.
  const pending = readOutlinePreviews(db, scope, ["m1", "m2"], signal)
  try { writer.exec("UPDATE session_message SET data=json_set(data,'$.text','new'),time_updated=2") }
  finally { writer.close() }
  const result = await pending
  assert.equal(result.status, "previews")
  assert.equal(db.isTransaction, false)
  assert.deepEqual(result.entries.map(e => e.text), ["old", "old"])
})
