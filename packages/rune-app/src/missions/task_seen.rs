use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

const MAX_SEEN: usize = 680;
const MAX_MISSIONS: usize = 128;
const MAX_MISSION_ID_UNITS: usize = 240;
const MAX_LEGACY: usize = 256;
const MAX_TIMESTAMP: u64 = (1 << 53) - 1;
const MAX_PROJECTS: usize = 128;
pub(crate) const STORE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) type SeenProjects = BTreeMap<String, TaskSeen>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskSeen {
    pub(super) through: Option<u64>,
    marks: Arc<Marks>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Marks {
    missions: BTreeMap<String, Arc<MissionSeen>>,
    watermarks: Vec<(String, u64)>,
    // Legacy hashes cannot be assigned to exact Mission IDs without their source tasks.
    legacy_versions: Vec<u64>,
    legacy_watermarks: BTreeMap<u64, u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MissionSeen {
    order: u64,
    versions: Vec<u64>,
}

#[derive(Clone)]
pub(crate) enum Acknowledgement {
    Seed(f64),
    Task {
        mission: String,
        task: String,
        at: u64,
    },
    Through {
        mission: String,
        at: u64,
    },
}

pub(crate) struct SeenWrite {
    pub key: String,
    pub legacy_key: Option<String>,
    pub baseline: u64,
    pub changes: Vec<Acknowledgement>,
}

impl SeenWrite {
    pub(crate) fn apply(&self, projects: &mut SeenProjects) {
        let mut seen = read_project(projects, &self.key, self.legacy_key.as_deref());
        if let Some(legacy) = &self.legacy_key
            && legacy != &self.key
        {
            projects.remove(legacy);
        }
        seen.through.get_or_insert(self.baseline);
        for ack in &self.changes {
            seen.apply(ack);
        }
        store_project(projects, self.key.clone(), seen);
    }
}

#[derive(Default)]
pub(crate) struct PendingSeen(std::collections::VecDeque<SeenWrite>);

impl PendingSeen {
    pub(crate) fn retain(&mut self, write: SeenWrite) {
        if self.0.len() == MAX_SEEN {
            self.0.pop_front();
        }
        self.0.push_back(write);
    }

    pub(crate) fn apply(&self, projects: &mut SeenProjects) {
        for write in &self.0 {
            write.apply(projects);
        }
    }
}

impl TaskSeen {
    pub(crate) fn baseline(&self) -> Option<u64> {
        self.through
    }

    pub(super) fn restore_baseline(&mut self, loaded: &Self) {
        // A live panel can outlast the project's slot in the profile.
        self.through = self.through.or(loaded.through);
    }

    pub(crate) fn apply(&mut self, acknowledgement: &Acknowledgement) -> bool {
        match acknowledgement {
            Acknowledgement::Seed(at) => self.seed(*at),
            Acknowledgement::Task { mission, task, at } => self.acknowledge(mission, task, *at),
            Acknowledgement::Through { mission, at } => self.acknowledge_through(mission, *at),
        }
    }

    fn encode(&self) -> Value {
        let missions: serde_json::Map<_, _> = self
            .marks
            .missions
            .iter()
            .map(|(id, mark)| (id.clone(), json!([mark.order, mark.versions])))
            .collect();
        let watermarks: Vec<_> = self.marks.legacy_watermarks.iter().collect();
        json!({
            "through": self.through,
            "missions": missions,
            "missionWatermarks": self.marks.watermarks,
            "versions": self.marks.legacy_versions,
            "watermarks": watermarks,
        })
    }

    fn decode(value: &Value) -> Option<Self> {
        let through = timestamp(value.get("through")?)?;
        let legacy_versions = decode_versions(value.get("versions")?, MAX_LEGACY)?;
        let mut marks = Marks {
            legacy_versions,
            ..Marks::default()
        };
        if let Some(value) = value.get("watermarks") {
            let rows = value.as_array()?.iter();
            if rows.len() > MAX_LEGACY {
                return None;
            }
            for row in rows {
                let [key, at] = row.as_array()?.as_slice() else {
                    return None;
                };
                marks
                    .legacy_watermarks
                    .insert(timestamp(key)?, timestamp(at)?);
            }
        }
        if let Some(value) = value.get("missionWatermarks") {
            let rows = value.as_array()?;
            if rows.len() > MAX_MISSIONS {
                return None;
            }
            for row in rows {
                let [id, at] = row.as_array()?.as_slice() else {
                    return None;
                };
                let id = id.as_str().filter(|id| valid_mission_id(id))?;
                marks.watermarks.push((id.into(), timestamp(at)?));
            }
        }
        if let Some(value) = value.get("missions") {
            let rows = value.as_object()?;
            if rows.len() > MAX_MISSIONS {
                return None;
            }
            for (id, row) in rows {
                if !valid_mission_id(id) {
                    return None;
                }
                let [order, versions] = row.as_array()?.as_slice() else {
                    return None;
                };
                let mark = MissionSeen {
                    order: order.as_u64()?,
                    versions: decode_versions(versions, MAX_SEEN)?,
                };
                marks.missions.insert(id.clone(), Arc::new(mark));
            }
        }
        Some(Self {
            through: Some(through),
            marks: Arc::new(marks),
        })
    }

    pub(super) fn seed(&mut self, through: f64) -> bool {
        if self.through.is_none()
            && through.fract() == 0.0
            && (0.0..=MAX_TIMESTAMP as f64).contains(&through)
        {
            self.through = Some(through as u64);
            return true;
        }
        false
    }

    pub(super) fn seen(&self, mission: &str, task: &str, at: f64) -> bool {
        if self
            .through(mission)
            .is_none_or(|through| at <= through as f64)
        {
            return true;
        }
        if at.fract() != 0.0 {
            return false;
        }
        let version = version(mission, task, at as u64);
        self.marks
            .missions
            .get(mission)
            .is_some_and(|mark| mark.versions.contains(&version))
            || self.marks.legacy_versions.contains(&version)
    }

    fn acknowledge(&mut self, mission: &str, task: &str, at: u64) -> bool {
        if at > MAX_TIMESTAMP || !valid_mission_id(mission) || self.seen(mission, task, at as f64) {
            return false;
        }
        let mark = self.mission_for_ack(mission);
        if mark.versions.len() == MAX_SEEN {
            mark.versions.remove(0);
        }
        mark.versions.push(version(mission, task, at));
        true
    }

    pub(super) fn through(&self, mission: &str) -> Option<u64> {
        let baseline = self.through?;
        let legacy = &self.marks.legacy_watermarks;
        let legacy = if legacy.is_empty() {
            None
        } else {
            legacy.get(&version(mission, "", 0)).copied()
        };
        let local = self
            .marks
            .watermarks
            .iter()
            .find_map(|(id, at)| (id == mission).then_some(*at));
        Some(baseline.max(legacy.max(local).unwrap_or_default()))
    }

    fn acknowledge_through(&mut self, mission: &str, through: u64) -> bool {
        if through > MAX_TIMESTAMP
            || !valid_mission_id(mission)
            || self.through(mission).is_none_or(|at| through <= at)
        {
            return false;
        }
        let watermarks = &mut Arc::make_mut(&mut self.marks).watermarks;
        watermarks.retain(|(id, _)| id != mission);
        if watermarks.len() == MAX_MISSIONS {
            watermarks.remove(0);
        }
        watermarks.push((mission.into(), through));
        true
    }

    pub(super) fn lost_watermark(&self, before: &Self) -> bool {
        self.through
            .zip(before.through)
            .is_some_and(|(current, previous)| current < previous)
            || before
                .marks
                .watermarks
                .iter()
                .any(|(id, _)| self.through(id) < before.through(id))
            || self.marks.legacy_watermarks.len() < before.marks.legacy_watermarks.len()
    }

    fn mission_for_ack(&mut self, mission: &str) -> &mut MissionSeen {
        let marks = Arc::make_mut(&mut self.marks);
        let order = marks
            .missions
            .values()
            .map(|mark| mark.order)
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        if !marks.missions.contains_key(mission) && marks.missions.len() == MAX_MISSIONS {
            evict_oldest_mission(&mut marks.missions);
        }
        let mark = Arc::make_mut(marks.missions.entry(mission.into()).or_default());
        mark.order = order;
        mark
    }

    fn marks_bytes_upper_bound(&self) -> usize {
        let marks = &self.marks;
        marks.legacy_versions.len() * 17
            + marks.legacy_watermarks.len() * 36
            + marks
                .watermarks
                .iter()
                .map(|(id, _)| id.len().min(MAX_MISSION_ID_UNITS) * 6 + 24)
                .sum::<usize>()
            + marks
                .missions
                .iter()
                .map(|(id, mark)| {
                    // Escape expansion, fixed record fields, and 53-bit decimal hashes.
                    id.len().min(MAX_MISSION_ID_UNITS) * 6 + 48 + mark.versions.len() * 17
                })
                .sum::<usize>()
    }
}

fn valid_mission_id(id: &str) -> bool {
    !id.is_empty() && id.encode_utf16().count() <= MAX_MISSION_ID_UNITS
}

fn timestamp(value: &Value) -> Option<u64> {
    value.as_u64().filter(|value| *value <= MAX_TIMESTAMP)
}

fn decode_versions(value: &Value, limit: usize) -> Option<Vec<u64>> {
    let rows = value.as_array()?;
    (rows.len() <= limit).then(|| rows.iter().map(timestamp).collect())?
}

fn evict_oldest_mission(missions: &mut BTreeMap<String, Arc<MissionSeen>>) {
    // Order is local acknowledgement recency, independent of server timestamps.
    if let Some((oldest, _)) = missions.iter().min_by_key(|(_, mark)| mark.order) {
        let oldest = oldest.clone();
        missions.remove(&oldest);
    }
}

pub(crate) fn decode_projects(bytes: &[u8]) -> SeenProjects {
    let Ok(Value::Object(projects)) = serde_json::from_slice(bytes) else {
        return SeenProjects::new();
    };
    projects
        .into_iter()
        .take(MAX_PROJECTS)
        .filter(|(key, _)| key.len() <= 128)
        .filter_map(|(key, value)| Some((key, TaskSeen::decode(&value)?)))
        .collect()
}

pub(crate) fn store_project(projects: &mut SeenProjects, key: String, seen: TaskSeen) {
    if !projects.contains_key(&key) && projects.len() == MAX_PROJECTS {
        projects.pop_first();
    }
    let updated_cost = seen.marks_bytes_upper_bound();
    projects.insert(key.clone(), seen);
    // Reserve all first-use baselines before spending room on the updated project.
    // Apply this bound in the window cache and the profile store.
    let baselines = projects
        .keys()
        .map(|key| key.len() * 6 + 128)
        .sum::<usize>();
    let mut room = STORE_BYTES - 2 - baselines - updated_cost;
    for (other, seen) in projects.iter_mut().rev() {
        if *other == key {
            continue;
        }
        let cost = seen.marks_bytes_upper_bound();
        if cost <= room {
            room -= cost;
        } else {
            seen.marks = Arc::default();
        }
    }
}

pub(crate) fn read_project(
    projects: &SeenProjects,
    key: &str,
    legacy_key: Option<&str>,
) -> TaskSeen {
    let current = projects.get(key);
    let legacy = legacy_key
        .filter(|legacy| *legacy != key)
        .and_then(|legacy| projects.get(legacy));
    let (Some(current), Some(legacy)) = (current, legacy) else {
        return current.or(legacy).cloned().unwrap_or_default();
    };
    let mut seen = current.clone();
    seen.through = current.through.min(legacy.through);
    let marks = Arc::make_mut(&mut seen.marks);
    for &version in &legacy.marks.legacy_versions {
        if !marks.legacy_versions.contains(&version) && marks.legacy_versions.len() < MAX_LEGACY {
            marks.legacy_versions.push(version);
        }
    }
    for (&id, &at) in &legacy.marks.legacy_watermarks {
        if let Some(existing) = marks.legacy_watermarks.get_mut(&id) {
            *existing = (*existing).max(at);
        } else if marks.legacy_watermarks.len() < MAX_LEGACY {
            marks.legacy_watermarks.insert(id, at);
        }
    }
    seen
}

#[cfg(test)]
fn apply_project(
    projects: &mut SeenProjects,
    key: &str,
    baseline: u64,
    acknowledgements: &[Acknowledgement],
) {
    SeenWrite {
        key: key.into(),
        legacy_key: None,
        baseline,
        changes: acknowledgements.to_vec(),
    }
    .apply(projects);
}

pub(crate) fn encode_projects(projects: &SeenProjects) -> Vec<u8> {
    let value = Value::Object(
        projects
            .iter()
            .map(|(key, seen)| (key.clone(), seen.encode()))
            .collect(),
    );
    value.to_string().into_bytes()
}

#[cfg(not(test))]
pub(crate) fn solid_baseline(scope: &str, project: &str) -> Option<u64> {
    let input = json!([scope, project]).to_string();
    let hash = input.encode_utf16().fold(2166136261_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16777619)
    }) % 36_u32.pow(6);
    let mut encoded = [b'0'; 6];
    let mut digits = hash;
    for digit in encoded.iter_mut().rev() {
        *digit = b"0123456789abcdefghijklmnopqrstuvwxyz"[(digits % 36) as usize];
        digits /= 36;
    }
    let suffix = std::str::from_utf8(&encoded).ok()?;
    let key = format!("mission-tasks-seen-since-{suffix}");
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (_, value) = crate::workspace::panel_layout::read_solid_layout_value(&key)?;
        parse_solid_baseline(value.as_str()?)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let value = web_sys::window()?
            .local_storage()
            .ok()??
            .get_item(&key)
            .ok()??;
        parse_solid_baseline(&value)
    }
}

fn parse_solid_baseline(text: &str) -> Option<u64> {
    if !(1..=11).contains(&text.len())
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
    {
        return None;
    }
    u64::from_str_radix(text, 36)
        .ok()
        .filter(|time| *time <= MAX_TIMESTAMP)
}

#[test]
fn reads_the_solid_first_observation_timestamp() {
    assert_eq!(parse_solid_baseline("m5d4ruo0"), Some(1_735_689_600_000));
    assert_eq!(parse_solid_baseline("+1"), None);
}

// Stable across restarts, bounded in the window snapshot, and exact JSON integers.
fn version(mission: &str, task: &str, at: u64) -> u64 {
    let bytes = mission
        .bytes()
        .chain([0])
        .chain(task.bytes())
        .chain([0])
        .chain(at.to_le_bytes());
    bytes.fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    }) & MAX_TIMESTAMP
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn a_closed_projects_seen_frontier_survives_reopening_the_store() {
    use crate::platform::{self, storage::Store};
    platform::block_on(async {
        let path = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store = Store::open(path.clone()).await.unwrap();
        std::fs::write(
            path.join("mission-task-seen.json"),
            r#"{
                "owned-project":{"through":11,"versions":[8103899148094562]},
                "owned-project-legacy":{"through":10,"versions":[3709249654331743],"watermarks":[[5241348483979086,20]]},
                "older-project":{"through":10,"versions":[3709249654331743]}
            }"#,
        )
        .unwrap();
        let saved = store.mission_task_seen();
        assert!(saved["older-project"].seen("legacy", "first", 31.0));
        let write = |changes| SeenWrite {
            key: "owned-project".into(),
            legacy_key: Some("owned-project-legacy".into()),
            baseline: 10,
            changes,
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            for (mode, task) in [(0, "blocked-load"), (0x1 | 0x2, "blocked-save")] {
                let held = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(mode)
                    .open(path.join("mission-task-seen.json"))
                    .unwrap();
                assert!(
                    store
                        .save_mission_task_seen(write(vec![task_ack("A", task, 33)]))
                        .await
                        .is_err()
                );
                drop(held);
            }
        }
        let first = store.save_mission_task_seen(write(vec![
            task_ack("A", "first", 31),
            Acknowledgement::Through {
                mission: "A".into(),
                at: 20,
            },
        ]));
        store
            .save_mission_task_seen(write(
                (101..=400).map(|at| task_ack("B", "task", at)).collect(),
            ))
            .await
            .unwrap();
        first.await.unwrap();
        drop(store);

        let store = Store::open(path.clone()).await.unwrap();
        let saved = store.mission_task_seen();
        let mut restored = saved["owned-project"].clone();
        restored.seed(100.0);
        assert!(restored.seen("legacy", "first", 31.0));
        assert!(restored.seen("legacy", "alias", 32.0));
        assert!(!restored.seen("legacy", "first", 32.0));
        assert!(!restored.seen("legacy-other", "older", 11.0));
        assert!(restored.seen("legacy", "second", 20.0));
        assert!(restored.seen("A", "first", 31.0));
        #[cfg(windows)]
        for task in ["blocked-load", "blocked-save"] {
            assert!(restored.seen("A", task, 33.0));
        }
        assert!(restored.seen("A", "second", 20.0));
        assert!(!restored.seen("A", "second", 21.0));
        assert!(restored.seen("B", "task", 101.0));
        assert!(restored.seen("B", "task", 400.0));
        assert!(saved["older-project"].seen("legacy", "first", 31.0));
        assert!(!saved.contains_key("owned-project-legacy"));
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    });
}

#[cfg(test)]
fn task_ack(mission: &str, task: &str, at: u64) -> Acknowledgement {
    Acknowledgement::Task {
        mission: mission.into(),
        task: task.into(),
        at,
    }
}

#[test]
fn each_mission_retains_its_own_versions_and_read_through() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    seen.acknowledge("A", "task", 32);
    seen.acknowledge_through("A", 20);
    for version in 1..=MAX_SEEN as u64 + 2 {
        seen.acknowledge("B", "task", version + 10);
    }

    assert!(seen.seen("A", "task", 32.0));
    assert!(seen.seen("A", "another task", 20.0));
    assert!(!seen.seen("A", "another task", 21.0));
    assert!(!seen.seen("B", "another task", 20.0));
    assert!(!seen.seen("B", "task", 12.0));
    assert!(seen.seen("B", "task", 13.0));
    assert!(seen.seen("B", "task", (MAX_SEEN + 12) as f64));
    assert!(!seen.seen("B", "task", (MAX_SEEN + 13) as f64));
}

#[test]
fn empty_slots_and_evictions_follow_mission_acknowledgement_order() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    seen.acknowledge_through("A", 20);
    for index in 1..=200 {
        seen.acknowledge(&format!("B{index}"), "task", 21);
    }
    assert!(seen.seen("A", "task", 20.0));
    assert!(!seen.seen("B1", "task", 21.0));
    assert!(seen.seen("B200", "task", 21.0));
    assert_eq!(seen.marks.missions.len(), MAX_MISSIONS);
    for index in 1..MAX_MISSIONS {
        seen.acknowledge_through(&format!("B{index}"), 20);
    }
    seen.acknowledge_through("C", 30);
    assert!(!seen.seen("A", "task", 20.0));
    assert!(seen.seen("B1", "task", 20.0));
    assert!(seen.seen("C", "task", 30.0));
    assert_eq!(seen.marks.watermarks.len(), MAX_MISSIONS);

    seen.acknowledge_through("A", 15);
    assert!(!seen.seen("A", "task", 20.0));
    assert!(seen.seen("A", "task", 15.0));
}

#[test]
fn saving_from_a_stale_panel_updates_only_its_new_acknowledgements() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    for at in 11..10 + MAX_SEEN as u64 {
        seen.acknowledge("A", "task", at);
    }
    let mut stale = seen.clone();
    let mut projects = BTreeMap::from([("project".into(), seen)]);
    let stale_ack = task_ack("A", "first", 1000);
    stale.apply(&stale_ack);
    apply_project(&mut projects, "project", 10, &[stale_ack]);
    apply_project(
        &mut projects,
        "project",
        10,
        &[task_ack("A", "second", 1001)],
    );
    assert!(projects["project"].seen("A", "second", 1001.0));
    for at in 1001..=1301 {
        let ack = task_ack("B", "task", at);
        assert!(stale.apply(&ack));
        apply_project(&mut projects, "project", 10, &[ack]);
    }
    assert!(!projects["project"].seen("A", "task", 11.0));
    assert!(projects["project"].seen("A", "first", 1000.0));
    assert!(projects["project"].seen("A", "second", 1001.0));
}

#[test]
fn a_stale_panel_cannot_restore_an_evicted_watermark_or_task() {
    let mut stale = TaskSeen::default();
    stale.seed(10.0);
    stale.acknowledge_through("A", 20);
    stale.acknowledge("A", "old", 21);
    for i in 1..MAX_MISSIONS {
        let id = format!("B{i}");
        stale.acknowledge_through(&id, 20);
        stale.acknowledge(&id, "task", 21);
    }
    let mut projects = BTreeMap::from([("project".into(), stale.clone())]);
    apply_project(
        &mut projects,
        "project",
        10,
        &[
            Acknowledgement::Through {
                mission: "C".into(),
                at: 20,
            },
            task_ack("C", "task", 21),
        ],
    );
    let ack = task_ack("A", "new", 22);
    assert!(stale.apply(&ack));
    apply_project(&mut projects, "project", 10, &[ack]);
    let seen = &projects["project"];
    assert!(seen.seen("A", "new", 22.0));
    assert!(!seen.seen("A", "old", 21.0));
    assert!(!seen.seen("A", "task", 20.0));
}

#[test]
fn the_profile_budget_keeps_the_updated_project_whole() {
    let mut seen = TaskSeen::default();
    seen.seed(10.0);
    let mark = Arc::new(MissionSeen {
        order: 1,
        versions: (0..MAX_SEEN as u64).map(|i| MAX_TIMESTAMP - i).collect(),
    });
    let marks = Arc::make_mut(&mut seen.marks);
    for i in 0..MAX_MISSIONS {
        marks.missions.insert(format!("{i:0240}"), mark.clone());
        marks.watermarks.push((format!("{i:0240}"), 20));
    }
    let mut projects = BTreeMap::from([("b".into(), seen.clone())]);
    store_project(&mut projects, "a".into(), seen.clone());
    let bytes = encode_projects(&projects);
    let mut saved = decode_projects(&bytes);
    assert!(bytes.len() <= STORE_BYTES);
    assert_eq!(saved, projects);
    assert_eq!(saved.get("a"), Some(&seen));
    let old_id = format!("{:0240}", 0);
    assert_eq!(saved["a"].through(&old_id), Some(20));
    assert_eq!(saved["b"].through(&old_id), Some(10));
    apply_project(&mut saved, "b", 10, &[task_ack("B", "new", 30)]);
    let saved = decode_projects(&encode_projects(&saved));
    assert!(saved["b"].seen("B", "new", 30.0));
    assert!(!saved["b"].seen("B", "another", 11.0));
}
