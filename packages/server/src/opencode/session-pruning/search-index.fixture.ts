import { journalHeadSQL } from "../missions/native-journal-head"

// OpenCode's session search index as a real database stores it (triggers verbatim from
// sqlite_schema), with the source view reduced to assistant text, and the Missions journal head.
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
CREATE VIEW session_search_source AS SELECT m.id AS source_id, m.session_id, NULL AS title, NULL AS summary, NULL AS user_text,
  (SELECT group_concat(t, char(10)) FROM (
    SELECT json_extract(p.data, '$.text') AS t FROM session_part AS p WHERE p.message_id = m.id AND p.type = 'text'
    UNION ALL SELECT json_extract(c.value, '$.text') FROM json_each(m.data, '$.content') AS c WHERE json_extract(c.value, '$.type') = 'text')) AS assistant_text
  FROM session_message AS m WHERE m.type = 'assistant' AND json_extract(m.data, '$.time.completed') IS NOT NULL;`

// The Missions journal root as a real database's head triggers spell it.
const missionsRoot = "plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/"

/** Adds the derived index and journal head, with their triggers, to a pruning fixture database. */
export const SEARCH_INDEX_AND_JOURNAL_HEAD = [SEARCH_TABLES, SEARCH_TRIGGERS, ...journalHeadSQL(missionsRoot).schema.map(sql => `${sql};`)].join("\n")
