//! What the user does to a Mission from the application, and what the application reads of it.
use super::{
    AT_WORK, Error, Result, Store, calendar, children, close, profiles, read_mission, set_status,
    tag, workflow,
};
use crate::model::*;
use crate::turn::session_id;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};

pub(super) fn apply(db: &Connection, mission: &str, edit: &Edit, now: i64) -> Result<()> {
    if edit.title.is_none()
        && edit.objective.is_none()
        && edit.notes.is_none()
        && edit.playbook.is_none()
        && edit.profiles.is_none()
    {
        return Ok(());
    }
    db.execute(
        "UPDATE mission SET title = coalesce(?2, title), objective = coalesce(?3, objective),
           notes = coalesce(?4, notes), playbook = coalesce(?5, playbook), profiles = coalesce(?6, profiles),
           updated = ?7
         WHERE id = ?1",
        params![
            mission,
            edit.title,
            edit.objective,
            edit.notes,
            edit.playbook,
            edit.profiles.as_ref().map(serde_json::to_string).transpose()?,
            now
        ],
    )?;
    Ok(())
}

/// A Mission that is no longer in the record.
pub struct Removed {
    pub mission: Mission,
    /// Its conversation was created for it.
    pub made: bool,
    /// Its conversation was working for it.
    pub at_work: bool,
}

impl Store {
    /// Distinct root directories currently stored in `mission`, split into `(same_project, other_projects)`.
    pub fn root_directories(&self, project: &str) -> Result<(Vec<String>, Vec<String>)> {
        if project.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut statement = self.db.prepare(
            "WITH RECURSIVE tree(id, root_dir) AS (
               SELECT id, directory FROM mission WHERE parent IS NULL
               UNION
               SELECT m.id, tree.root_dir FROM mission m JOIN tree ON m.parent = tree.id
             )
             SELECT DISTINCT m.project = ?1, coalesce(tree.root_dir, m.directory)
               FROM mission m
               LEFT JOIN tree ON tree.id = m.id",
        )?;
        let rows = statement.query_map([project], |r| {
            Ok((r.get::<_, i64>(0)? != 0, r.get::<_, String>(1)?))
        })?;
        let (mut same, mut other) = (Vec::new(), Vec::new());
        for row in rows {
            let (is_same, dir) = row?;
            if is_same {
                same.push(dir);
            } else {
                other.push(dir);
            }
        }
        Ok((same, other))
    }

    /// Reattaches Missions whose root directory belongs to the open project to `project` in one transaction,
    /// leaving `revision` and `updated` unchanged so open forms and running passes are undisturbed.
    pub fn reattach_project(
        &mut self,
        project: &str,
        mut belongs: impl FnMut(&str) -> bool,
    ) -> Result<usize> {
        if project.is_empty() {
            return Ok(0);
        }
        let has_other: i64 = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mission WHERE project != ?1)",
            [project],
            |r| r.get(0),
        )?;
        if has_other == 0 {
            return Ok(0);
        }
        let tx = self.write()?;
        let candidates = {
            let mut statement = tx.prepare(
                "WITH RECURSIVE tree(id, root_dir) AS (
                   SELECT id, directory FROM mission WHERE parent IS NULL
                   UNION
                   SELECT m.id, tree.root_dir FROM mission m JOIN tree ON m.parent = tree.id
                 )
                 SELECT m.id, coalesce(tree.root_dir, m.directory)
                   FROM mission m
                   LEFT JOIN tree ON tree.id = m.id
                  WHERE m.project != ?1",
            )?;
            let rows = statement.query_map([project], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut decisions: HashMap<String, bool> = HashMap::new();
        let mut matched = Vec::new();
        for (id, root_dir) in candidates {
            let ok = *decisions
                .entry(root_dir.clone())
                .or_insert_with(|| belongs(&root_dir));
            if ok {
                matched.push(id);
            }
        }
        if matched.is_empty() {
            return Ok(0);
        }
        let mut updated = 0;
        {
            let mut statement =
                tx.prepare("UPDATE mission SET project = ?2 WHERE id = ?1 AND project != ?2")?;
            for id in &matched {
                updated += statement.execute(params![id, project])?;
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    /// The Missions of a project, oldest first.
    pub fn missions(&self, project: &str) -> Result<Vec<Mission>> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM mission WHERE project = ?1 ORDER BY created, id")?;
        let ids = statement
            .query_map([project], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| read_mission(&self.db, id)).collect()
    }

    /// The Missions that changed since the last call, or since the record was opened, with their root and revision.
    pub fn changes(&mut self) -> Result<Vec<(String, String, i64)>> {
        let now = self.revisions()?;
        let before = std::mem::replace(&mut self.told, now.clone());
        let removed = before
            .iter()
            .filter(|(id, _)| !now.contains_key(*id))
            .map(|(id, (root, revision))| (id.clone(), root.clone(), revision + 1));
        let changed = now
            .iter()
            .filter(|(id, state)| before.get(*id) != Some(*state))
            .map(|(id, (root, revision))| (id.clone(), root.clone(), *revision));
        Ok(changed.chain(removed).collect())
    }

    pub(super) fn revisions(&self) -> Result<HashMap<String, (String, i64)>> {
        let mut statement = self.db.prepare(
            "WITH RECURSIVE tree(id, root, revision) AS (
               SELECT id, id, revision FROM mission WHERE parent IS NULL
               UNION ALL SELECT mission.id, tree.root, mission.revision FROM mission JOIN tree ON mission.parent = tree.id)
             SELECT id, root, revision FROM tree",
        )?;
        let rows = statement.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn root(&self, mission: &str) -> Result<String> {
        Ok(self.db.query_row(
            "WITH RECURSIVE up(id, parent) AS (
               SELECT id, parent FROM mission WHERE id = ?1
               UNION SELECT mission.id, mission.parent FROM mission JOIN up ON mission.id = up.parent)
             SELECT id FROM up WHERE parent IS NULL",
            [mission],
            |r| r.get(0),
        )?)
    }

    /// Every pass of a Mission, in order.
    pub fn passes(&self, mission: &str) -> Result<Vec<Pass>> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM pass WHERE mission = ?1 ORDER BY number")?;
        let ids = statement
            .query_map([mission], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|id| super::read_pass(&self.db, id))
            .collect()
    }

    /// How many steps `plan` holds at `revision`.
    pub fn plan_size(&self, mission: &str, revision: i64) -> Result<i64> {
        // With max(), SQLite takes the other columns from the row that holds it.
        let count = "SELECT count(*) FROM (SELECT spec IS NOT NULL AS kept, max(plan) FROM step
            WHERE mission = ?1 AND plan <= ?2 GROUP BY key) WHERE kept";
        Ok(self
            .db
            .query_row(count, params![mission, revision], |r| r.get(0))?)
    }

    /// When each step was added and last changed.
    pub fn step_times(&self, mission: &str) -> Result<HashMap<String, (i64, i64)>> {
        let mut statement = self
            .db
            .prepare("SELECT key, min(at), max(at) FROM step WHERE mission = ?1 GROUP BY key")?;
        let rows = statement.query_map([mission], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sent_turns(&self, pass: &str) -> Result<i64> {
        let count = "SELECT count(*) FROM turn WHERE pass = ?1 AND sent IS NOT NULL";
        Ok(self.db.query_row(count, [pass], |r| r.get(0))?)
    }

    /// The Mission, if it is still the one the caller saw.
    pub fn at_revision(&self, mission: &str, seen: Option<i64>) -> Result<Mission> {
        let mission = read_mission(&self.db, mission)?;
        if seen.is_some_and(|seen| seen != mission.revision) {
            return Err(Error::Stale);
        }
        Ok(mission)
    }

    pub fn edit(
        &mut self,
        mission: &str,
        seen: Option<i64>,
        edit: &Edit,
        now: i64,
    ) -> Result<Mission> {
        let mission = self.at_revision(mission, seen)?;
        let tx = self.write()?;
        apply(&tx, &mission.id, edit, now)?;
        if let Some(choices) = &edit.profile_choices {
            profiles::save_choices(&tx, &mission.id, choices.as_ref())?;
        }
        match edit.sync_coordinator {
            Some(true) => profiles::queue_coordinator_sync(&tx, &mission.id)?,
            Some(false) => profiles::clear_sync(&tx, &mission.id, None)?,
            None => {}
        }
        if let Some(parent) = edit.parent.as_ref().filter(|to| **to != mission.parent) {
            children::unlink(&tx, &mission, now)?;
            tx.execute(
                "UPDATE mission SET parent = ?2 WHERE id = ?1",
                params![mission.id, parent],
            )?;
            children::link(&tx, &read_mission(&tx, &mission.id)?, now)?;
        }
        if let Some(rules) = &edit.calendar {
            calendar::save(&tx, &mission.id, rules, now)?;
        }
        if let Some(unattended) = edit.unattended {
            workflow::set_unattended(&tx, &mission.id, unattended, now)?;
        }
        match edit.suspended {
            // Emptying a suspended calendar leaves it suspended, until the user stops or launches the Mission.
            Some(true)
                if mission.status == Status::Paused
                    && edit.calendar.as_ref().is_some_and(Vec::is_empty) =>
            {
                set_status(&tx, &mission.id, Status::Paused, now)?;
            }
            Some(suspended) => calendar::hold(&tx, &mission.id, suspended, now)?,
            None => {}
        }
        let edited = read_mission(&tx, &mission.id)?;
        tx.commit()?;
        Ok(edited)
    }

    /// Stops a Mission for good, whether a pass is open or not.
    pub fn stop(&mut self, mission: &str, now: i64) -> Result<Mission> {
        self.stop_and_halt(mission, false, now)
    }

    /// Stops a Mission for good and, when `halt` is set on an open pass at work, marks its conversation to be
    /// interrupted.
    pub fn stop_and_halt(&mut self, mission: &str, halt: bool, now: i64) -> Result<Mission> {
        let tx = self.write()?;
        let open = "SELECT id FROM pass WHERE mission = ?1 AND ended IS NULL";
        let open: Option<String> = tx.query_row(open, [mission], |r| r.get(0)).optional()?;
        match open {
            Some(pass) => {
                close(&tx, &pass, PassOutcome::Stopped, "", Status::Stopped, now)?;
                if halt {
                    let mark = format!("UPDATE pass SET halt = {AT_WORK} WHERE id = ?1");
                    tx.execute(&mark, [&pass])?;
                }
            }
            None => set_status(&tx, mission, Status::Stopped, now)?,
        }
        let stopped = read_mission(&tx, mission)?;
        tx.commit()?;
        Ok(stopped)
    }

    /// The coordinator conversation was deleted. The pass fails, and the next one gets a new conversation.
    pub fn lose_session(&mut self, pass: &str, now: i64) -> Result<()> {
        let lost = "The conversation of this Mission was deleted.";
        let closed = self.close_pass(pass, PassOutcome::Failed, lost, Status::Failed, now)?;
        self.db.execute(
            "UPDATE mission SET session = NULL WHERE id = ?1",
            [&closed.mission],
        )?;
        profiles::clear_sync(&self.db, &closed.mission, None)?;
        Ok(())
    }

    /// Removes a Mission and its sub-Missions. Returns them, the deepest first.
    pub fn remove(&mut self, mission: &str, now: i64) -> Result<Vec<Removed>> {
        let mut made = HashSet::new();
        let mut at_work = HashSet::new();
        for run in self.tree_passes(mission)? {
            if self.at_work(&run.id)? {
                at_work.insert(run.mission);
            }
        }
        let tx = self.write()?;
        let root = read_mission(&tx, mission)?;
        let tree = {
            let mut statement = tx.prepare(
                "WITH RECURSIVE down(id, depth) AS (
                   SELECT ?1, 0 UNION ALL SELECT mission.id, depth + 1 FROM mission JOIN down ON mission.parent = down.id)
                 SELECT id FROM down ORDER BY depth DESC",
            )?;
            statement
                .query_map([mission], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut removed = Vec::new();
        for id in &tree {
            removed.push(read_mission(&tx, id)?);
            let mut passes = tx.prepare("SELECT id FROM pass WHERE mission = ?1")?;
            for pass in passes.query_map([id], |r| r.get::<_, String>(0))? {
                made.insert(session_id(&pass?));
            }
        }
        let open = "SELECT id FROM pass WHERE mission = ?1 AND ended IS NULL";
        let open: Option<String> = tx.query_row(open, [mission], |r| r.get(0)).optional()?;
        if let Some(pass) = open {
            close(&tx, &pass, PassOutcome::Stopped, "", Status::Stopped, now)?;
        }
        children::unlink(&tx, &root, now)?;
        for id in tree {
            tx.execute("DELETE FROM mission WHERE id = ?1", [id])?;
        }
        let mark = |mission: Mission| Removed {
            made: mission.session.as_ref().is_some_and(|id| made.contains(id)),
            at_work: at_work.contains(&mission.id),
            mission,
        };
        let removed = removed.into_iter().map(mark).collect();
        tx.commit()?;
        Ok(removed)
    }

    /// The open passes of a Mission and of its sub-Missions.
    fn tree_passes(&self, mission: &str) -> Result<Vec<Pass>> {
        let mut statement = self.db.prepare(
            "WITH RECURSIVE down(id) AS (
               SELECT ?1 UNION SELECT mission.id FROM mission JOIN down ON mission.parent = down.id)
             SELECT pass.id FROM pass JOIN down ON pass.mission = down.id WHERE pass.ended IS NULL",
        )?;
        let ids = statement
            .query_map([mission], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|id| super::read_pass(&self.db, id))
            .collect()
    }

    /// A Mission that still uses this conversation.
    pub fn drives(&self, session: &str) -> Result<Option<String>> {
        let find =
            "SELECT id FROM mission WHERE session = ?1 AND status NOT IN (?2, ?3, ?4) LIMIT 1";
        let ended = [Status::Completed, Status::Failed, Status::Stopped].map(|status| tag(&status));
        let [completed, failed, stopped] = ended;
        Ok(self
            .db
            .query_row(find, params![session, completed?, failed?, stopped?], |r| {
                r.get(0)
            })
            .optional()?)
    }
}
