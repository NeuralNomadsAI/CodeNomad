import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import { queryHistoryPage, type HistoryScope } from "./history-store"
import { historyQuerySchema, historyNativePageSchema, type HistoryNativePage } from "./history-contract"
import { pruneBatchSlice, pruneTransaction } from "./transaction"
import { validateClaimFence, storageKey } from "./claim-fence"
import { revision } from "./planner"

const scope: HistoryScope = { directory: "/repo", sessionID: "s", projectID: "p" }
const content = [{ type: "reasoning", text: "Réflexion ancienne" },
  { type: "tool", name: "shell", state: { status: "completed", input: { command: "historical needle" }, content: [{ type: "text", text: "old output" }] } },
  { type: "text", text: "Keep the answer" }]
const data = { content, time: { created: 1, completed: 2 }, snapshot: { start: "untouched" } }
function fixture(count = 1) {
  const db = new DatabaseSync(":memory:")
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,workspace_id TEXT,project_id TEXT,time_suspended INTEGER,time_compacting INTEGER,revert TEXT);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
    CREATE TABLE event_sequence(aggregate_id TEXT,owner_id TEXT);
    CREATE TABLE event(aggregate_id TEXT);
    INSERT INTO session_v2 VALUES ('s','/repo',NULL,'p',NULL,NULL,NULL);
    INSERT INTO event_sequence VALUES ('s',NULL);`)
  for (let i = 0; i < count; i++) db.prepare("INSERT INTO session_message VALUES (?, 's', 'assistant', ?, ?)").run(`m-${i}`, i, JSON.stringify(data))
  return db
}
async function all(db: DatabaseSync, owner = scope, value: Record<string, unknown> = {}) {
  const pages: HistoryNativePage[] = []
  let cursor: string | undefined
  do {
    const page = await queryHistoryPage(db, owner, historyQuerySchema.parse({ purpose: "stats", ...value, cursor }), new AbortController().signal)
    historyNativePageSchema.parse(page)
    pages.push(page)
    cursor = page.cursor ?? undefined
  } while (cursor)
  return pages
}

test("selective receipts cannot authorize another kind or a whole technical prune", () => {
  const db = fixture(2)
  try {
    for (const [i, only] of (["tool", "reasoning"] as const).entries()) {
      const messageID = `m-${i}`
      const candidate = { messageID, revision: revision(content) }
      const apply = (kind?: typeof only) => pruneBatchSlice(db, "s", [{ ...candidate, only: kind }], 0, () => undefined, "receipt/").entries[0]!.result
      const result = apply(only)
      assert.equal(result.status, "pruned")
      assert.equal(result.removedCount, 1)
      assert.deepEqual(apply(only), result)
      assert.equal(apply().status, "blocked")
      assert.equal(apply(only === "tool" ? "reasoning" : "tool").status, "blocked")
      const row = db.prepare("SELECT data FROM session_message WHERE id=?").get(messageID)!
      assert.deepEqual(JSON.parse(String(row.data)).content, content.filter(p => p.type !== only))
    }
  } finally { db.close() }
})

test("counts and searches beyond 200 messages without returning transcripts", async () => {
  const db = fixture(257)
  try {
    const pages = await all(db)
    assert.equal(pages.reduce((n, p) => n + p.scanned, 0), 257)
    assert.equal(pages.reduce((n, p) => n + p.tools, 0), 257)
    assert.equal(pages.reduce((n, p) => n + p.reasoning, 0), 257)
    assert(pages.every(p => p.hits.length === 0 && p.scanned <= 32 && !JSON.stringify(p).includes("Keep the answer")))
    const search = await all(db, scope, { purpose: "search", query: "RÉFLEXION" })
    assert.equal(search.flatMap(p => p.hits).length, 257)
    assert(search.every(p => p.hits.every(hit => hit.excerpt.length <= 320)))
    assert.equal((await all(db, scope, { purpose: "search", query: "needle", includeTechnical: false })).flatMap(p => p.hits).length, 0)
    assert.equal((await all(db, scope, { purpose: "search", query: "needle" })).flatMap(p => p.hits).length, 257)
  } finally { db.close() }
})

test("history finds native tool error messages only in technical search", async () => {
  const db = fixture(0)
  try {
    const insert = db.prepare("INSERT INTO session_message VALUES (?, 's', 'assistant', ?, ?)")
    const message = "Synthetic refusal"
    for (const [seq, error] of [message, { type: "ToolError", message, response: { body: "opaque detail" } }].entries()) {
      insert.run(`err-${seq}`, seq, JSON.stringify({ content: [
        { type: "text", text: "Before" },
        { type: "tool", id: "call_1", name: "read", time: { created: 1, completed: 2 }, state: { status: "error", input: {}, error } },
      ] }))
    }
    const hits = async (query: string, includeTechnical: boolean) =>
      (await all(db, scope, { purpose: "search", query, includeTechnical })).flatMap(p => p.hits)
    assert.deepEqual(await hits("refusal", false), [])
    assert.deepEqual(await hits("opaque detail", true), [])
    assert.deepEqual((await hits("refusal", true)).map(h => [h.messageID, h.kind, h.partIndex, h.excerpt]), [
      ["err-1", "tool", 1, message], ["err-0", "tool", 1, message],
    ])
  } finally { db.close() }
})

for (const [role, field, value] of [
  ["compaction", "error", { status: "failed", reason: "auto", error: { type: "Error", message: "needle" } }],
  ["system", "description", { text: "model-facing update", description: "needle" }],
] as const) test(`history finds readable ${role} ${field} with and without technical content`, async () => {
  const db = fixture(0)
  try {
    db.prepare("INSERT INTO session_message VALUES ('m', 's', ?, 1, ?)").run(role, JSON.stringify(value))
    const results = []
    for (const includeTechnical of [false, true]) {
      const pages = await all(db, scope, { purpose: "search", query: "needle", includeTechnical })
      assert.equal(pages[0].scanned, 1)
      assert.equal(pages[0].skipped, 0)
      results.push(pages.flatMap(p => p.hits.map(h => h.excerpt)))
    }
    assert.deepEqual(results, [["needle"], ["needle"]])
  } finally { db.close() }
})

test("history matches literal final sigma and long s like transcript highlights", async () => {
  const db = fixture(0)
  try {
    db.prepare("INSERT INTO session_message VALUES ('m', 's', 'user', 1, ?)").run(JSON.stringify({ text: "Ο ΛΟΓΟΣ ſample" }))
    const hits = async (query: string) => (await all(db, scope, { purpose: "search", query })).flatMap(p => p.hits).length
    assert.equal(await hits("λόγος"), 0)
    assert.equal(await hits("λογος"), 1)
    assert.deepEqual([await hits("λογοσ"), await hits("sample")], [1, 1])
  } finally { db.close() }
})

test("searches edit diffs stored in tool metadata", async () => {
  const db = fixture(0)
  try {
    const edit = (metadata: Record<string, unknown>) => ({ content: [{ type: "tool", name: "edit", state: {
      status: "completed", input: { path: "src/a.ts", oldString: "1", newString: "2" }, metadata,
      content: [{ type: "text", text: "Edited src/a.ts (1 replacement)" }] } }], time: { created: 1, completed: 2 } })
    db.prepare("INSERT INTO session_message VALUES ('v2','s','assistant',1,?)").run(JSON.stringify(edit({
      files: [{ file: "src/a.ts", patch: "@@ -1 +1 @@\n-const a = 1\n+const a = patchneedle", additions: 1, deletions: 1, status: "modified" }],
    })))
    db.prepare("INSERT INTO session_message VALUES ('v1','s','assistant',2,?)").run(JSON.stringify(edit({ diff: "-old\n+legacyneedle" })))
    const hits = (query: string, value: Record<string, unknown> = {}) => all(db, scope, { purpose: "search", query, ...value }).then(pages => pages.flatMap(p => p.hits))
    assert.deepEqual((await hits("patchneedle")).map(hit => [hit.messageID, hit.kind]), [["v2", "tool"]])
    assert.deepEqual((await hits("legacyneedle")).map(hit => hit.messageID), ["v1"])
    assert.equal((await hits("patchneedle", { includeTechnical: false })).length, 0)
  } finally { db.close() }
})

test("text-only searches project readable fields, preserve part positions and skip malformed data per message", async () => {
  const db = fixture(0)
  try {
    const samples = [
      ["assistant", { content: [null, "scalar", { type: "tool", state: { content: [{ type: "text", text: "x".repeat(1024 * 1024) }] } },
        { type: "reasoning", text: "hidden" }, { type: "text", text: "ÉTÉ needle" }] }],
      ["user", { text: "ÉTÉ needle", attachments: [{ data: "x".repeat(1024 * 1024) }] }],
      ["system", { summary: "ÉTÉ needle" }],
      ["shell", { output: { output: "ÉTÉ needle" } }],
      ["shell", { command: "ÉTÉ needle" }],
    ] as const
    for (const [n, [type, value]] of samples.entries()) db.prepare("INSERT INTO session_message VALUES (?, 's', ?, ?, ?)").run(`text-${n}`, type, n, JSON.stringify(value))
    for (const [n, value] of ["{", "null", "[]", '{"content":42}', '"scalar"'].entries()) {
      db.prepare("INSERT INTO session_message VALUES (?, 's', 'assistant', ?, ?)").run(`bad-${n}`, samples.length + n, value)
    }
    let materialized = 0
    const prepare = db.prepare.bind(db)
    db.prepare = ((sql: string) => {
      const statement = prepare(sql)
      if (sql.includes("AS data")) {
        const iterate = statement.iterate.bind(statement)
        statement.iterate = function* (...params): Generator<any, undefined> {
          for (const row of Reflect.apply(iterate, statement, params)) {
            materialized += typeof row.data === "string" ? row.data.length : 0
            yield row
          }
        }
      }
      return statement
    }) as typeof db.prepare
    const pages = await all(db, scope, { purpose: "search", query: "été", includeTechnical: false })
    assert.deepEqual(pages.flatMap(p => p.hits.map(h => [h.messageID, h.partIndex])), [["text-4", 0], ["text-3", 0], ["text-2", 0], ["text-1", 0], ["text-0", 4]])
    assert.equal(pages.reduce((n, p) => n + p.skipped, 0), 5)
    assert(pages.every(p => p.tools === 0 && p.reasoning === 0))
    assert(materialized < 1024, `unneeded payload materialized: ${materialized} characters`)
    materialized = 0
    const counts = await all(db, scope, { includeTechnical: false })
    assert.equal(counts.reduce((n, p) => n + p.scanned, 0), 10, "message statistics include all message rows, without reading content")
    assert.equal(materialized, 0)
  } finally { db.close() }
})

test("includes native text messages, nested directories and historical global sessions, excluding sibling paths and other identities", async () => {
  const db = fixture(0)
  try {
    for (const [id, directory, workspace, project] of [
      ["child", "/repo/src", null, "global"], ["sibling", "/repo-other", null, "p"], ["identity", "/repo", "other", "p"],
      ["foreign", "/repo/independent-clone", null, "foreign-project"],
    ]) db.prepare("INSERT INTO session_v2 VALUES (?,?,?,?,NULL,NULL,NULL)").run(id, directory, workspace, project)
    for (const session of ["s", "child", "sibling", "identity", "foreign"]) db.prepare("INSERT INTO session_message VALUES (?,?,'user',1,?)")
      .run(session, session, JSON.stringify({ text: "A searchable question", time: { created: 1 } }))
    const pages = await all(db, { directory: "/repo", projectID: "p" }, { purpose: "search", query: "question" })
    assert.deepEqual(pages.flatMap(p => p.hits.map(h => h.sessionID)).sort(), ["child", "s"])
    assert.equal(pages.reduce((n, p) => n + p.skipped, 0), 0)
    assert.equal((await all(db, { ...scope, workspaceID: "other" })).reduce((n, p) => n + p.scanned, 0), 0)
  } finally { db.close() }
})

test("cursor is scope/query bound and scan horizon excludes appended messages", async () => {
  const db = fixture(40)
  try {
    const input = historyQuerySchema.parse({ purpose: "stats" })
    const first = await queryHistoryPage(db, scope, input, new AbortController().signal)
    assert(first.cursor)
    db.prepare("INSERT INTO session_message VALUES ('new','s','assistant',100,?)").run(JSON.stringify(data))
    let count = first.scanned, cursor = first.cursor
    while (cursor) {
      const page = await queryHistoryPage(db, scope, { ...input, cursor }, new AbortController().signal)
      count += page.scanned; cursor = page.cursor!
    }
    assert.equal(count, 40)
    await assert.rejects(queryHistoryPage(db, { ...scope, directory: "/other" }, { ...input, cursor: first.cursor }, new AbortController().signal), /cursor/)
    await assert.rejects(queryHistoryPage(db, scope, { ...input, query: "changed", cursor: first.cursor }, new AbortController().signal), /cursor/)
    const abort = new AbortController(); abort.abort()
    await assert.rejects(queryHistoryPage(db, scope, input, abort.signal), /abort/i)
  } finally { db.close() }
})

test("metadata counts batch many messages but keep ownership provenance bounded and complete", async () => {
  const db = fixture(1100)
  try {
    for (let n = 0; n < 40; n++) {
      const id = `owner-${n}`
      db.prepare("INSERT INTO session_v2 VALUES (?, '/repo', NULL, 'p', NULL, NULL, NULL)").run(id)
      db.prepare("INSERT INTO session_message VALUES (?, ?, 'user', 0, '{}')").run(id, id)
    }
    const pages = await all(db, { directory: "/repo", projectID: "p" }, { includeTechnical: false })
    assert.equal(pages.reduce((n, p) => n + p.scanned, 0), 1140)
    assert(pages.some(p => p.scanned > 32), "metadata-only counts amortize RPC overhead")
    assert(pages.every(p => p.scanned <= 1024))
    assert(pages.every(p => p.sessions.length <= 32))
    assert.equal(pages.reduce((n, p) => n + p.skipped, 0), 0)
  } finally { db.close() }
})

test("sparse search amortizes scan batches without exceeding the native hit limit", async () => {
  const db = fixture(1100)
  try {
    db.prepare("UPDATE session_message SET data=? WHERE id='m-1099'").run(JSON.stringify({ content: [{ type: "text", text: "Rare needle answer" }] }))
    const sparse = await all(db, scope, { purpose: "search", query: "Rare needle", includeTechnical: false })
    assert.deepEqual(sparse.flatMap(p => p.hits.map(h => h.messageID)), ["m-1099"])
    assert.equal(sparse.reduce((n, p) => n + p.scanned, 0), 1100)
    assert(sparse.some(p => p.scanned > 32))
    const dense = await all(db, scope, { purpose: "search", query: "answer", includeTechnical: false })
    assert.equal(dense.flatMap(p => p.hits).length, 1100)
    assert(dense.every(p => p.hits.length <= 32 && p.scanned <= 1024))
  } finally { db.close() }
})

test("conversation search finds the newest assistant Markdown in the first batch and pages back", async () => {
  const db = fixture(1100)
  try {
    const text = "- `WALL_GEOMETRY_SOURCE` constant"
    const update = db.prepare("UPDATE session_message SET data=?, seq=? WHERE id=?")
    // Native sequence, rather than row insertion order, puts this reply last.
    update.run(JSON.stringify(data), 1097, "m-0")
    update.run(JSON.stringify({ ...data, content: [{ type: "text", text }] }), 0, "m-1097")
    update.run(JSON.stringify({ ...data, content: [...content.slice(0, 2), { type: "text", text }] }), 1100, "m-1098")
    update.run(JSON.stringify({ ...data, content: [{ type: "reasoning", text }] }), 1099, "m-1099")
    db.exec("CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id,seq)")
    const input = historyQuerySchema.parse({ sessionID: "s", query: "wall_geometry_source", includeTechnical: false })
    const signal = new AbortController().signal
    const first = await queryHistoryPage(db, scope, input, signal)
    assert.deepEqual(first.hits.map(hit => [hit.messageID, hit.partIndex, hit.kind, hit.excerpt]), [["m-1098", 2, "text", text]])
    assert(first.cursor)

    // This write is outside the first batch's horizon even though its sequence is older.
    db.prepare("INSERT INTO session_message VALUES ('late','s','assistant',?,?)")
      .run(1098, JSON.stringify({ ...data, content: [{ type: "text", text }] }))
    const messages = first.hits.map(hit => hit.messageID)
    let scanned = first.scanned, cursor: string | null = first.cursor
    while (cursor) {
      const page = await queryHistoryPage(db, scope, { ...input, cursor }, signal)
      messages.push(...page.hits.map(hit => hit.messageID))
      scanned += page.scanned
      cursor = page.cursor
    }
    assert.deepEqual(messages, ["m-1098", "m-1097"])
    assert.equal(scanned, 1100)
  } finally { db.close() }
})

test("whole-message batch transaction is CAS checked, fenced and idempotent", () => {
  const db = fixture()
  const identity = { key: "challenge", nonce: "fresh", directory: "/repo", projectID: "p" }
  db.prepare("INSERT INTO kv VALUES (?, ?, 0, 0)").run(identity.key, JSON.stringify(identity.nonce))
  const target = { sessionID: "s", messageID: "m-0", revision: revision(content) }
  const run = () => pruneTransaction(db, target, () => validateClaimFence(db, "s", identity), storageKey("pruning/receipt/"), true)
  try {
    db.exec("UPDATE session_v2 SET time_suspended=1")
    assert.deepEqual(run(), { status: "blocked", reason: "maintenance_required" })
    db.exec("UPDATE session_v2 SET time_suspended=NULL")
    const result = run()
    assert.equal(result.status, "pruned")
    assert.deepEqual(run(), result)
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message").get()!.data)), { ...data, content: [content[2]] })
    assert.equal(pruneTransaction(db, { ...target, revision: "0".repeat(64) }, () => validateClaimFence(db, "s", identity), undefined, true).status, "blocked")
    assert.equal(db.isTransaction, false)
  } finally { db.close() }
})

test("plan skips incomplete/malformed/oversized messages explicitly and never returns tool payloads", async () => {
  const db = fixture()
  try {
    for (const [id, value] of [["active", JSON.stringify({ content, time: { created: 1 } })], ["broken", "{"], ["large", "x".repeat(16 * 1024 * 1024 + 1)]]) {
      db.prepare("INSERT INTO session_message VALUES (?, 's','assistant',1,?)").run(id!, value!)
    }
    const pages = await all(db, scope, { purpose: "prune", sessionID: "s" })
    assert.equal(pages.reduce((n, p) => n + p.skipped, 0), 3)
    assert.deepEqual(pages.flatMap(p => p.candidates).map(c => c.messageID), ["m-0"])
    assert(!JSON.stringify(pages).includes("historical needle"))
  } finally { db.close() }
})

test("search excludes messages at or after a staged revert boundary in session order", async () => {
  const db = fixture(0)
  try {
    db.prepare("INSERT INTO session_message VALUES ('msg_z', 's', 'user', 1, ?)").run(JSON.stringify({ text: "revertneedle kept" }))
    db.prepare("INSERT INTO session_message VALUES ('msg_b', 's', 'user', 2, ?)").run(JSON.stringify({ text: "revertneedle boundary" }))
    db.prepare("INSERT INTO session_message VALUES ('msg_a', 's', 'assistant', 3, ?)").run(JSON.stringify({ content: [{ type: "text", text: "revertneedle hidden" }] }))
    db.prepare("UPDATE session_v2 SET revert=? WHERE id='s'").run(JSON.stringify({ messageID: "msg_b" }))
    const hits = (await all(db, scope, { purpose: "search", query: "revertneedle" })).flatMap(p => p.hits)
    assert.deepEqual(hits.map(hit => hit.messageID), ["msg_z"])
  } finally { db.close() }
})

test("literal excerpts map expanding Unicode case folds and avoid splitting surrogate pairs", async () => {
  const db = fixture(0)
  try {
    db.prepare("INSERT INTO session_message VALUES ('m_dotted', 's', 'user', 1, ?)").run(JSON.stringify({ text: `${"İ".repeat(350)}needle_target_here` }))
    db.prepare("INSERT INTO session_message VALUES ('m_emoji', 's', 'user', 2, ?)").run(JSON.stringify({ text: `${"😀".repeat(120)}xneedle_emoji${"😀".repeat(160)}` }))
    db.prepare("INSERT INTO session_message VALUES ('m_astral', 's', 'user', 3, ?)").run(JSON.stringify({ text: `${"😀İ".repeat(200)}needle_astral` }))
    db.prepare("INSERT INTO session_message VALUES ('m_mid', 's', 'user', 4, ?)").run(JSON.stringify({ text: `${"a".repeat(120)}İ${"b".repeat(120)}` }))

    const dottedHits = (await all(db, scope, { purpose: "search", query: "needle_target_here" })).flatMap(p => p.hits)
    assert.equal(dottedHits.length, 1)
    assert(dottedHits[0].excerpt.includes("needle_target_here"), `expected match in excerpt, got: ${JSON.stringify(dottedHits[0].excerpt)}`)
    assert(dottedHits[0].excerpt.length <= 320)

    const emojiHits = (await all(db, scope, { purpose: "search", query: "needle_emoji" })).flatMap(p => p.hits)
    assert.equal(emojiHits.length, 1)
    assert(emojiHits[0].excerpt.includes("needle_emoji"))
    assert.equal(Buffer.from(emojiHits[0].excerpt, "utf8").toString("utf8"), emojiHits[0].excerpt, "excerpt must not contain lone UTF-16 surrogates")
    assert.equal(emojiHits[0].excerpt.length, 319, "both start and end surrogate guards trim one split code unit")

    const astralHits = (await all(db, scope, { purpose: "search", query: "needle_astral" })).flatMap(p => p.hits)
    assert.equal(astralHits.length, 1)
    assert(astralHits[0].excerpt.includes("needle_astral"))
    assert.equal(Buffer.from(astralHits[0].excerpt, "utf8").toString("utf8"), astralHits[0].excerpt)
    assert(astralHits[0].excerpt.length <= 320)

    const midHits = (await all(db, scope, { purpose: "search", query: "\u0307" })).flatMap(p => p.hits)
    const midHit = midHits.find(hit => hit.messageID === "m_mid")
    assert(midHit, "expected mid-expansion hit on m_mid")
    assert(midHit.excerpt.includes("İ"), `mid-expansion match must include source character, got: ${JSON.stringify(midHit.excerpt)}`)
  } finally { db.close() }
})

test("pruneBatchSlice bounds synchronous slices and isolates per-item conflicts in one transaction", () => {
  const db = fixture(4)
  const identity = { key: "challenge", nonce: "fresh", directory: "/repo", projectID: "p" }
  db.prepare("INSERT INTO kv VALUES (?, ?, 0, 0)").run(identity.key, JSON.stringify(identity.nonce))
  const rev = revision(content)
  try {
    const first = pruneBatchSlice(
      db,
      "s",
      [
        { messageID: "m-0", revision: rev },
        { messageID: "m-1", revision: "0".repeat(64) },
        { messageID: "m-2", revision: rev },
        { messageID: "m-3", revision: rev },
      ],
      0,
      () => validateClaimFence(db, "s", identity),
      storageKey("pruning/receipt/"),
      { maxBytes: 1 },
    )
    assert.equal(first.blocked, undefined)
    assert.equal(first.entries.length, 1)
    assert.equal(first.entries[0].result.status, "pruned")
    const rest = pruneBatchSlice(
      db,
      "s",
      [
        { messageID: "m-0", revision: rev },
        { messageID: "m-1", revision: "0".repeat(64) },
        { messageID: "m-2", revision: rev },
        { messageID: "m-3", revision: rev },
      ],
      1,
      () => validateClaimFence(db, "s", identity),
      storageKey("pruning/receipt/"),
      { maxMs: Number.POSITIVE_INFINITY },
    )
    assert.equal(rest.blocked, undefined)
    assert.deepEqual(rest.entries.map(e => e.result.status), ["blocked", "pruned", "pruned"])
    assert.equal(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-1'").get()!.data)).content.length, 3)
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-2'").get()!.data)).content, [content[2]])
    assert.equal(db.isTransaction, false)
  } finally { db.close() }
})

test("pruneBatchSlice aborts the slice if an outer rollback breaks savepoint isolation", () => {
  const db = fixture(3)
  const rev = revision(content)
  try {
    db.exec(`CREATE TRIGGER abort_mid_slice BEFORE UPDATE ON session_message
      WHEN NEW.id = 'm-1'
      BEGIN SELECT RAISE(ROLLBACK, 'outer abort'); END;`)
    assert.throws(() => pruneBatchSlice(
      db,
      "s",
      [
        { messageID: "m-0", revision: rev },
        { messageID: "m-1", revision: rev },
        { messageID: "m-2", revision: rev },
      ],
      0,
      () => undefined,
      storageKey("pruning/receipt/"),
      { maxMs: Number.POSITIVE_INFINITY },
    ))
    assert.equal(db.isTransaction, false)
    // Neither m-0 (rolled back with outer tx) nor m-2 (never executed unfenced) may be modified.
    for (const id of ["m-0", "m-1", "m-2"]) {
      assert.equal(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id=?").get(id)!.data)).content.length, 3, id)
    }
    assert.equal(db.prepare("SELECT count(*) AS n FROM kv").get()!.n, 0)
  } finally { db.close() }
})
