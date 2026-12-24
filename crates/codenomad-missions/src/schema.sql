CREATE TABLE mission (
  id TEXT PRIMARY KEY,
  project TEXT NOT NULL,
  parent TEXT REFERENCES mission(id),
  title TEXT NOT NULL,
  objective TEXT NOT NULL,
  notes TEXT NOT NULL,
  playbook TEXT NOT NULL,
  profiles TEXT NOT NULL,
  directory TEXT NOT NULL,
  session TEXT,
  status TEXT NOT NULL,
  plan INTEGER NOT NULL DEFAULT 0,
  -- Moves with every visible change, whatever table it touches.
  revision INTEGER NOT NULL DEFAULT 1,
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL
) STRICT;
CREATE INDEX mission_project ON mission(project, created);
CREATE INDEX mission_parent ON mission(parent);

-- A plan revision is the latest version of each step at or before it. A NULL spec retires the step.
CREATE TABLE step (
  mission TEXT NOT NULL REFERENCES mission(id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  plan INTEGER NOT NULL,
  spec TEXT,
  at INTEGER NOT NULL,
  PRIMARY KEY (mission, key, plan)
) STRICT, WITHOUT ROWID;

CREATE TABLE pass (
  id TEXT PRIMARY KEY,
  mission TEXT NOT NULL REFERENCES mission(id) ON DELETE CASCADE,
  number INTEGER NOT NULL,
  trigger_kind TEXT NOT NULL,
  cause TEXT,
  started INTEGER NOT NULL,
  ended INTEGER,
  outcome TEXT,
  summary TEXT,
  -- What the calendar adds to the opening.
  note TEXT,
  -- Does the whole plan again, whatever earlier passes did.
  fresh INTEGER NOT NULL DEFAULT 0,
  paused TEXT,
  paused_at INTEGER,
  resumed INTEGER,
  -- It stopped with another Mission: its conversation still has to be interrupted.
  halt INTEGER NOT NULL DEFAULT 0,
  -- Its conversation holds the instructions of the Mission, to remove once it ended.
  guided INTEGER NOT NULL DEFAULT 0,
  UNIQUE (mission, number),
  UNIQUE (mission, trigger_kind, cause)
) STRICT;
CREATE UNIQUE INDEX pass_open ON pass(mission) WHERE ended IS NULL;

CREATE TABLE attempt (
  id INTEGER PRIMARY KEY,
  pass TEXT NOT NULL REFERENCES pass(id) ON DELETE CASCADE,
  step TEXT NOT NULL,
  number INTEGER NOT NULL,
  plan INTEGER NOT NULL,
  session TEXT,
  effect TEXT,
  state TEXT NOT NULL,
  verdict TEXT,
  summary TEXT,
  evidence TEXT NOT NULL DEFAULT 'null',
  artifact TEXT,
  started INTEGER NOT NULL,
  ended INTEGER,
  UNIQUE (pass, step, number)
) STRICT;
CREATE UNIQUE INDEX attempt_open ON attempt(pass, step) WHERE ended IS NULL;

CREATE TABLE turn (
  message TEXT PRIMARY KEY,
  pass TEXT NOT NULL REFERENCES pass(id) ON DELETE CASCADE,
  session TEXT NOT NULL,
  text TEXT NOT NULL,
  -- Failed turns in a row that it answers.
  failures INTEGER NOT NULL,
  prepared INTEGER NOT NULL,
  sent INTEGER
) STRICT;
CREATE INDEX turn_pass ON turn(pass, prepared);

CREATE TABLE rule (
  id INTEGER PRIMARY KEY,
  mission TEXT NOT NULL REFERENCES mission(id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  position INTEGER NOT NULL,
  spec TEXT NOT NULL,
  -- The next launch. NULL once none remains.
  due INTEGER,
  -- What the conditions showed at the last look.
  seen TEXT NOT NULL,
  ticks INTEGER NOT NULL DEFAULT 0,
  last INTEGER,
  outcome TEXT,
  pass TEXT,
  UNIQUE (mission, key)
) STRICT;
CREATE INDEX rule_due ON rule(due) WHERE due IS NOT NULL;

CREATE TRIGGER mission_changed AFTER UPDATE OF parent, title, objective, notes, playbook, profiles, session, status, plan ON mission
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = NEW.id; END;
CREATE TRIGGER pass_changed AFTER UPDATE OF ended, paused, resumed ON pass
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = NEW.mission; END;
CREATE TRIGGER attempt_opened AFTER INSERT ON attempt
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = (SELECT mission FROM pass WHERE id = NEW.pass); END;
CREATE TRIGGER attempt_changed AFTER UPDATE ON attempt
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = (SELECT mission FROM pass WHERE id = NEW.pass); END;

CREATE TRIGGER rule_added AFTER INSERT ON rule
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = NEW.mission; END;
CREATE TRIGGER rule_changed AFTER UPDATE ON rule
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = NEW.mission; END;
CREATE TRIGGER rule_removed AFTER DELETE ON rule
BEGIN UPDATE mission SET revision = revision + 1 WHERE id = OLD.mission; END;

PRAGMA user_version = 1;
