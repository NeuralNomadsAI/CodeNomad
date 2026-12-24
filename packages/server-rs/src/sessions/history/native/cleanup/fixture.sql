CREATE TABLE session_v2(
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT, directory TEXT NOT NULL, revert TEXT,
  fork_session_id TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL
);
CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
CREATE TABLE session_part(
  message_id TEXT NOT NULL, session_id TEXT NOT NULL, ordinal INTEGER NOT NULL, type TEXT NOT NULL, call_id TEXT,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY(message_id, ordinal)
);
CREATE TABLE instruction_state(session_id TEXT PRIMARY KEY, epoch_start INTEGER);
CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB);
CREATE TABLE blob_ref(session_id TEXT, message_id TEXT, hash TEXT);

INSERT INTO session_v2 VALUES('s','p',NULL,'/repo',NULL,NULL,1,1),('t','p',NULL,'/repo',NULL,NULL,1,1);

-- One answer with the shapes a revision can get wrong: key order, number spelling, names from before 2.1,
-- a surrogate cut in half, a stored image and a missing one.
INSERT INTO session_message VALUES('answer','s','assistant',1,1,1,'{"time":{"created":1,"completed":2},"content":[{"type":"text","text":"é \ud83d\ude00 </script> \u2028 \u0001"},{"type":"reasoning","text":"thinking","state":{"b":1e21,"10":1.0,"2":-0.0,"a":1.5e-7,"é":true,"\ue000":null,"\ud83d\ude00":0.000001}},{"type":"reasoning","text":"both","state":{"old":1},"native":{"new":2}},{"type":"tool","id":"t1","name":"read","providerState":{"x":1,"z":0},"providerResultState":{"y":2,"x":3},"state":{"status":"completed","input":{"path":"a"},"content":[{"type":"text","text":"cut \ud83d"}]}},{"type":"tool","id":"t2","name":"shot","state":{"status":"error","input":{},"content":[{"type":"file","mime":"image/png","name":"a.png","uri":"media:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},{"type":"file","mime":"image/png","uri":"media:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]}}]}');
INSERT INTO blob VALUES('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', x'89504e470d0a1a0a00ff');
INSERT INTO blob_ref VALUES('s','answer','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa');

-- Split storage: parts first, then the inline tail.
INSERT INTO session_message VALUES('split','s','assistant',2,3,3,'{"time":{"created":3,"completed":4},"content":[{"type":"text","text":"tail"}]}');
INSERT INTO session_part VALUES
  ('split','s',0,'reasoning',NULL,3,3,'{"type":"reasoning","text":"first","state":{"k":1}}'),
  ('split','s',1,'tool','c1',3,3,'{"type":"tool","id":"c1","name":"bash","state":{"status":"completed","input":{},"content":[]}}');

INSERT INTO session_message VALUES('running','s','assistant',3,5,5,'{"time":{"created":5,"completed":6},"content":[{"type":"tool","id":"r","name":"bash","state":{"status":"running","input":{}}}]}');
INSERT INTO session_message VALUES('prompt','s','user',4,7,7,'{"time":{"created":7},"text":"hi"}');

-- A history long enough to trim, with what a trim keeps wherever it is.
INSERT INTO instruction_state VALUES('t',30);
INSERT INTO session_message VALUES
  ('shell','t','shell',0,1,1,'{"status":"running","time":{"created":1}}'),
  ('obsolete','t','system',10,1,1,'{"metadata":{"notice":"instructions"}}'),
  ('old','t','user',20,1,1,'{}'),
  ('rules','t','system',30,1,1,'{"metadata":{"notice":"instructions"},"text":"new rules"}'),
  ('ordinary','t','system',40,1,1,'{"text":"ordinary"}'),
  ('a','t','user',50,1,1,'{}'),
  ('reply','t','assistant',60,1,1,'{"content":[]}'),
  ('b','t','user',70,1,1,'{}'),
  ('summary','t','compaction',200,1,1,'{"status":"completed","metadata":{"keepID":"reply"}}');
INSERT INTO session_part VALUES('reply','t',0,'text',NULL,1,1,'{"type":"text","text":"part"}');
WITH RECURSIVE body(seq) AS (SELECT 80 UNION ALL SELECT seq+10 FROM body WHERE seq<150)
INSERT INTO session_message SELECT 'body'||seq,'t','assistant',seq,1,1,json_object('text',printf('%*s',8388608,'')) FROM body;
