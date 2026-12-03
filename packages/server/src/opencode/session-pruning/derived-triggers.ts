import type { DatabaseSync } from "node:sqlite"

// Triggers a pruning write may fire, matched verbatim (whitespace aside) against sqlite_schema:
// OpenCode's session search index and the Missions journal head (`missions/native-journal-head.ts`,
// copied because this plugin ships alone; derived-triggers.test.ts checks they still agree).
// Each writes only its own derived tables; any other or changed trigger fails closed.
const root = "'plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/'"
const accepts = (key: string) => `substr(${key},1,102)=${root} AND substr(${key},127,1)='/' AND instr(substr(${key},128),'/')>0`
const range = (key: string) => `substr(${key},1,instr(substr(${key},128),'/')+127)`
const invalidate = (key: string, where: string) => `INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT ${range(key)},randomblob(24),NULL,NULL WHERE ${where}
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL;`
const MISSION_HEAD_TRIGGERS = [
  `CREATE TRIGGER codenomad_mission_head_v1_insert BEFORE INSERT ON kv WHEN ${accepts("NEW.key")} BEGIN
    INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT ${range("NEW.key")},randomblob(24),NULL,NEW.key WHERE NOT EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)
    ON CONFLICT(range) DO UPDATE SET prior=codenomad_mission_head_v1.stamp,stamp=excluded.stamp,tail=excluded.tail;
    ${invalidate("NEW.key", "EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)")} END`,
  `CREATE TRIGGER codenomad_mission_head_v1_update AFTER UPDATE ON kv WHEN ${accepts("OLD.key")} OR ${accepts("NEW.key")} BEGIN
    ${invalidate("OLD.key", accepts("OLD.key"))}
    ${invalidate("NEW.key", `OLD.key<>NEW.key AND ${accepts("NEW.key")}`)} END`,
  `CREATE TRIGGER codenomad_mission_head_v1_delete AFTER DELETE ON kv WHEN ${accepts("OLD.key")} BEGIN ${invalidate("OLD.key", "1")} END`,
]

const refresh = (key: string, session: string) => `DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = ${key});
       DELETE FROM session_search_document WHERE source_id = ${key};
       INSERT INTO session_search_document (source_id, session_id) VALUES (${key}, ${session});
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = ${key} AND document.source_id = ${key}; END`
const drop = (key: string) => `DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = ${key});
       DELETE FROM session_search_document WHERE source_id = ${key}; END`
const searchable = (row: string) => `${row}.type IN ('user', 'assistant', 'compaction')`
const completed = (row: string) => `${searchable(row)} AND (${row}.type <> 'assistant' OR NOT json_valid(${row}.data) OR json_extract(${row}.data, '$.time.completed') IS NOT NULL)`
const completedAssistant = (message: string) => `EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = ${message} AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL)`

const SEARCH_TRIGGERS = [
  `CREATE TRIGGER session_search_message_delete AFTER DELETE ON session_message WHEN ${searchable("OLD")} BEGIN ${drop("OLD.id")}`,
  `CREATE TRIGGER session_search_message_insert AFTER INSERT ON session_message WHEN ${completed("NEW")} BEGIN ${refresh("NEW.id", "NEW.session_id")}`,
  `CREATE TRIGGER session_search_message_update AFTER UPDATE OF type, data ON session_message WHEN (${completed("NEW")}) OR (${searchable("OLD")} AND NEW.type NOT IN ('user', 'assistant', 'compaction')) BEGIN ${refresh("NEW.id", "NEW.session_id")}`,
  `CREATE TRIGGER session_search_part_delete AFTER DELETE ON session_part WHEN OLD.type = 'text' AND EXISTS (SELECT 1 FROM session_v2 AS s WHERE s.id = OLD.session_id) AND ${completedAssistant("OLD.message_id")} BEGIN ${refresh("OLD.message_id", "OLD.session_id")}`,
  `CREATE TRIGGER session_search_part_insert AFTER INSERT ON session_part WHEN NEW.type = 'text' AND ${completedAssistant("NEW.message_id")} BEGIN ${refresh("NEW.message_id", "NEW.session_id")}`,
  `CREATE TRIGGER session_search_part_update AFTER UPDATE OF type, data, ordinal ON session_part WHEN (NEW.type = 'text' OR OLD.type = 'text') AND ${completedAssistant("NEW.message_id")} BEGIN ${refresh("NEW.message_id", "NEW.session_id")}`,
  `CREATE TRIGGER session_search_session_delete AFTER DELETE ON session_v2 BEGIN ${drop("OLD.id")}`,
  `CREATE TRIGGER session_search_session_insert AFTER INSERT ON session_v2 WHEN trim(coalesce(NEW.title, '')) <> '' BEGIN ${refresh("NEW.id", "NEW.id")}`,
  `CREATE TRIGGER session_search_session_update AFTER UPDATE OF title ON session_v2 WHEN NEW.title IS NOT OLD.title BEGIN ${refresh("NEW.id", "NEW.id")}`,
]

const canonical = (sql: string) => sql.replace(/\s+/g, " ").trim()
const AUDITED = new Set([...SEARCH_TRIGGERS, ...MISSION_HEAD_TRIGGERS].map(canonical))
const DERIVED_TABLES = ["session_search", "session_search_document", "codenomad_mission_head_v1"]

/** Whether pruning could fire a trigger, or a foreign-key action, beyond the audited derived tables. */
export function hasUnknownTrigger(db: DatabaseSync) {
  const triggers = db.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger'").all()
  if (triggers.some(({ sql }) => typeof sql !== "string" || !AUDITED.has(canonical(sql)))) return true
  // A row the audited triggers delete must not cascade into another table.
  return Boolean(db.prepare(`SELECT 1 FROM sqlite_schema AS s, pragma_foreign_key_list(s.name) AS f
    WHERE s.type='table' AND f."table" IN (${DERIVED_TABLES.map(() => "?").join(",")}) LIMIT 1`).get(...DERIVED_TABLES))
}
