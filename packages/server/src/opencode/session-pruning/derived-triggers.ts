import { createHash } from "node:crypto"
import type { DatabaseSync } from "node:sqlite"

// Triggers a pruning write may fire, matched (whitespace aside) against sqlite_schema: OpenCode's
// session search index in either of its layouts (`packages/core/src/session/search-index.ts`
// upstream) and the Missions journal head (`missions/native-journal-head.ts`, copied because this
// plugin ships alone; derived-triggers.test.ts checks they still agree). Each writes only its own
// derived tables; any other or changed trigger or object fails closed.
const root = "'plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/'"
const accepts = (key: string) => `substr(${key},1,102)=${root} AND substr(${key},127,1)='/' AND instr(substr(${key},128),'/')>0`
const range = (key: string) => `substr(${key},1,instr(substr(${key},128),'/')+127)`
const invalidate = (key: string, where: string) => `INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT ${range(key)},randomblob(24),NULL,NULL WHERE ${where}
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL;`
const MISSION_HEAD = {
  objects: { codenomad_mission_head_v1: "CREATE TABLE codenomad_mission_head_v1(range TEXT PRIMARY KEY,stamp BLOB NOT NULL,prior BLOB,tail TEXT,schema_cookie INTEGER) WITHOUT ROWID" },
  triggers: [
    `CREATE TRIGGER codenomad_mission_head_v1_insert BEFORE INSERT ON kv WHEN ${accepts("NEW.key")} BEGIN
    INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT ${range("NEW.key")},randomblob(24),NULL,NEW.key WHERE NOT EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)
    ON CONFLICT(range) DO UPDATE SET prior=codenomad_mission_head_v1.stamp,stamp=excluded.stamp,tail=excluded.tail;
    ${invalidate("NEW.key", "EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)")} END`,
    `CREATE TRIGGER codenomad_mission_head_v1_update AFTER UPDATE ON kv WHEN ${accepts("OLD.key")} OR ${accepts("NEW.key")} BEGIN
    ${invalidate("OLD.key", accepts("OLD.key"))}
    ${invalidate("NEW.key", `OLD.key<>NEW.key AND ${accepts("NEW.key")}`)} END`,
    `CREATE TRIGGER codenomad_mission_head_v1_delete AFTER DELETE ON kv WHEN ${accepts("OLD.key")} BEGIN ${invalidate("OLD.key", "1")} END`,
  ],
}

// OpenCode's index, as its `search-index.ts` builds it: "compact" (contentless FTS5) where SQLite
// supports contentless_delete, "text" (external content in the document table) otherwise.
type Layout = "compact" | "text"
const Columns = "title, summary, user_text, assistant_text"
const Tokenizer = "tokenize='porter unicode61 remove_diacritics 2'"
const Indexed = "'user', 'assistant', 'compaction'"
const finished = (row: string) =>
  `(${row}.type <> 'assistant' OR NOT json_valid(${row}.data) OR json_extract(${row}.data, '$.time.completed') IS NOT NULL)`
const parentFinished = (row: string) =>
  `EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = ${row}.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL)`
const remove = (layout: Layout, id: string) => layout === "compact"
  ? `DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = ${id});
       DELETE FROM session_search_document WHERE source_id = ${id};`
  : `DELETE FROM session_search_document WHERE source_id = ${id};`
const reindex = (layout: Layout, id: string, session: string) => layout === "compact"
  ? `${remove("compact", id)}
       INSERT INTO session_search_document (source_id, session_id) VALUES (${id}, ${session});
       INSERT INTO session_search (rowid, ${Columns})
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = ${id} AND document.source_id = ${id};`
  : `DELETE FROM session_search_document WHERE source_id = ${id};
       INSERT INTO session_search_document (source_id, session_id, ${Columns})
         SELECT source_id, session_id, ${Columns} FROM session_search_source WHERE source_id = ${id};`
const sourceTriggers = (layout: Layout) => ({
  session_search_message_insert: `AFTER INSERT ON session_message WHEN NEW.type IN (${Indexed}) AND ${finished("NEW")} BEGIN ${reindex(layout, "NEW.id", "NEW.session_id")} END`,
  session_search_message_update: `AFTER UPDATE OF type, data ON session_message WHEN (NEW.type IN (${Indexed}) AND ${finished("NEW")}) OR (OLD.type IN (${Indexed}) AND NEW.type NOT IN (${Indexed})) BEGIN ${reindex(layout, "NEW.id", "NEW.session_id")} END`,
  session_search_message_delete: `AFTER DELETE ON session_message WHEN OLD.type IN (${Indexed}) BEGIN ${remove(layout, "OLD.id")} END`,
  session_search_part_insert: `AFTER INSERT ON session_part WHEN NEW.type = 'text' AND ${parentFinished("NEW")} BEGIN ${reindex(layout, "NEW.message_id", "NEW.session_id")} END`,
  session_search_part_update: `AFTER UPDATE OF type, data, ordinal ON session_part WHEN (NEW.type = 'text' OR OLD.type = 'text') AND ${parentFinished("NEW")} BEGIN ${reindex(layout, "NEW.message_id", "NEW.session_id")} END`,
  session_search_part_delete: `AFTER DELETE ON session_part WHEN OLD.type = 'text' AND EXISTS (SELECT 1 FROM session_v2 AS s WHERE s.id = OLD.session_id) AND ${parentFinished("OLD")} BEGIN ${reindex(layout, "OLD.message_id", "OLD.session_id")} END`,
  session_search_session_insert: `AFTER INSERT ON session_v2 WHEN trim(coalesce(NEW.title, '')) <> '' BEGIN ${reindex(layout, "NEW.id", "NEW.id")} END`,
  session_search_session_update: `AFTER UPDATE OF title ON session_v2 WHEN NEW.title IS NOT OLD.title BEGIN ${reindex(layout, "NEW.id", "NEW.id")} END`,
  session_search_session_delete: `AFTER DELETE ON session_v2 BEGIN ${remove(layout, "OLD.id")} END`,
})
const LAYOUTS = {
  compact: {
    session_search: `CREATE VIRTUAL TABLE session_search USING fts5(${Columns}, content='', contentless_delete=1, ${Tokenizer})`,
    session_search_document: "CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL)",
    triggers: {},
  },
  text: {
    session_search: `CREATE VIRTUAL TABLE session_search USING fts5(${Columns}, content='session_search_document', content_rowid='id', ${Tokenizer})`,
    session_search_document: `CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL, ${Columns})`,
    triggers: {
      session_search_document_insert: `AFTER INSERT ON session_search_document BEGIN
        INSERT INTO session_search (rowid, ${Columns}) VALUES (NEW.id, NEW.title, NEW.summary, NEW.user_text, NEW.assistant_text);
      END`,
      session_search_document_delete: `AFTER DELETE ON session_search_document BEGIN
        INSERT INTO session_search (session_search, rowid, ${Columns}) VALUES ('delete', OLD.id, OLD.title, OLD.summary, OLD.user_text, OLD.assistant_text);
      END`,
    },
  },
}
// The source view both layouts read (3 KB of accent folding), by digest of its canonical SQL.
const SOURCE_VIEW = "session_search_source"
const SOURCE_VIEW_SHA256 = "b3b3f87a26a1ef9251be423bc9245c172b94845ea38cf2ed735ec277de578499"

/**
 * Collapses SQLite's own token separators outside quoted literals and identifiers; undefined
 * for SQL with a comment, which could hide a line break. Other Unicode spaces stay: SQLite reads
 * them as identifier characters.
 */
export function canonicalSQL(sql: string) {
  let out = "", quote = ""
  for (let i = 0; i < sql.length; i++) {
    const char = sql[i]!
    if (quote) {
      out += char
      if (char !== quote) continue
      // A doubled quote is an escaped one and keeps the literal open.
      if (quote !== "]" && sql[i + 1] === quote) out += sql[++i]
      else quote = ""
    } else if (" \t\n\f\r".includes(char)) {
      if (!out.endsWith(" ")) out += " "
    } else if ((char === "-" && sql[i + 1] === "-") || (char === "/" && sql[i + 1] === "*")) {
      return undefined
    } else {
      out += char
      if ("'\"`[".includes(char)) quote = char === "[" ? "]" : char
    }
  }
  // Only the separators collapsed above: a Unicode space at either end is part of a name.
  return out.replace(/^ | $/g, "")
}

const triggerSQL = (triggers: Record<string, string>) => Object.entries(triggers).map(([name, body]) => `CREATE TRIGGER ${name} ${body}`)
const canonicalSet = (sqls: string[]) => new Set(sqls.map(sql => canonicalSQL(sql)!))
const LAYOUT_NAMES = Object.keys(LAYOUTS) as Layout[]
const SEARCH_TRIGGERS = Object.fromEntries(LAYOUT_NAMES.map(layout =>
  [layout, canonicalSet(triggerSQL({ ...LAYOUTS[layout].triggers, ...sourceTriggers(layout) }))])) as Record<Layout, Set<string>>
const HEAD_TRIGGERS = canonicalSet(MISSION_HEAD.triggers)
const HEAD_TABLE = "codenomad_mission_head_v1"
const sha256 = (text: string) => createHash("sha256").update(text).digest("hex")
// Names compare case-insensitively, as SQLite resolves them, whatever case_sensitive_like says.
const derived = (column: string) =>
  `(lower(${column}) GLOB 'session_search*' OR lower(${column}) = '${HEAD_TABLE}')`

/** The tables and indexes, implicit ones included, behind the derived names (in any case). */
function derivedSchema(db: DatabaseSync) {
  return db.prepare(`SELECT type, name, tbl_name, sql FROM sqlite_schema WHERE type IN ('table','index') AND ${derived("tbl_name")}`).all()
    .map(({ type, name, tbl_name, sql }) => `${type} ${name} ${tbl_name} ${typeof sql === "string" ? canonicalSQL(sql) ?? "-" : ""}`)
    .sort()
}

// What this SQLite library builds from the audited definitions: FTS5 shadow tables, their keys
// and the document table's implicit index, whose exact DDL depends on the SQLite version.
const references = new Map<string, string[]>()
function reference(db: DatabaseSync, layout: Layout | undefined, head: boolean) {
  const key = `${layout}/${head}`
  const known = references.get(key)
  if (known) return known
  const scratch = new (db.constructor as typeof DatabaseSync)(":memory:")
  try {
    if (layout) scratch.exec(`${LAYOUTS[layout].session_search_document}; ${LAYOUTS[layout].session_search}`)
    if (head) scratch.exec(MISSION_HEAD.objects[HEAD_TABLE])
    const schema = derivedSchema(scratch)
    references.set(key, schema)
    return schema
  } finally { scratch.close() }
}

/**
 * Whether pruning could fire a trigger, write through a replaced or constrained derived table,
 * miss a trigger the search index needs, or cascade a foreign key beyond the audited derived
 * tables. A database without them passes.
 */
export function hasUnknownTrigger(db: DatabaseSync) {
  const index = db.prepare("SELECT sql FROM sqlite_schema WHERE type='table' AND name='session_search'").get()
  const indexSQL = typeof index?.sql === "string" ? canonicalSQL(index.sql) : undefined
  const layout = LAYOUT_NAMES.find(layout => canonicalSQL(LAYOUTS[layout].session_search) === indexSQL)
  if (index && !layout) return true
  // The index's triggers read the source view; it exists exactly when the index does.
  const view = db.prepare("SELECT name, sql FROM sqlite_schema WHERE type='view' AND name COLLATE NOCASE = ?").get(SOURCE_VIEW)
  if (view ? !layout || view.name !== SOURCE_VIEW || typeof view.sql !== "string"
    || sha256(canonicalSQL(view.sql) ?? "") !== SOURCE_VIEW_SHA256 : layout) return true
  // The head's name belongs to its table: any other object under it, in any case, is refused.
  const headObject = db.prepare("SELECT type, name FROM sqlite_schema WHERE lower(name)=? AND type<>'index'").get(HEAD_TABLE)
  if (headObject && (headObject.type !== "table" || headObject.name !== HEAD_TABLE)) return true
  const head = Boolean(headObject)
  const schema = derivedSchema(db), expected = reference(db, layout, head)
  if (schema.length !== expected.length || schema.some((line, i) => line !== expected[i])) return true
  const triggers = db.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger'").all()
    .map(({ sql }) => typeof sql === "string" ? canonicalSQL(sql) : undefined)
  const search = layout ? SEARCH_TRIGGERS[layout] : new Set<string>()
  if (triggers.some(sql => sql === undefined || !(search.has(sql) || HEAD_TRIGGERS.has(sql)))) return true
  // Head triggers write the head table, which must then exist.
  if (!head && triggers.some(sql => HEAD_TRIGGERS.has(sql!))) return true
  // Without one of them, removed text would stay searchable or kept text would drop out.
  if ([...search].some(sql => !triggers.includes(sql))) return true
  // A row pruning or the audited triggers delete (split parts, FTS5 shadow rows included) must
  // not cascade elsewhere; OpenCode declares no foreign key to them.
  return Boolean(db.prepare(`SELECT 1 FROM sqlite_schema AS s, pragma_foreign_key_list(s.name) AS f
    WHERE s.type='table' AND (${derived('f."table"')} OR lower(f."table") = 'session_part') LIMIT 1`).get())
}
