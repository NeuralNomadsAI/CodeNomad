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
pub(crate) struct SolidSeen {
    pub(super) baseline: Option<u64>,
    missions: BTreeMap<u32, SolidMissionSeen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SolidMissionSeen {
    order: u64,
    watermark: u64,
    versions: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Marks {
    missions: BTreeMap<String, Arc<MissionSeen>>,
    watermarks: Vec<(String, u64)>,
    // Legacy hashes cannot be assigned to exact Mission IDs without their source tasks.
    legacy_versions: Vec<u64>,
    legacy_watermarks: BTreeMap<u64, u64>,
    solid: BTreeMap<u32, SolidMissionSeen>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MissionSeen {
    order: u64,
    versions: Vec<u64>,
}

#[derive(Clone)]
pub(crate) enum Acknowledgement {
    Seed(f64),
    #[cfg(any(not(test), not(target_arch = "wasm32")))]
    ImportSolid(Arc<SolidSeen>),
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
            #[cfg(any(not(test), not(target_arch = "wasm32")))]
            Acknowledgement::ImportSolid(source) => self.merge_solid(source),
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
        let solid: Vec<_> = self
            .marks
            .solid
            .iter()
            .map(|(id, mark)| (id, mark.order, mark.watermark, &mark.versions))
            .collect();
        json!({
            "through": self.through,
            "missions": missions,
            "missionWatermarks": self.marks.watermarks,
            "versions": self.marks.legacy_versions,
            "watermarks": watermarks,
            "solid": solid,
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
        if let Some(rows) = value.get("solid").and_then(Value::as_array) {
            for row in rows.iter().take(MAX_MISSIONS) {
                if let Some((id, mark)) = SolidMissionSeen::decode(row) {
                    marks.solid.insert(id, mark);
                }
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
        let solid = self.solid_mission(mission);
        if self
            .through_with_solid(mission, solid)
            .is_none_or(|through| at <= through as f64)
        {
            return true;
        }
        if solid.is_some_and(|mark| {
            !mark.versions.is_empty()
                && mark.versions.contains(&solid_hash(&format!("{task}:{at}")))
        }) {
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
        self.through_with_solid(mission, self.solid_mission(mission))
    }

    fn solid_mission(&self, mission: &str) -> Option<&SolidMissionSeen> {
        if self.marks.solid.is_empty() {
            return None;
        }
        self.marks.solid.get(&solid_hash(mission))
    }

    fn through_with_solid(&self, mission: &str, solid: Option<&SolidMissionSeen>) -> Option<u64> {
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
        Some(
            baseline
                .max(legacy.max(local).unwrap_or_default())
                .max(solid.map_or(0, |mark| mark.watermark)),
        )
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
            || before.marks.solid.iter().any(|(id, mark)| {
                self.marks
                    .solid
                    .get(id)
                    .is_none_or(|kept| kept.watermark < mark.watermark)
            })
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

    fn local_marks_bytes_upper_bound(&self) -> usize {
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

    fn budget_imported_marks(&mut self, remaining: &mut usize) {
        let mut cost = self
            .marks
            .solid
            .values()
            .map(SolidMissionSeen::encoded_size)
            .sum::<usize>();
        while cost > *remaining {
            let Some(dropped) = evict_oldest_solid(&mut Arc::make_mut(&mut self.marks).solid)
            else {
                break;
            };
            cost -= dropped.encoded_size();
        }
        *remaining -= cost;
    }

    #[cfg(any(not(test), not(target_arch = "wasm32")))]
    fn merge_solid(&mut self, source: &SolidSeen) -> bool {
        if source.missions.iter().all(|(id, mark)| {
            self.marks.solid.get(id).is_some_and(|existing| {
                existing.watermark >= mark.watermark
                    && (existing.versions == mark.versions
                        || mark
                            .versions
                            .iter()
                            .all(|version| existing.versions.contains(version)))
            })
        }) {
            return false;
        }
        let solid = &mut Arc::make_mut(&mut self.marks).solid;
        let order = solid
            .values()
            .map(|mark| mark.order)
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        for (&id, mark) in &source.missions {
            if let Some(existing) = solid.get_mut(&id) {
                existing.order = order;
                existing.watermark = existing.watermark.max(mark.watermark);
                if existing.versions != mark.versions {
                    for &version in &mark.versions {
                        if !existing.versions.contains(&version) {
                            existing.versions.push(version);
                        }
                    }
                    let keep = existing.versions.len().saturating_sub(MAX_SEEN);
                    existing.versions.drain(..keep);
                }
            } else {
                solid.insert(
                    id,
                    SolidMissionSeen {
                        order,
                        ..mark.clone()
                    },
                );
            }
        }
        while solid.len() > MAX_MISSIONS {
            evict_oldest_solid(solid);
        }
        true
    }
}

impl SolidMissionSeen {
    fn decode(row: &Value) -> Option<(u32, Self)> {
        let [id, order, at, versions] = row.as_array()?.as_slice() else {
            return None;
        };
        let id = solid_hash_value(id)?;
        let versions = versions.as_array()?;
        if versions.len() > MAX_SEEN {
            return None;
        }
        Some((
            id,
            Self {
                order: order.as_u64()?,
                watermark: timestamp(at)?,
                versions: versions
                    .iter()
                    .map(solid_hash_value)
                    .collect::<Option<_>>()?,
            },
        ))
    }

    fn encoded_size(&self) -> usize {
        56 + self.versions.len() * 11
    }
}

fn evict_oldest_solid(missions: &mut BTreeMap<u32, SolidMissionSeen>) -> Option<SolidMissionSeen> {
    let (&id, _) = missions.iter().min_by_key(|(_, mark)| mark.order)?;
    missions.remove(&id)
}

fn solid_hash_value(value: &Value) -> Option<u32> {
    let value = u32::try_from(value.as_u64()?).ok()?;
    (value < 36_u32.pow(6)).then_some(value)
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

pub(crate) fn store_project(projects: &mut SeenProjects, key: String, mut seen: TaskSeen) {
    if !projects.contains_key(&key) && projects.len() == MAX_PROJECTS {
        projects.pop_first();
    }
    // Reserve all first-use baselines before spending room on the updated project.
    // Apply this bound in the window cache and the profile store.
    let baselines = projects
        .keys()
        .filter(|other| *other != &key)
        .chain(std::iter::once(&key))
        .map(|key| key.len() * 6 + 128)
        .sum::<usize>();
    let mut room = STORE_BYTES.saturating_sub(2 + baselines + seen.local_marks_bytes_upper_bound());
    // Imported marks can use spare room; they never evict existing Rune marks.
    for (other, seen) in projects.iter_mut().rev() {
        if *other == key {
            continue;
        }
        let cost = seen.local_marks_bytes_upper_bound();
        if cost <= room {
            room -= cost;
        } else {
            seen.marks = Arc::default();
        }
    }
    seen.budget_imported_marks(&mut room);
    for (other, project) in projects.iter_mut().rev() {
        if *other != key {
            project.budget_imported_marks(&mut room);
        }
    }
    projects.insert(key, seen);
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

fn solid_hash(input: &str) -> u32 {
    input.encode_utf16().fold(2166136261_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16777619)
    }) % 36_u32.pow(6)
}

#[cfg(any(not(test), not(target_arch = "wasm32")))]
fn solid_suffix(input: &str) -> String {
    let mut digits = solid_hash(input);
    let mut suffix = [b'0'; 6];
    for digit in suffix.iter_mut().rev() {
        *digit = b"0123456789abcdefghijklmnopqrstuvwxyz"[(digits % 36) as usize];
        digits /= 36;
    }
    String::from_utf8(suffix.to_vec()).expect("base36 digits")
}

#[cfg(any(not(test), not(target_arch = "wasm32")))]
impl SolidSeen {
    fn add(&mut self, scope: &str, key: &str, value: &str) {
        if key.strip_prefix("mission-tasks-seen-since-") == Some(scope) {
            self.baseline = self.baseline.or_else(|| parse_solid_baseline(value));
            return;
        }
        let Some(id) = key
            .strip_prefix("mission-tasks-seen-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(owner, id)| (owner == scope).then_some(id))
            .and_then(solid_id)
        else {
            return;
        };
        if self.missions.len() >= MAX_MISSIONS
            || self.missions.contains_key(&id)
            || value.len() > 4096
        {
            return;
        }
        if let Some((watermark, versions)) = value.split_once(':')
            && let Some(watermark) = parse_solid_baseline(watermark)
            && versions.bytes().all(solid_digit)
        {
            let versions = versions
                .as_bytes()
                .chunks_exact(6)
                .filter_map(|id| solid_id(std::str::from_utf8(id).ok()?))
                .collect::<Vec<_>>();
            if versions.len() > MAX_SEEN {
                return;
            }
            self.missions.insert(
                id,
                SolidMissionSeen {
                    order: 0,
                    watermark,
                    versions,
                },
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn extend_client_state(&mut self, scope: &str, bytes: &[u8]) {
        crate::workspace::panel_layout::visit_layouts(bytes, |layout| {
            for (key, value) in layout {
                if let Some(value) = value.as_str() {
                    self.add(scope, key, value);
                }
            }
            false
        });
    }

    #[cfg(not(test))]
    pub(super) async fn load(
        scope: &str,
        page: &codenomad_client::missions::DirectoryPage,
    ) -> Self {
        let scope = solid_suffix(&json!([scope, page.project_id]).to_string());
        #[cfg(not(target_arch = "wasm32"))]
        {
            tokio::task::spawn_blocking(move || {
                let mut seen = Self::default();
                if let Ok(profile) = crate::platform::data_profiles::active() {
                    profile
                        .visit_solid_state_files(|bytes| seen.extend_client_state(&scope, bytes));
                }
                seen
            })
            .await
            .unwrap_or_default()
        }
        #[cfg(target_arch = "wasm32")]
        {
            use codenomad_client::missions::DirectoryRows;
            let mut seen = Self::default();
            if let DirectoryRows::Summaries(rows) = &page.rows
                && let Some(storage) =
                    web_sys::window().and_then(|window| window.local_storage().ok()?)
            {
                let baseline = format!("mission-tasks-seen-since-{scope}");
                let keys = rows
                    .iter()
                    .map(|row| format!("mission-tasks-seen-{scope}-{}", solid_suffix(&row.id)));
                for key in std::iter::once(baseline).chain(keys) {
                    if let Ok(Some(value)) = storage.get_item(&key) {
                        seen.add(&scope, &key, &value);
                    }
                }
            }
            seen
        }
    }
}

#[cfg(any(not(test), not(target_arch = "wasm32")))]
fn solid_id(text: &str) -> Option<u32> {
    (text.len() == 6 && text.bytes().all(solid_digit))
        .then(|| u32::from_str_radix(text, 36).ok())
        .flatten()
}

fn solid_digit(byte: u8) -> bool {
    byte.is_ascii_digit() || byte.is_ascii_lowercase()
}

fn parse_solid_baseline(text: &str) -> Option<u64> {
    if !(1..=11).contains(&text.len()) || !text.bytes().all(solid_digit) {
        return None;
    }
    u64::from_str_radix(text, 36)
        .ok()
        .filter(|time| *time <= MAX_TIMESTAMP)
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

#[cfg(test)]
mod tests;
