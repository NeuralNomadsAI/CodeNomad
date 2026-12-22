-- Fifty complete outline ranges. The second range includes a step with two tools.
CREATE TABLE session_v2(id TEXT PRIMARY KEY, directory TEXT, project_id TEXT, workspace_id TEXT, revert TEXT);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT, seq INTEGER NOT NULL, data TEXT, time_updated INTEGER,
  UNIQUE(session_id, seq)
);
INSERT INTO session_v2 VALUES ('ses_replay', '/private', 'project', NULL, NULL);

WITH RECURSIVE rows(seq) AS (
  VALUES (0) UNION ALL SELECT seq + 1 FROM rows WHERE seq < 25599
)
INSERT INTO session_message
SELECT printf('message-%05d', seq), 'ses_replay',
  CASE WHEN seq % 1024 = 511 THEN 'compaction' WHEN seq % 2 = 0 THEN 'user' ELSE 'assistant' END,
  seq,
  json_set(CASE
    WHEN seq = 1001 THEN '{"content":[{"type":"tool","id":"a","name":"read"},{"type":"tool","id":"b","name":"grep"}]}'
    WHEN seq % 1024 = 511 THEN '{"status":"completed","summary":"Summary","reason":"auto"}'
    WHEN seq % 2 = 0 THEN '{"text":"Prompt"}'
    ELSE '{"content":[{"type":"text","text":"Answer"}]}'
  END, '$.time', json_object('created', 2 * seq + 1, 'completed', 2 * seq + 2)),
  2 * seq + 2
FROM rows;
