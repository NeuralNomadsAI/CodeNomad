-- OpenCode's search index and the Missions journal head as `search-index.fixture.ts` of the plugin
-- holds them. Generated, do not edit.
CREATE TABLE session_v2(id TEXT PRIMARY KEY,title TEXT,directory TEXT,project_id TEXT,workspace_id TEXT,
  time_suspended INTEGER,time_compacting INTEGER,revert TEXT,time_created INTEGER,time_updated INTEGER);
CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,type TEXT NOT NULL,call_id TEXT,
  time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(message_id,ordinal));
CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL);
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
) WHERE coalesce(title, summary, user_text, assistant_text) IS NOT NULL;
CREATE TRIGGER session_search_message_delete AFTER DELETE ON session_message WHEN OLD.type IN ('user', 'assistant', 'compaction') BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.id);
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
         WHERE source.source_id = NEW.id AND document.source_id = NEW.id; END;
CREATE TABLE codenomad_mission_head_v1(range TEXT PRIMARY KEY,stamp BLOB NOT NULL,prior BLOB,tail TEXT,schema_cookie INTEGER) WITHOUT ROWID;
CREATE TRIGGER codenomad_mission_head_v1_insert BEFORE INSERT ON kv WHEN substr(NEW.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(NEW.key,127,1)='/' AND instr(substr(NEW.key,128),'/')>0 BEGIN
      INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT substr(NEW.key,1,instr(substr(NEW.key,128),'/')+127),randomblob(24),NULL,NEW.key WHERE NOT EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)
    ON CONFLICT(range) DO UPDATE SET prior=codenomad_mission_head_v1.stamp,stamp=excluded.stamp,tail=excluded.tail;
      INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT substr(NEW.key,1,instr(substr(NEW.key,128),'/')+127),randomblob(24),NULL,NULL WHERE EXISTS(SELECT 1 FROM kv WHERE key=NEW.key)
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL; END;
CREATE TRIGGER codenomad_mission_head_v1_update AFTER UPDATE ON kv WHEN substr(OLD.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(OLD.key,127,1)='/' AND instr(substr(OLD.key,128),'/')>0 OR substr(NEW.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(NEW.key,127,1)='/' AND instr(substr(NEW.key,128),'/')>0 BEGIN
      INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT substr(OLD.key,1,instr(substr(OLD.key,128),'/')+127),randomblob(24),NULL,NULL WHERE substr(OLD.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(OLD.key,127,1)='/' AND instr(substr(OLD.key,128),'/')>0
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL;
      INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT substr(NEW.key,1,instr(substr(NEW.key,128),'/')+127),randomblob(24),NULL,NULL WHERE OLD.key<>NEW.key AND substr(NEW.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(NEW.key,127,1)='/' AND instr(substr(NEW.key,128),'/')>0
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL; END;
CREATE TRIGGER codenomad_mission_head_v1_delete AFTER DELETE ON kv WHEN substr(OLD.key,1,102)='plugin:0063006f00640065006e006f006d00610064002e006d0069007300730069006f006e0073:codenomad-missions/v2/' AND substr(OLD.key,127,1)='/' AND instr(substr(OLD.key,128),'/')>0 BEGIN INSERT INTO codenomad_mission_head_v1(range,stamp,prior,tail)
    SELECT substr(OLD.key,1,instr(substr(OLD.key,128),'/')+127),randomblob(24),NULL,NULL WHERE 1
    ON CONFLICT(range) DO UPDATE SET prior=NULL,stamp=excluded.stamp,tail=NULL; END;
