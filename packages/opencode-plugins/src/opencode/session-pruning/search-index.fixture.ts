// OpenCode's session search index as a real database stores it (verbatim from sqlite_schema),
// and the legacy Missions journal head fixture table for SQLite trigger coexistence tests.
function legacyJournalHeadDDL(root: string): string[] {
  const table = "codenomad_mission_head_v1"
  const projectSeparator = root.length + 24 + 1
  const missionSeparator = (key: string) => `instr(substr(${key},${projectSeparator + 1}),'/')`
  const range = (key: string) => `substr(${key},1,${missionSeparator(key)}+${projectSeparator})`
  const accepts = (key: string) => `substr(${key},1,${root.length})='${root}' AND substr(${key},${projectSeparator},1)='/' AND ${missionSeparator(key)}>0`
  const track = (key: string, where = "") => `INSERT INTO ${table}(range,stamp,prior,tail)
    SELECT ${range(key)},randomblob(24),NULL,${key} ${where ? `WHERE ${where}` : ""}
    ON CONFLICT(range) DO UPDATE SET prior=${table}.stamp,stamp=excluded.stamp,tail=excluded.tail;`
  const invalidate = (key: string, where = "") => `INSERT INTO ${table}(range,stamp,prior,tail)
    SELECT ${range(key)},randomblob(24),NULL,NULL WHERE ${where || "1"}
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL;`
  return [
    `CREATE TABLE ${table}(range TEXT PRIMARY KEY,stamp BLOB NOT NULL,prior BLOB,tail TEXT,schema_cookie INTEGER) WITHOUT ROWID`,
    `CREATE TRIGGER ${table}_insert BEFORE INSERT ON kv WHEN ${accepts("NEW.key")} BEGIN
      ${track("NEW.key", "NOT EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)")}
      ${invalidate("NEW.key", "EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)")} END`,
    `CREATE TRIGGER ${table}_update AFTER UPDATE ON kv WHEN ${accepts("OLD.key")} OR ${accepts("NEW.key")} BEGIN
      ${invalidate("OLD.key", accepts("OLD.key"))}
      ${invalidate("NEW.key", `OLD.key<>NEW.key AND ${accepts("NEW.key")}`)} END`,
    `CREATE TRIGGER ${table}_delete AFTER DELETE ON kv WHEN ${accepts("OLD.key")} BEGIN ${invalidate("OLD.key")} END`,
  ]
}
const SEARCH_TRIGGERS = `CREATE TRIGGER session_search_message_delete AFTER DELETE ON session_message WHEN OLD.type IN ('user', 'assistant', 'compaction') BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.id);
       DELETE FROM session_search_document WHERE source_id = OLD.id; END;
CREATE TRIGGER session_search_message_insert AFTER INSERT ON session_message WHEN NEW.type IN ('user', 'assistant', 'compaction') AND (NEW.type <> 'assistant' OR NOT json_valid(NEW.data) OR json_extract(NEW.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.id);
       DELETE FROM session_search_document WHERE source_id = NEW.id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.id, NEW.session_id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.id AND document.source_id = NEW.id; END;
CREATE TRIGGER session_search_message_update AFTER UPDATE OF type, data ON session_message WHEN (NEW.type IN ('user', 'assistant', 'compaction') AND (NEW.type <> 'assistant' OR NOT json_valid(NEW.data) OR json_extract(NEW.data, '$.time.completed') IS NOT NULL)) OR (OLD.type IN ('user', 'assistant', 'compaction') AND NEW.type NOT IN ('user', 'assistant', 'compaction')) BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.id);
       DELETE FROM session_search_document WHERE source_id = NEW.id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.id, NEW.session_id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.id AND document.source_id = NEW.id; END;
CREATE TRIGGER session_search_part_delete AFTER DELETE ON session_part WHEN OLD.type = 'text' AND EXISTS (SELECT 1 FROM session_v2 AS s WHERE s.id = OLD.session_id) AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = OLD.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.message_id);
       DELETE FROM session_search_document WHERE source_id = OLD.message_id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (OLD.message_id, OLD.session_id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = OLD.message_id AND document.source_id = OLD.message_id; END;
CREATE TRIGGER session_search_part_insert AFTER INSERT ON session_part WHEN NEW.type = 'text' AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = NEW.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.message_id);
       DELETE FROM session_search_document WHERE source_id = NEW.message_id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.message_id, NEW.session_id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.message_id AND document.source_id = NEW.message_id; END;
CREATE TRIGGER session_search_part_update AFTER UPDATE OF type, data, ordinal ON session_part WHEN (NEW.type = 'text' OR OLD.type = 'text') AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = NEW.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.message_id);
       DELETE FROM session_search_document WHERE source_id = NEW.message_id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.message_id, NEW.session_id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.message_id AND document.source_id = NEW.message_id; END;
CREATE TRIGGER session_search_session_delete AFTER DELETE ON session_v2 BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.id);
       DELETE FROM session_search_document WHERE source_id = OLD.id; END;
CREATE TRIGGER session_search_session_insert AFTER INSERT ON session_v2 WHEN trim(coalesce(NEW.title, '')) <> '' BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.id);
       DELETE FROM session_search_document WHERE source_id = NEW.id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.id, NEW.id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.id AND document.source_id = NEW.id; END;
CREATE TRIGGER session_search_session_update AFTER UPDATE OF title ON session_v2 WHEN NEW.title IS NOT OLD.title BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = NEW.id);
       DELETE FROM session_search_document WHERE source_id = NEW.id;
       INSERT INTO session_search_document (source_id, session_id) VALUES (NEW.id, NEW.id);
       INSERT INTO session_search (rowid, title, summary, user_text, assistant_text)
         SELECT document.id, source.title, source.summary, source.user_text, source.assistant_text
         FROM session_search_source AS source, session_search_document AS document
         WHERE source.source_id = NEW.id AND document.source_id = NEW.id; END;`

const SEARCH_TABLES = `CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL);
CREATE VIRTUAL TABLE session_search USING fts5(title, summary, user_text, assistant_text, content='', contentless_delete=1, tokenize='porter unicode61 remove_diacritics 2');
CREATE VIEW session_search_source AS
SELECT source_id, session_id, replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(title, 'đ', 'd'), 'Đ', 'D'), 'ð', 'd'), 'Ð', 'D'), 'ł', 'l'), 'Ł', 'L'), 'ø', 'o'), 'Ø', 'O'), 'ħ', 'h'), 'Ħ', 'H'), 'ı', 'i'), 'ŋ', 'n'), 'Ŋ', 'N'), 'ß', 'ss'), 'æ', 'ae'), 'Æ', 'AE'), 'œ', 'oe'), 'Œ', 'OE'), 'þ', 'th'), 'Þ', 'TH') AS title, replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(summary, 'đ', 'd'), 'Đ', 'D'), 'ð', 'd'), 'Ð', 'D'), 'ł', 'l'), 'Ł', 'L'), 'ø', 'o'), 'Ø', 'O'), 'ħ', 'h'), 'Ħ', 'H'), 'ı', 'i'), 'ŋ', 'n'), 'Ŋ', 'N'), 'ß', 'ss'), 'æ', 'ae'), 'Æ', 'AE'), 'œ', 'oe'), 'Œ', 'OE'), 'þ', 'th'), 'Þ', 'TH') AS summary, replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(user_text, 'đ', 'd'), 'Đ', 'D'), 'ð', 'd'), 'Ð', 'D'), 'ł', 'l'), 'Ł', 'L'), 'ø', 'o'), 'Ø', 'O'), 'ħ', 'h'), 'Ħ', 'H'), 'ı', 'i'), 'ŋ', 'n'), 'Ŋ', 'N'), 'ß', 'ss'), 'æ', 'ae'), 'Æ', 'AE'), 'œ', 'oe'), 'Œ', 'OE'), 'þ', 'th'), 'Þ', 'TH') AS user_text, replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(replace(assistant_text, 'đ', 'd'), 'Đ', 'D'), 'ð', 'd'), 'Ð', 'D'), 'ł', 'l'), 'Ł', 'L'), 'ø', 'o'), 'Ø', 'O'), 'ħ', 'h'), 'Ħ', 'H'), 'ı', 'i'), 'ŋ', 'n'), 'Ŋ', 'N'), 'ß', 'ss'), 'æ', 'ae'), 'Æ', 'AE'), 'œ', 'oe'), 'Œ', 'OE'), 'þ', 'th'), 'Þ', 'TH') AS assistant_text FROM (
  SELECT id AS source_id, id AS session_id, substr(title, 1, 65536) AS title, NULL AS summary, NULL AS user_text, NULL AS assistant_text
  FROM session_v2 WHERE trim(coalesce(title, '')) <> ''
  UNION ALL
  SELECT m.id, m.session_id, NULL,
    CASE WHEN m.type = 'compaction' AND json_extract(m.data, '$.status') = 'completed'
      THEN nullif(substr(json_extract(m.data, '$.summary'), 1, 65536), '') END,
    CASE WHEN m.type = 'user' THEN nullif(substr(json_extract(m.data, '$.text'), 1, 65536), '') END,
    CASE WHEN m.type = 'assistant' AND json_extract(m.data, '$.time.completed') IS NOT NULL THEN substr((
      SELECT group_concat(t, char(10) || char(10)) FROM (
        SELECT 0 AS o, p.ordinal AS k, substr(json_extract(p.data, '$.text'), 1, 65536) AS t
        FROM session_part AS p WHERE p.message_id = m.id AND p.type = 'text' AND json_valid(p.data)
        UNION ALL
        SELECT 1, c.key, substr(json_extract(m.data, c.fullkey || '.text'), 1, 65536)
        FROM json_each(m.data, '$.content') AS c WHERE json_extract(m.data, c.fullkey || '.type') = 'text'
        ORDER BY 1, 2
      ) WHERE trim(t) <> ''
    ), 1, 65536) END
  FROM session_message AS m
  WHERE m.type IN ('user', 'assistant', 'compaction') AND json_valid(m.data) AND json_type(m.data) = 'object'
) WHERE coalesce(title, summary, user_text, assistant_text) IS NOT NULL;`

// The Missions journal root as a real database's head triggers spell it.
const missionsRoot = "plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/"

// OpenCode's "text" layout for SQLite without contentless_delete, as upstream search-index.ts
// generates it (same source view).
const TEXT_LAYOUT = [
  "CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL, title, summary, user_text, assistant_text)",
  "CREATE VIRTUAL TABLE session_search USING fts5(title, summary, user_text, assistant_text, content='session_search_document', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2')",
  "CREATE TRIGGER session_search_document_insert AFTER INSERT ON session_search_document BEGIN\n        INSERT INTO session_search (rowid, title, summary, user_text, assistant_text) VALUES (NEW.id, NEW.title, NEW.summary, NEW.user_text, NEW.assistant_text);\n      END",
  "CREATE TRIGGER session_search_document_delete AFTER DELETE ON session_search_document BEGIN\n        INSERT INTO session_search (session_search, rowid, title, summary, user_text, assistant_text) VALUES ('delete', OLD.id, OLD.title, OLD.summary, OLD.user_text, OLD.assistant_text);\n      END",
  "CREATE TRIGGER session_search_message_insert AFTER INSERT ON session_message WHEN NEW.type IN ('user', 'assistant', 'compaction') AND (NEW.type <> 'assistant' OR NOT json_valid(NEW.data) OR json_extract(NEW.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search_document WHERE source_id = NEW.id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.id; END",
  "CREATE TRIGGER session_search_message_update AFTER UPDATE OF type, data ON session_message WHEN (NEW.type IN ('user', 'assistant', 'compaction') AND (NEW.type <> 'assistant' OR NOT json_valid(NEW.data) OR json_extract(NEW.data, '$.time.completed') IS NOT NULL)) OR (OLD.type IN ('user', 'assistant', 'compaction') AND NEW.type NOT IN ('user', 'assistant', 'compaction')) BEGIN DELETE FROM session_search_document WHERE source_id = NEW.id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.id; END",
  "CREATE TRIGGER session_search_message_delete AFTER DELETE ON session_message WHEN OLD.type IN ('user', 'assistant', 'compaction') BEGIN DELETE FROM session_search_document WHERE source_id = OLD.id; END",
  "CREATE TRIGGER session_search_part_insert AFTER INSERT ON session_part WHEN NEW.type = 'text' AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = NEW.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search_document WHERE source_id = NEW.message_id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.message_id; END",
  "CREATE TRIGGER session_search_part_update AFTER UPDATE OF type, data, ordinal ON session_part WHEN (NEW.type = 'text' OR OLD.type = 'text') AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = NEW.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search_document WHERE source_id = NEW.message_id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.message_id; END",
  "CREATE TRIGGER session_search_part_delete AFTER DELETE ON session_part WHEN OLD.type = 'text' AND EXISTS (SELECT 1 FROM session_v2 AS s WHERE s.id = OLD.session_id) AND EXISTS (SELECT 1 FROM session_message AS m WHERE m.id = OLD.message_id AND m.type = 'assistant' AND json_valid(m.data) AND json_extract(m.data, '$.time.completed') IS NOT NULL) BEGIN DELETE FROM session_search_document WHERE source_id = OLD.message_id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = OLD.message_id; END",
  "CREATE TRIGGER session_search_session_insert AFTER INSERT ON session_v2 WHEN trim(coalesce(NEW.title, '')) <> '' BEGIN DELETE FROM session_search_document WHERE source_id = NEW.id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.id; END",
  "CREATE TRIGGER session_search_session_update AFTER UPDATE OF title ON session_v2 WHEN NEW.title IS NOT OLD.title BEGIN DELETE FROM session_search_document WHERE source_id = NEW.id;\n       INSERT INTO session_search_document (source_id, session_id, title, summary, user_text, assistant_text)\n         SELECT source_id, session_id, title, summary, user_text, assistant_text FROM session_search_source WHERE source_id = NEW.id; END",
  "CREATE TRIGGER session_search_session_delete AFTER DELETE ON session_v2 BEGIN DELETE FROM session_search_document WHERE source_id = OLD.id; END"
].map(sql => `${sql};`).join("\n")
const SOURCE_VIEW = SEARCH_TABLES.slice(SEARCH_TABLES.indexOf("CREATE VIEW"))
const head = legacyJournalHeadDDL(missionsRoot).map(sql => `${sql};`)

/** The derived index in either OpenCode layout, with the journal head, for a pruning fixture. */
export const searchIndexAndJournalHead = (layout: "compact" | "text") =>
  (layout === "compact" ? [SEARCH_TABLES, SEARCH_TRIGGERS, ...head] : [TEXT_LAYOUT, SOURCE_VIEW, ...head]).join("\n")
