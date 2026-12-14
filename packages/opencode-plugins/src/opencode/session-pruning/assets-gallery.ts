import type { DatabaseSync } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { ownedSession } from "./navigation-scope"
import type { HistoryScope } from "./history-store"
import type { AssetReadResult, AssetTarget } from "./assets-contract"
import { assetBytes, cursorSchema, hash, listed, MESSAGE_LIMIT, storedAsset } from "./assets-store"
import { GALLERY_RESPONSE_LIMIT, type GalleryEntry, type GenerationTarget, type ImageReferenceResult, type ImagesResult } from "./assets-gallery-contract"
import { after, annotate, coverage, galleryRowReader, generationState, imageCalls, interval, isGalleryFile, key, labelOf, promptFields, relativeInside, resolveName,
  sameCall, sameFile, visible, writes, writesAnyFile, type Coverage, type GalleryRow, type ImageCall, type Part } from "./assets-gallery-proof"
import { messageStorage } from "./message-storage"

// The image gallery (dev-docs/SESSION_PRUNING_RPC.md#image-gallery): image `read` parts and
// `generate_image` calls (Code Mode `execute` or historical direct calls) of one session, recomputed from the transcript on every request.
const WINDOW_MESSAGES = 32, WINDOW_BYTES = 32 * 1024 * 1024, PAGE_ENTRIES = 64

function owned(db: DatabaseSync, scope: HistoryScope) {
  const boundary = ownedSession(db, scope)
  const session = db.prepare("SELECT parent_id,metadata FROM session_v2 WHERE id=?").get(scope.sessionID!)
  let metadata: any
  try { metadata = typeof session?.metadata === "string" ? JSON.parse(session.metadata) : undefined } catch { metadata = undefined }
  return { boundary, images: session?.parent_id == null && metadata?.["codenomad.companion"] === "design" }
}
/** Snapshot: the highest visible assistant or synthetic `seq`. */
const throughOf = (db: DatabaseSync, sessionID: string, boundary: string | undefined) => Number(db.prepare(`SELECT coalesce(max(seq),0) AS value
  FROM session_message WHERE session_id=? AND type IN ('assistant','synthetic')${visible(boundary)}`).get(sessionID, ...after(boundary))?.value)
const operationTime = (part: Part) => Number.isFinite(part.time?.ran) ? part.time.ran as number : Number.isFinite(part.time?.created) ? part.time.created as number : null
const generationDigest = (call: ImageCall, job: unknown) => hash(call.direct
  ? `${String(call.part.id ?? "")}\u0000${call.status === "completed" ? call.job ?? "" : ""}`
  : `${String(call.part.id ?? "")}\u0000${call.callIndex}\u0000${typeof job === "string" ? job : ""}`)

/** One page: `windowMessages` only narrows the window for tests that compare page sizes. */
export async function listGalleryImages(db: DatabaseSync, scope: HistoryScope, cursor: string | undefined, prompts: boolean, signal: AbortSignal,
  windowMessages = WINDOW_MESSAGES): Promise<ImagesResult> {
  signal.throwIfAborted(); db.exec("BEGIN")
  try {
    const { boundary, images } = owned(db, scope), sessionID = scope.sessionID!
    const binding = hash(JSON.stringify(["images", scope, boundary]))
    const previous = cursor ? cursorSchema.parse(JSON.parse(Buffer.from(cursor, "base64url").toString())) : undefined
    if (previous && previous.binding !== binding) return { status: "blocked", reason: "conflict" }
    const through = previous?.through ?? throughOf(db, sessionID, boundary)
    const where = "session_id=? AND type='assistant'" + visible(boundary), params = [sessionID, ...after(boundary)]
    const storage = messageStorage(db)
    const rows = db.prepare(`SELECT id,seq,${storage.bytes()} AS bytes FROM ${storage.table} WHERE ${where}
      AND seq<=? AND seq<=? ORDER BY seq DESC LIMIT ?`).all(...params, through, previous?.sequence ?? through, Math.min(windowMessages, WINDOW_MESSAGES))
    const read = galleryRowReader(db, storage.table)
    const preloaded = new Map<string, GalleryRow>()
    type WindowItem = { part: number; imageCall?: ImageCall; index?: number }
    const window: Array<{ id: string; seq: number; data: any; items: WindowItem[] }> = []
    let examined = 0, next: { sequence: number; offset: number } | undefined
    for (const row of rows) {
      signal.throwIfAborted()
      const seq = Number(row.seq), bytes = Number(row.bytes)
      if (bytes > MESSAGE_LIMIT) return { status: "blocked", reason: "limit" }
      // A row the byte budget refuses is the continuation; every admitted row is emitted first.
      if (examined && examined + bytes > WINDOW_BYTES) { next = { sequence: seq, offset: 0 }; break }
      examined += bytes
      const loaded = read(sessionID, row.id)
      if (!loaded) return { status: "blocked", reason: "unsupported_storage" }
      const { data } = loaded
      const files = listed(db, data)
      if (!files) return { status: "blocked", reason: "unsupported_storage" }
      preloaded.set(String(row.id), loaded)
      const calls: WindowItem[] = (Array.isArray(data.content) ? data.content as Part[] : [])
        .flatMap((part, index) => imageCalls(part, scope.directory).map(imageCall => ({ part: index, imageCall })))
      const items: WindowItem[] = [...calls, ...files.filter(file => isGalleryFile(data.content[file.part], file.file)).map<WindowItem>(file => ({ part: file.part, index: file.index }))]
        .sort((a, b) => a.part - b.part || (a.imageCall?.callIndex ?? -1) - (b.imageCall?.callIndex ?? -1) || (a.index ?? -1) - (b.index ?? -1))
      window.push({ id: String(row.id), seq, data, items })
      await yieldTurn(undefined, { signal })
    }
    const cov = coverage(db, scope.directory, sessionID, boundary, window[0]?.seq ?? 0, through, preloaded)
    const entries: GalleryEntry[] = []
    let size = 256
    emit: for (const { id, seq, data, items } of window) {
      const offset = seq === previous?.sequence ? previous.offset : 0
      for (let n = offset; n < items.length; n++) {
        if (entries.length === PAGE_ENTRIES) { next = { sequence: seq, offset: n }; break emit }
        const entry = describe(id, seq, data.content[items[n].part], items[n])
        const bytes = Buffer.byteLength(JSON.stringify(entry)) + 1
        if (size + bytes > GALLERY_RESPONSE_LIMIT) { next = { sequence: seq, offset: n }; break emit }
        entries.push(entry); size += bytes
      }
    }
    if (!next) {
      const last = rows.at(-1)
      const older = last && db.prepare(`SELECT seq FROM session_message WHERE ${where} AND seq<? ORDER BY seq DESC LIMIT 1`).get(...params, last.seq)
      if (older) next = { sequence: Number(older.seq), offset: 0 }
    }
    return { status: "page", entries, cursor: next ? Buffer.from(JSON.stringify({ binding, through, ...next })).toString("base64url") : null }

    function describe(messageID: string, seq: number, part: Part, item: WindowItem): GalleryEntry {
      const series = key(messageID), time = operationTime(part)
      if (item.imageCall) {
        const call = item.imageCall, state = generationState(cov, call, seq)
        return { kind: "generation", target: { messageID, part: item.part, ...(call.callIndex !== undefined ? { call: call.callIndex } : {}),
          digest: generationDigest(call, state.job) }, series, time,
          key: state.job ? key(sessionID, state.job) : call.callIndex !== undefined ? key(sessionID, messageID, String(item.part), String(call.callIndex))
            : key(sessionID, messageID, String(item.part)),
          tool: state.tool, outcome: state.outcome, ...(prompts && images ? promptFields(call, state.notice) : {}) }
      }
      const file = part.state.content[item.index!], resolved = resolveName(scope.directory, file.name)
      const annotation = annotate(cov, scope.directory, sessionID, seq, part, resolved)
      const inside = relativeInside(scope.directory, resolved)
      const base = { kind: "image" as const, target: { messageID, part: item.part, index: item.index!, digest: hash(file.uri) }, series, time,
        label: inside ? labelOf(resolved!) : null, mime: String(file.mime) }
      if (annotation.origin === "unverifiable") return { ...base, origin: "unverifiable" }
      const { call, notice, ...proven } = annotation
      return { ...base, ...proven, ...(prompts && images ? promptFields(call, notice) : {}) }
    }
  } finally { db.exec("ROLLBACK") }
}

/** The gallery image a target names: `assetRead`'s bytes behind the gallery membership check of the same bounded read. */
export async function readGalleryImage(db: DatabaseSync, scope: HistoryScope, target: AssetTarget, signal: AbortSignal): Promise<AssetReadResult> {
  signal.throwIfAborted(); db.exec("BEGIN")
  try {
    const found = storedAsset(db, scope.sessionID!, ownedSession(db, scope), target)
    if (found.status !== "file") return { status: "blocked", reason: found.status }
    if (!isGalleryFile(found.tool, found.file)) return { status: "blocked", reason: "not-gallery" }
    return assetBytes(db, found.tool, found.file)
  } finally { db.exec("ROLLBACK") }
}

/**
 * A prefill reference: the target's file path relative to the location when its
 * generation is proven and no later write of that file appears up to the snapshot.
 */
export async function galleryImageReference(db: DatabaseSync, scope: HistoryScope, target: AssetTarget | GenerationTarget, signal: AbortSignal): Promise<ImageReferenceResult> {
  signal.throwIfAborted(); db.exec("BEGIN")
  try {
    const { boundary } = owned(db, scope), sessionID = scope.sessionID!
    const through = throughOf(db, sessionID, boundary)
    // The later-write check already covers every intervening call up to the snapshot.
    const recent = () => coverage(db, scope.directory, sessionID, boundary, through, through, new Map())
    const proof = (seq: number, data: Part, later: Coverage) => coverage(db, scope.directory, sessionID, boundary, seq, through,
      new Map([[target.messageID, { data, projectable: later.rows.find(row => row.seq === seq)?.projectable ?? false }]]), later)
    let seq: number, file: string | undefined, start: number, later: Coverage
    if ("index" in target) {
      const found = storedAsset(db, sessionID, boundary, target)
      if (found.status !== "file") return refused(found.status === "unavailable" ? "changed" : found.status === "limit" ? "unverifiable" : "missing")
      if (!isGalleryFile(found.tool, found.file)) return refused("not-gallery")
      if (!present(found.tool, found.file)) return refused("missing")
      seq = found.seq; file = resolveName(scope.directory, found.file.name)
      later = recent()
      const cov = proof(seq, found.data, later)
      const span = interval(found.tool)
      if (annotate(cov, scope.directory, sessionID, seq, found.tool, file).origin !== "proven" || !span) return refused("unverifiable")
      start = span.start
    } else {
      const storage = messageStorage(db)
      const row = db.prepare(`SELECT seq,${storage.bytes()} AS bytes,CASE WHEN ${storage.bytes()}<=? THEN data END AS data FROM ${storage.table}
        WHERE session_id=? AND type='assistant' AND id=?${visible(boundary)}`).get(MESSAGE_LIMIT, sessionID, target.messageID, ...after(boundary))
      if (!row) return refused("missing")
      if (typeof row.data !== "string") return refused("unverifiable")
      const data = JSON.parse(row.data), part = data.content?.[target.part]
      const matched = imageCalls(part, scope.directory).find(entry => target.call === undefined ? entry.direct : entry.callIndex === target.call)
      if (!matched) return refused("changed")
      seq = Number(row.seq)
      later = recent()
      const cov = proof(seq, data, later)
      const state = generationState(cov, matched, seq)
      if (!matched.direct && state.job === undefined) return refused("unverifiable")
      if (generationDigest(matched, state.job) !== target.digest) return refused("changed")
      if (state.outcome !== "completed" || !state.notice?.file) return refused("unverifiable")
      file = state.notice.file; start = state.notice.time
      if (cov.notices.some(notice => notice.job !== state.job && notice.time === start && sameFile(notice.file, file!))) return refused("unverifiable")
      // Cancellation can be reported before a write settles. Only a verified completion or error rules it out.
      const floor = cov.floorFor(seq), own = matched, written = file
      if (floor === Infinity) return refused("unverifiable")
      const settled = (source: Coverage, entry: { seq: number; call: ImageCall }) => {
        const { outcome } = generationState(source, entry.call, entry.seq)
        return outcome === "completed" || outcome === "error"
      }
      const pending = [...cov.calls.filter(entry => entry.seq >= floor && entry.seq <= seq).map(entry => ({ entry, source: cov })),
        ...later.calls.filter(entry => entry.seq > seq).map(entry => ({ entry, source: later }))]
        .some(({ entry, source }) => !sameCall(entry.call, own) && writes(entry.call, written) && !(Number(entry.call.part.time?.ran) >= start)
          && (!Number.isFinite(entry.call.part.time?.completed) || !settled(source, entry)))
      if (pending) return refused("unverifiable")
    }
    const relative = relativeInside(scope.directory, file)
    if (!relative) return refused("outside")
    // A later call that may write any file leaves the reference unverifiable; one to this file changed it.
    const sinceStart = (entry: { call: ImageCall }) => !(Number(entry.call.part.time?.ran) < start)
    if (!(later.floor <= seq) || later.capped || later.undecoded.some(row => !(row.time < start))
      || later.calls.some(entry => entry.seq >= seq && writesAnyFile(entry.call) && sinceStart(entry))) return refused("unverifiable")
    if (later.calls.some(entry => entry.seq >= seq && writes(entry.call, file!) && sinceStart(entry))
      || later.notices.some(notice => sameFile(notice.file, file!) && notice.time > start)) return refused("changed")
    return { status: "path", path: process.platform === "win32" ? relative.replaceAll("\\", "/") : relative }
  } finally { db.exec("ROLLBACK") }

  function refused(reason: Extract<ImageReferenceResult, { status: "refused" }>["reason"]): ImageReferenceResult {
    return { status: "refused", reason }
  }
  function present(tool: Part, file: Part) { return listed(db, { content: [{ ...tool, state: { ...tool.state, content: [file] } }] })?.length === 1 }
}
