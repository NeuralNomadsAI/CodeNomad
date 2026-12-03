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
  return out.trim()
}

const canonicalSet = (sqls: string[]) => new Set(sqls.map(sql => canonicalSQL(sql)!))
const triggerSQL = (triggers: Record<string, string>) => Object.entries(triggers).map(([name, body]) => `CREATE TRIGGER ${name} ${body}`)
const AUDIT = Object.fromEntries((Object.keys(LAYOUTS) as Layout[]).map(layout => {
  const { triggers, ...tables } = LAYOUTS[layout]
  return [layout, {
    objects: new Map(Object.entries({ ...tables, ...MISSION_HEAD.objects }).map(([name, sql]) => [name, canonicalSQL(sql)!])),
    triggers: canonicalSet([...triggerSQL({ ...triggers, ...sourceTriggers(layout) }), ...MISSION_HEAD.triggers]),
  }]
})) as Record<Layout, { objects: Map<string, string>; triggers: Set<string> }>
const NO_INDEX = {
  objects: new Map(Object.entries(MISSION_HEAD.objects).map(([name, sql]) => [name, canonicalSQL(sql)!])),
  triggers: canonicalSet(MISSION_HEAD.triggers),
}
const DERIVED_NAMES = ["session_search", "session_search_document", SOURCE_VIEW, ...Object.keys(MISSION_HEAD.objects)]
const sha256 = (text: string) => createHash("sha256").update(text).digest("hex")

/**
 * Whether pruning could fire a trigger, write through a replaced derived object, hit an added
 * index or cascade a foreign key beyond the audited derived tables. A database without them passes.
 */
export function hasUnknownTrigger(db: DatabaseSync) {
  // SQLite resolves names without regard to case.
  const objects = db.prepare(`SELECT name, sql FROM sqlite_schema WHERE type IN ('table','view')
    AND name COLLATE NOCASE IN (${DERIVED_NAMES.map(() => "?").join(",")})`).all(...DERIVED_NAMES)
    .map(({ name, sql }) => ({ name: String(name), sql: typeof sql === "string" ? canonicalSQL(sql) : undefined }))
  const index = objects.find(object => object.name === "session_search")
  const layout = index && (Object.keys(LAYOUTS) as Layout[]).find(layout => AUDIT[layout].objects.get("session_search") === index.sql)
  if (index && !layout) return true
  const audit = layout ? AUDIT[layout] : NO_INDEX
  if (objects.some(({ name, sql }) => sql === undefined || (name === SOURCE_VIEW
    ? !layout || sha256(sql) !== SOURCE_VIEW_SHA256
    : audit.objects.get(name) !== sql))) return true
  const triggers = db.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger'").all()
  if (triggers.some(({ sql }) => typeof sql !== "string" || !audit.triggers.has(canonicalSQL(sql) ?? ""))) return true
  // FTS5 and the head table keep their own rows: an added index could make them replace or refuse
  // another document's row, and a foreign key could cascade a removal into another table.
  const derived = (column: string) =>
    `(${column} LIKE 'session\\_search%' ESCAPE '\\' OR ${column} LIKE 'codenomad\\_mission\\_head\\_v1' ESCAPE '\\')`
  return Boolean(db.prepare(`SELECT 1 FROM sqlite_schema WHERE type='index' AND sql IS NOT NULL AND ${derived("tbl_name")}
    UNION ALL SELECT 1 FROM sqlite_schema AS s, pragma_foreign_key_list(s.name) AS f
      WHERE s.type='table' AND ${derived('f."table"')} LIMIT 1`).get())
}
