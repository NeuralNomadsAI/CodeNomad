import { createHash } from "node:crypto"
import { Schema } from "effect"
import { MissionDocV3Schema, stopPending, type MissionDocV3, type MissionRunV3 } from "./schema"

const fields = MissionDocV3Schema.fields
export const InventoryInput = Schema.Struct({
  view: Schema.Literals(["summaries", "calendars"]),
  offset: Schema.Number,
  missionID: Schema.optionalKey(Schema.String),
})
export const InventoryOutput = Schema.Struct({
  order: Schema.String,
  total: Schema.Number,
  missions: Schema.Array(Schema.Struct({
    id: fields.id, projectID: fields.projectID, projectCanonical: fields.projectCanonical,
    parentID: fields.parentID, rootID: fields.rootID, sessionID: fields.sessionID,
    title: fields.title, objective: fields.objective, status: fields.status,
    revision: fields.revision, createdAt: fields.createdAt, updatedAt: fields.updatedAt,
    taskCount: Schema.Number, actorCount: Schema.Number, scheduled: Schema.Boolean,
    stopPending: Schema.optionalKey(Schema.Boolean),
    launches: fields.launches, runs: fields.runs, schedules: fields.schedules,
    template: fields.template, notes: fields.notes, profiles: fields.profiles,
  })),
})

// Match the native panel's UTF-16 excerpt without splitting an astral character.
function excerpt(text: string, units: number) {
  return text.slice(0, units).replace(/[\uD800-\uDBFF]$/, "")
}

function projectRun({ summary, ...rest }: MissionRunV3, calendar: boolean): MissionRunV3 {
  if (!calendar || rest.status !== "failed" || !summary) return rest
  // Match clean_failure_text in v2_compat_calendars.rs, including its Unicode character limit.
  const text = summary.replace(/[\p{White_Space}\p{Cc}]+/gu, " ").trim().replace(/\p{Cs}/gu, "�")
  return text ? { ...rest, summary: text.replace(/^(.{240}).+$/u, "$1…") } : rest
}

function row(doc: MissionDocV3, calendar: boolean) {
  const { id, projectID, projectCanonical, parentID, rootID, sessionID, status, revision, createdAt, updatedAt, template } = doc
  const actors = new Set([sessionID, ...doc.nodes.map(node => node.sessionID)].filter(Boolean))
  return {
    id, projectID, projectCanonical, parentID, rootID, status, revision, createdAt, updatedAt, template,
    ...(sessionID !== undefined ? { sessionID } : {}),
    taskCount: doc.nodes.length, actorCount: actors.size, scheduled: doc.schedules.length > 0,
    ...(stopPending(doc) ? { stopPending: true } : {}),
    title: calendar ? doc.title : excerpt(doc.title.trim(), 60),
    objective: calendar ? doc.objective : excerpt(doc.objective, 1004),
    ...(doc.launches !== undefined ? { launches: doc.launches } : {}),
    runs: doc.runs.map(run => projectRun(run, calendar)),
    schedules: calendar ? doc.schedules.map(({ checkpoints: _, ...schedule }) => schedule) : [],
    ...(calendar && doc.notes !== undefined ? { notes: doc.notes } : {}),
    ...(calendar && doc.profiles ? { profiles: doc.profiles } : {}),
  }
}

/** Project before crossing the RPC boundary. Task bodies, reports and rollups belong to detail reads. */
export function inventory(docs: readonly MissionDocV3[], { view, offset }: typeof InventoryInput.Type): typeof InventoryOutput.Type {
  if (!Number.isSafeInteger(offset) || offset < 0) throw new Error("Invalid inventory offset")
  const calendar = view === "calendars"
  const ordered = calendar
    ? docs.filter(d => d.schedules.length && !["completed", "failed", "stopped"].includes(d.status))
    : [...docs].sort((a, b) => b.createdAt - a.createdAt || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0))
  const order = createHash("sha256").update(JSON.stringify(ordered.map(d => [d.id, d.revision]))).digest("base64url")
  const missions = []
  let bytes = 0
  for (const doc of ordered.slice(offset, offset + 50)) {
    const item = row(doc, calendar)
    if (calendar) {
      bytes += Buffer.byteLength(JSON.stringify(item)) + 1
      if (missions.length && bytes > 2 * 1024 * 1024) break
    }
    missions.push(item)
  }
  return { order, total: ordered.length, missions }
}
