import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import plugin from "./plugin"
import { pruneBoundBatch } from "./history-service"
import { pruneBoundBatchMessages } from "./service"
import { storageDirectory } from "./storage-path"
import { storageKey } from "./claim-fence"
import { revision } from "./planner"

// Exercise the real RPC handlers, storage challenge and file-backed transaction.
// No shared service, user configuration or real conversation is involved.
for (const version of ["0.0.0-beta-19425", "future-release", undefined]) {
 for (const workspaceID of [undefined, "legacy-native-workspace"]) {
  test(`pruning uses storage capabilities, not runtime version ${version}, workspace ${workspaceID}`, async () => {
    const root = await mkdtemp(path.join(os.tmpdir(), "pruning-capabilities-"))
    const filename = path.join(root, "fixture.db")
    const db = new DatabaseSync(filename)
    const content = [{ type: "reasoning", text: "REMOVE" }, { type: "text", text: "KEEP" }]
    const data = { time: { completed: 1 }, content }
    const input = { sessionID: "s", messageID: "m", revision: revision(content), indexes: [0] }
    let handlers: any
    const events: unknown[] = []
    let cleanup: (() => unknown) | void = undefined
    try {
      db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,time_suspended INTEGER,time_compacting INTEGER,revert TEXT);
        CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY,owner_id TEXT);
        INSERT INTO event_sequence VALUES('s',NULL);
        CREATE TABLE event(aggregate_id TEXT);
        CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
        CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,data TEXT);`)
      db.prepare("INSERT INTO session_v2 VALUES('s',?,'p',?,NULL,NULL,NULL)").run(storageDirectory(root), workspaceID ?? null)
      db.prepare("INSERT INTO session_message VALUES('m','s','assistant',?)").run(JSON.stringify(data))
      const location = { directory: root, workspaceID, project: { id: "p" } }
      cleanup = await plugin.setup({
        app: { version },
        options: { databasePath: filename },
        location,
        tool: { transform: async () => ({ dispose: async () => {} }) },
        session: { get: async () => ({ location: { directory: root, workspaceID }, projectID: "p" }) },
        storage: {
          set: async (key: string, value: unknown) => {
            db.prepare("INSERT INTO kv VALUES(?,?,1,1)").run(storageKey(key), JSON.stringify(value))
          },
          remove: async (key: string) => { db.prepare("DELETE FROM kv WHERE key=?").run(storageKey(key)) },
        },
        rpc: { register: async (_definition: unknown, implementation: unknown) => {
          handlers = implementation
          return { dispose: async () => {}, events: { emit: async (...event: unknown[]) => { events.push(event) } } }
        } },
      } as any)
      assert.equal((await handlers.preview({ sessionID: "s", messageID: "m" })).liveMutation, true)
      const call = { signal: new AbortController().signal }
      location.workspaceID = "foreign-context"
      assert.deepEqual(await handlers.preview({ sessionID: "s", messageID: "m" }), { status: "blocked", reason: "not_deletable" })
      assert.deepEqual(await handlers.prune(input, call), { status: "blocked", reason: "not_deletable" })
      assert.equal(db.prepare("SELECT count(*) AS n FROM kv").get()!.n, 0)
      location.workspaceID = workspaceID
      db.exec("UPDATE session_v2 SET workspace_id='foreign-storage'")
      assert.deepEqual(await handlers.preview({ sessionID: "s", messageID: "m" }), { status: "blocked", reason: "unavailable" })
      assert.deepEqual(await handlers.prune(input, call), { status: "blocked", reason: "not_deletable" })
      db.prepare("UPDATE session_v2 SET workspace_id=?").run(workspaceID ?? null)
      // Native storage capabilities still fail closed irrespective of the label.
      db.exec("ALTER TABLE session_v2 RENAME COLUMN time_suspended TO missing_claim")
      assert.deepEqual(await handlers.prune(input, call), { status: "blocked", reason: "unsupported_storage" })
      assert.deepEqual(JSON.parse(db.prepare("SELECT data FROM session_message").get()!.data as string), data)
      assert.equal(events.length, 0)
      db.exec("ALTER TABLE session_v2 RENAME COLUMN missing_claim TO time_suspended")
      db.exec("UPDATE session_v2 SET time_suspended=1")
      assert.deepEqual(await handlers.prune(input, call), { status: "blocked", reason: "maintenance_required" })
      db.exec("UPDATE session_v2 SET time_suspended=NULL")
      const result = await handlers.prune(input, call)
      assert.equal(result.status, "pruned")
      assert.deepEqual(await handlers.prune(input, call), result)
      assert.deepEqual(JSON.parse(db.prepare("SELECT data FROM session_message").get()!.data as string).content, [content[1]])
      assert.equal(events.length, 2)
      assert.equal(db.prepare("SELECT count(*) AS n FROM kv").get()!.n, 1, "only the atomic receipt remains")
    } finally {
      await cleanup?.()
      db.close()
      await rm(root, { recursive: true, force: true })
    }
  })
 }
}

test("pruneBatch executes in one challenge/event, isolates per-message conflicts, reuses plan binding and yields bounded slices", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "pruning-batch-"))
  const filename = path.join(root, "fixture.db")
  const db = new DatabaseSync(filename)
  const content = [
    { type: "reasoning", text: "REMOVE REASONING" },
    { type: "tool", id: "call_1", tool: "bash", state: { status: "completed", input: {}, content: [{ type: "text", text: "output" }] } },
    { type: "text", text: "KEEP" },
  ]
  const data = { time: { completed: 1 }, content }
  const rev = revision(content)
  let handlers: any
  const events: unknown[] = []
  let storageSets = 0
  let storageRemoves = 0
  let sessionGets = 0
  let cleanup: (() => unknown) | void = undefined
  try {
    db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,time_suspended INTEGER,time_compacting INTEGER,revert TEXT);
      CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY,owner_id TEXT);
      INSERT INTO event_sequence VALUES('s',NULL);
      CREATE TABLE event(aggregate_id TEXT);
      CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);`)
    db.prepare("INSERT INTO session_v2 VALUES('s',?,'p',NULL,NULL,NULL,NULL)").run(storageDirectory(root))
    for (let i = 0; i < 40; i++) {
      db.prepare("INSERT INTO session_message VALUES(?, 's', 'user', ?, ?)").run(`u-${i}`, i * 2 + 1, "{not json")
      db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, ?)").run(`m-${i}`, i * 2 + 2, JSON.stringify(data))
    }
    const ctx: any = {
      app: { version: "2.5.1" },
      options: { databasePath: filename },
      location: { directory: root, project: { id: "p" } },
      tool: { transform: async () => ({ dispose: async () => {} }) },
      session: { get: async () => { sessionGets++; return { id: "s", location: { directory: root }, projectID: "p" } } },
      storage: {
        set: async (key: string, value: unknown) => {
          storageSets++
          db.prepare("INSERT INTO kv VALUES(?,?,1,1)").run(storageKey(key), JSON.stringify(value))
        },
        remove: async (key: string) => {
          storageRemoves++
          db.prepare("DELETE FROM kv WHERE key=?").run(storageKey(key))
        },
      },
      rpc: { register: async (_definition: unknown, implementation: unknown) => {
        handlers = implementation
        return { dispose: async () => {}, events: { emit: async (...event: unknown[]) => { events.push(event) } } }
      } },
    }
    cleanup = await plugin.setup(ctx)
    const call = { signal: new AbortController().signal }

    // Plan spans 2 pages (40 assistant rows > 32), skips malformed user rows, and reuses its read binding.
    const candidates: Array<{ messageID: string; revision: string; toolCount: number; reasoningCount: number }> = []
    let cursor: string | undefined
    let pages = 0
    do {
      pages++
      const page = await handlers.history({ sessionID: "s", purpose: "prune", query: "", includeTechnical: true, ...(cursor ? { cursor } : {}) }, call)
      assert.equal(page.status, "page")
      assert.equal(page.skipped, 0, "non-assistant rows must not be parsed or counted as skipped")
      candidates.push(...page.candidates)
      cursor = page.cursor ?? undefined
    } while (cursor)
    assert.equal(pages, 2)
    assert.equal(candidates.length, 40)
    assert.equal(storageSets, 1, "reuseBinding avoids repeated KV writes across history pages")
    assert.equal(storageRemoves, 1)

    // Batch prune 35 candidates with 1 stale revision in the middle: single challenge, single event, conflict isolated.
    storageSets = 0; storageRemoves = 0; sessionGets = 0; events.length = 0
    const batch = candidates.slice(0, 35).map((c, idx) => idx === 17 ? { ...c, revision: "0".repeat(64) } : c)
    const first = await handlers.pruneBatch({ sessionID: "s", candidates: batch }, call)
    assert.equal(first.results.length, 35)
    assert.equal(first.results[17].result.status, "blocked")
    assert.equal(first.results[17].result.reason, "conflict")
    assert.equal(first.results.filter((entry: any) => entry.result.status === "pruned").length, 34)
    assert.equal(storageSets, 1, "one storage challenge per batch")
    assert.equal(storageRemoves, 1)
    assert.equal(sessionGets, 1, "one session.get per batch")
    assert.equal(events.length, 1, "one pruned event per batch")
    // Unpruned conflicted message kept its technical parts; pruned neighbors kept only text.
    assert.equal(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-17'").get()!.data)).content.length, 3)
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-16'").get()!.data)).content, [content[2]])
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-18'").get()!.data)).content, [content[2]])

    // Exact retry returns stored receipts and emits one event without rewriting messages.
    const retry = await handlers.pruneBatch({ sessionID: "s", candidates: batch }, call)
    assert.deepEqual(retry, first)
    assert.equal(events.length, 2)

    // Bounded slice yielding re-checks the claim fence between slices.
    const remaining = candidates.slice(35)
    const sliceResults = await pruneBoundBatchMessages(ctx, "s", remaining.map(c => ({ messageID: c.messageID, revision: rev })), call.signal, { maxBytes: 1 })
    assert.equal(sliceResults.length, 5)
    assert(sliceResults.every(entry => entry.result.status === "pruned"))

    // Claim fence blocks remaining candidates when time_suspended is set before slice.
    db.exec("UPDATE session_v2 SET time_suspended=1")
    const blocked = await handlers.pruneBatch({ sessionID: "s", candidates: [candidates[17]] }, call)
    assert.deepEqual(blocked.results, [{ messageID: "m-17", result: { status: "blocked", reason: "maintenance_required" } }])
    assert.equal(events.length, 2, "blocked batch emits no pruned event")

    // Inter-slice abort still emits one pruned event for already-committed slices.
    db.exec("UPDATE session_v2 SET time_suspended=NULL")
    db.prepare("INSERT INTO session_message VALUES('m-abort-1', 's', 'assistant', 200, ?)").run(JSON.stringify(data))
    db.prepare("INSERT INTO session_message VALUES('m-abort-2', 's', 'assistant', 201, ?)").run(JSON.stringify(data))
    const abortController = new AbortController()
    const abortEvents: unknown[] = []
    let notifyCalls = 0
    await assert.rejects(
      pruneBoundBatch(
        {
          ...ctx,
          storage: {
            ...ctx.storage,
            set: async (k: string, v: unknown) => {
              await ctx.storage.set(k, v)
              // Schedule abort during the yield between slice 1 and slice 2.
              setImmediate(() => abortController.abort())
            },
          },
        },
        {
          sessionID: "s",
          candidates: [
            { messageID: "m-abort-1", revision: rev, toolCount: 1, reasoningCount: 1 },
            { messageID: "m-abort-2", revision: rev, toolCount: 1, reasoningCount: 1 },
          ],
        },
        abortController.signal,
        async (sid, res) => { notifyCalls++; abortEvents.push({ sid, res }) },
        { maxBytes: 1 },
      ),
      { name: "AbortError" },
    )
    assert.equal(notifyCalls, 1, "committed slice 1 must still emit one pruned event before abort propagates")
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-abort-1'").get()!.data)).content, [content[2]])
    assert.equal(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-abort-2'").get()!.data)).content.length, 3)

    const selective = { sessionID: "s", only: "tool", candidates: [candidates[17]] }
    const mismatch = await handlers.pruneKindBatch({ ...selective,
      candidates: [{ ...candidates[17], toolCount: 2 }] }, call)
    assert.deepEqual(mismatch.results[0].result, { status: "blocked", reason: "conflict" })
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-17'").get()!.data)).content, content)
    const tools = await handlers.pruneKindBatch(selective, call)
    assert.equal(tools.results[0].result.removedCount, 1)
    assert.deepEqual(JSON.parse(String(db.prepare("SELECT data FROM session_message WHERE id='m-17'").get()!.data)).content,
      [content[0], content[2]])
    assert.deepEqual(await handlers.pruneKindBatch(selective, call), tools)
    await assert.rejects(handlers.pruneBatch(selective, call))
    await assert.rejects(handlers.pruneKindBatch({ sessionID: "s", candidates: [candidates[17]] }, call))

    // Database open failure returns blocked cleanly instead of throwing.
    const openErr = await pruneBoundBatchMessages(
      { ...ctx, options: { databasePath: root } },
      "s",
      [{ messageID: "m-abort-2", revision: rev }],
      call.signal,
    )
    assert.deepEqual(openErr, [{ messageID: "m-abort-2", result: { status: "blocked", reason: "unsupported_storage" } }])
  } finally {
    await cleanup?.()
    db.close()
    await rm(root, { recursive: true, force: true })
  }
})

test("read-only RPCs reuse verified binding without locking DB replacement on Windows", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-binding-"))
  const filename = path.join(root, "opencode.db")
  const initDb = (file: string, markerText: string) => {
    const handle = new DatabaseSync(file)
    handle.exec(`PRAGMA journal_mode=WAL;
      CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,time_suspended INTEGER,time_compacting INTEGER,revert TEXT,title TEXT,parent_id TEXT,time_archived INTEGER,time_created INTEGER,time_updated INTEGER,metadata TEXT);
      CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);`)
    handle.prepare("INSERT INTO session_v2 VALUES('s',?,'p',NULL,NULL,NULL,NULL,'Demo',NULL,NULL,1,1,NULL)").run(storageDirectory(root))
    for (let i = 1; i <= 30; i++) {
      handle.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, ?, ?, ?)").run(
        `m-${i}`, i, i, i, JSON.stringify({ time: { created: i, completed: i }, content: [{ type: "text", text: `${markerText}-${i}` }] }),
      )
    }
    return handle
  }
  let db = initDb(filename, "first")
  let cleanup: Awaited<ReturnType<NonNullable<typeof plugin.setup>>> | undefined
  let storageSets = 0
  let storageRemoves = 0
  let handlers: any
  const ctx: any = {
    app: { version: "2.5.1" },
    options: { databasePath: filename },
    location: { directory: root, project: { id: "p" } },
    tool: { transform: async () => ({ dispose: async () => {} }) },
    session: { get: async () => ({ id: "s", location: { directory: root }, projectID: "p" }) },
    storage: {
      set: async (key: string, value: unknown) => {
        storageSets++
        db.prepare("INSERT INTO kv VALUES(?,?,1,1)").run(storageKey(key), JSON.stringify(value))
      },
      remove: async (key: string) => {
        storageRemoves++
        db.prepare("DELETE FROM kv WHERE key=?").run(storageKey(key))
      },
    },
    rpc: { register: async (_definition: unknown, implementation: unknown) => {
      handlers = implementation
      return { dispose: async () => {}, events: { emit: async () => {} } }
    } },
  }
  try {
    cleanup = await plugin.setup(ctx)
    const call = { signal: new AbortController().signal }

    // Initial read verifies binding once; follow-up concurrent reads across window, assets, images and history incur zero KV writes.
    const w0 = await handlers.window({ sessionID: "s", target: { kind: "latest" } }, call)
    assert.equal(w0.status, "window")
    assert.equal(w0.messages.length, 30)
    assert.equal(storageSets, 1)
    assert.equal(storageRemoves, 1)

    const [w1, w2, assets, images, hist] = await Promise.all([
      handlers.window({ sessionID: "s", target: { kind: "latest" } }, call),
      handlers.window({ sessionID: "s", target: { kind: "oldest" } }, call),
      handlers.assets({ sessionID: "s" }, call),
      handlers.images({ sessionID: "s" }, call),
      handlers.history({ sessionID: "s", purpose: "search", query: "first-15", includeTechnical: false }, call),
    ])
    assert.equal(w1.status, "window")
    assert.equal(w1.messages.length, 30)
    assert.equal(w2.status, "window")
    assert.equal(w2.messages.length, 30)
    assert.equal(assets.status, "page")
    assert.equal(images.status, "page")
    assert.equal(hist.status, "page")
    assert.equal(storageSets, 1, "subsequent read-only RPCs must reuse verified binding without KV writes")
    assert.equal(storageRemoves, 1)

    // Database handles are closed after each read, so replacing the DB file while the plugin stays active succeeds cleanly.
    db.close()
    await rm(filename, { force: true })
    await rm(`${filename}-wal`, { force: true })
    await rm(`${filename}-shm`, { force: true })
    const replacement = path.join(root, "replacement.db")
    db = initDb(replacement, "rotated")
    ctx.options.databasePath = replacement
    const rotated = await handlers.window({ sessionID: "s", target: { kind: "latest" } }, call)
    assert.equal(rotated.status, "window")
    assert.equal(rotated.messages[0].content[0].text, "rotated-1")
    assert.equal(storageSets, 2, "new inode must trigger a fresh storage binding challenge")
  } finally {
    await cleanup?.()
    db.close()
    await rm(root, { recursive: true, force: true })
  }
})

test("unfiltered navigation window fetches exact selected IDs even with NULL or duplicate seq values", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-seq-edge-"))
  const filename = path.join(root, "opencode.db")
  const db = new DatabaseSync(filename)
  db.exec(`PRAGMA journal_mode=WAL;
    CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT);
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);`)
  db.prepare("INSERT INTO session_v2 VALUES('s',?,'p',NULL,NULL)").run(storageDirectory(root))
  // Insert a NULL-seq row and >200 rows sharing duplicate seq values at the window boundary.
  const insert = db.prepare("INSERT INTO session_message VALUES(?,'s','assistant',?,?)")
  insert.run("m-null", null, JSON.stringify({ time: { created: 1, completed: 1 }, content: [{ type: "text", text: "null-seq" }] }))
  for (let i = 1; i <= 210; i++) {
    // Rows 1..205 share duplicate seq = 5 (crossing the 200-row boundary); rows 206..210 have distinct higher seqs.
    const seq = i <= 205 ? 5 : 10 + (i - 205)
    insert.run(`m-${String(i).padStart(3, "0")}`, seq, JSON.stringify({ time: { created: i, completed: i }, content: [{ type: "text", text: `msg-${i}` }] }))
  }
  let cleanup: Awaited<ReturnType<NonNullable<typeof plugin.setup>>> | undefined
  let handlers: any
  const ctx: any = {
    app: { version: "2.5.1" },
    options: { databasePath: filename },
    location: { directory: root, project: { id: "p" } },
    tool: { transform: async () => ({ dispose: async () => {} }) },
    session: { get: async () => ({ id: "s", location: { directory: root }, projectID: "p" }) },
    storage: {
      set: async (key: string, value: unknown) => {
        db.prepare("INSERT INTO kv VALUES(?,?)").run(storageKey(key), JSON.stringify(value))
      },
      remove: async (key: string) => {
        db.prepare("DELETE FROM kv WHERE key=?").run(storageKey(key))
      },
    },
    rpc: { register: async (_definition: unknown, implementation: unknown) => {
      handlers = implementation
      return { dispose: async () => {}, events: { emit: async () => {} } }
    } },
  }
  try {
    cleanup = await plugin.setup(ctx)
    const call = { signal: new AbortController().signal }
    const oldest = await handlers.window({ sessionID: "s", target: { kind: "oldest" } }, call)
    assert.equal(oldest.status, "window")
    assert.equal(oldest.messages.length, 200, "oldest window must return exact 200 selected rows including NULL-seq row")
    assert.equal(oldest.messages[0].id, "m-null")
    const latest = await handlers.window({ sessionID: "s", target: { kind: "latest" } }, call)
    assert.equal(latest.status, "window")
    assert.equal(latest.messages.length, 200, "latest window must return exact 200 selected rows despite duplicate boundary seq")
    assert.equal(latest.messages.at(-1).id, "m-210")
  } finally {
    await cleanup?.()
    db.close()
    await rm(root, { recursive: true, force: true })
  }
})
