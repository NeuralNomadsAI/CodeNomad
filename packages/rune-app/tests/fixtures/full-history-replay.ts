// bun packages/rune-app/tests/fixtures/full-history-replay.ts <db> <session-id>...
// Pass the printed URL as RUNE_HISTORY_REPLAY, and the IDs as RUNE_HISTORY_SESSIONS
// (comma separated), to the ignored `full_history_replay` Rune test.
import { createHash } from "node:crypto"
import { createServer, type ServerResponse } from "node:http"
import { DatabaseSync } from "node:sqlite"
import { readNavigationWindow, readSessionOutline } from "../../../opencode-plugins/src/opencode/session-pruning/navigation-store"

const [filename, ...ids] = process.argv.slice(2)
if (!filename || !ids.length) throw new Error("Provide a native database and session IDs")
const db = new DatabaseSync(filename, { readOnly: true })
db.exec("PRAGMA query_only=ON")
const lookup = db.prepare("SELECT directory, project_id, workspace_id FROM session_v2 WHERE id=?")
const sessions = new Map(ids.map(id => {
  const row = lookup.get(id)
  if (!row) throw new Error(`Unknown session: ${id}`)
  const scope = {
    sessionID: id, directory: String(row.directory), projectID: String(row.project_id),
    workspaceID: row.workspace_id == null ? undefined : String(row.workspace_id),
  }
  const published = { id, location: { directory: "/private" }, projectID: "project", title: "History replay" }
  const stamp = createHash("sha256").update(JSON.stringify([id, "project", "/private", null])).digest("hex")
  return [id, { scope, published, stamp }] as const
}))
db.close()

function reply(res: ServerResponse, value: unknown, stamp?: string) {
  const body = JSON.stringify(value)
  if (stamp) res.setHeader("X-CodeNomad-History-Placement", stamp)
  res.writeHead(200, { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) })
  res.end(body)
}

// Keep native IDs, types, cursors and part positions while replacing private bodies and tool arguments.
function scrub(row: Record<string, unknown>) {
  const text = (value: unknown) => typeof value === "string" && value.trim() ? "Transcript passage" : ""
  return {
    id: row.id, type: row.type, time: { created: 1, completed: 1 },
    text: text(row.text), summary: text(row.summary),
    content: Array.isArray(row.content) ? row.content.map((part, ordinal) => {
      if (part.type === "text" || part.type === "reasoning") {
        return { type: part.type, text: text(part.text), synthetic: part.synthetic, ignored: part.ignored }
      }
      if (part.type === "tool") {
        return { type: "tool", id: part.id ?? `call-${ordinal}`, name: part.name ?? part.tool ?? "read",
          state: { status: "completed", content: [{ type: "text", text: "Tool result" }] } }
      }
      return { type: "unqualified" }
    }) : undefined,
  }
}

createServer(async (req, res) => {
  try {
    const url = new URL(req.url ?? "/", "http://127.0.0.1")
    if (url.pathname === "/api/meta") {
      return reply(res, { apiContract: 1, serverId: "timeline-replay", capabilities: ["history-prefetch"] })
    }
    if (url.pathname === "/api/events") {
      res.writeHead(200, { "Content-Type": "text/event-stream" })
      res.write('data: {"type":"instance.eventStatus","instanceId":"owned","status":"connected"}\n\n')
      return
    }
    if (req.method === "GET") {
      const session = sessions.get(url.pathname.split("/").at(-1) ?? "")
      return reply(res, session ? { data: session.published } : { data: [], location: { directory: "/private" } })
    }
    if (!/\/session-history\/(?:outline|window)$/.test(url.pathname)) {
      return reply(res, { data: [] })
    }
    let bytes = 0
    const chunks: Buffer[] = []
    for await (const chunk of req) {
      bytes += chunk.length
      if (bytes > 64 * 1024) throw new Error("Oversized history request")
      chunks.push(chunk)
    }
    const body = JSON.parse(Buffer.concat(chunks).toString())
    const session = sessions.get(body.sessionID)
    if (!session) throw new Error("Unknown history scope")
    const source = new DatabaseSync(filename, { readOnly: true })
    source.exec("PRAGMA query_only=ON")
    const signal = AbortSignal.timeout(90_000)
    const start = performance.now()
    try {
      const layout = req.headers["x-codenomad-outline-tools"] === "1" ? "tools" : true
      const result = url.pathname.endsWith("/outline")
        ? await readSessionOutline(source, session.scope, body.cursor, signal, -1, body.known, layout)
        : await readNavigationWindow(source, session.scope, body.target, signal, true)
      const value = result.status === "window" ? { ...result, messages: result.messages.map(scrub) } : result
      const kind = body.target?.kind ?? (body.known?.length ? "with checkpoints" : "cold")
      const counts = result.status === "outline"
        ? `, ${result.checkpoints.filter(c => !c.changed).length} unchanged ranges, ${result.entries.length} entries`
        : ""
      console.log(`${kind}: ${result.status}${counts}, ${Math.round(performance.now() - start)} ms`)
      return reply(res, value, req.headers["x-codenomad-history-placement"] ? session.stamp : undefined)
    } finally { source.close() }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Replay read failed")
    if (!res.headersSent) res.writeHead(500)
    res.end()
  }
}).listen(0, "127.0.0.1", function () {
  const address = this.address()
  if (address && typeof address !== "string") console.log(`http://127.0.0.1:${address.port}/`)
})
