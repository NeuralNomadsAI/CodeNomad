use serde_json::{Value, json};

const MAX_SEEN: usize = 128;
const MAX_TIMESTAMP: u64 = (1 << 53) - 1;
pub(crate) const MAX_PROJECTS: usize = 128;
pub(crate) const STORE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) type SeenProjects = std::collections::BTreeMap<String, TaskSeen>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskSeen {
    pub(super) through: Option<u64>,
    versions: Vec<u64>,
    watermarks: Vec<(u64, u64)>,
}

impl TaskSeen {
    pub(crate) fn is_empty(&self) -> bool {
        self.through.is_none()
    }

    pub(crate) fn encode(&self) -> Value {
        json!({"through":self.through,"versions":self.versions,"watermarks":self.watermarks})
    }

    pub(crate) fn decode(value: &Value) -> Option<Self> {
        let timestamp = |value: &Value| value.as_u64().filter(|value| *value <= MAX_TIMESTAMP);
        let through = timestamp(value.get("through")?)?;
        let stored = value.get("versions")?.as_array()?;
        if stored.len() > MAX_SEEN {
            return None;
        }
        let versions = stored.iter().map(timestamp).collect::<Option<_>>()?;
        let watermarks = if let Some(value) = value.get("watermarks") {
            let values = value.as_array()?;
            if values.len() > MAX_SEEN {
                return None;
            }
            values
                .iter()
                .map(|value| {
                    let [key, at] = value.as_array()?.as_slice() else {
                        return None;
                    };
                    Some((timestamp(key)?, timestamp(at)?))
                })
                .collect::<Option<_>>()?
        } else {
            Vec::new()
        };
        Some(Self {
            through: Some(through),
            versions,
            watermarks,
        })
    }

    pub(crate) fn seed(&mut self, through: f64) {
        if self.through.is_none()
            && through.fract() == 0.0
            && (0.0..=MAX_TIMESTAMP as f64).contains(&through)
        {
            self.through = Some(through as u64);
        }
    }

    pub(super) fn seen(&self, mission: &str, task: &str, at: f64) -> bool {
        self.through(mission)
            .is_none_or(|through| at <= through as f64)
            || at.fract() == 0.0 && self.versions.contains(&version(mission, task, at as u64))
    }

    pub(super) fn acknowledge(&mut self, mission: &str, task: &str, at: u64) {
        if self.seen(mission, task, at as f64) {
            return;
        }
        if self.versions.len() == MAX_SEEN {
            self.versions.remove(0);
        }
        self.versions.push(version(mission, task, at));
    }

    pub(super) fn through(&self, mission: &str) -> Option<u64> {
        let id = version(mission, "", 0);
        self.through.map(|through| {
            self.watermarks
                .iter()
                .find(|(key, _)| *key == id)
                .map_or(through, |(_, at)| through.max(*at))
        })
    }

    pub(super) fn acknowledge_through(&mut self, mission: &str, through: u64) {
        if self.through(mission).is_none_or(|at| through <= at) {
            return;
        }
        let id = version(mission, "", 0);
        self.watermarks.retain(|(key, _)| *key != id);
        if self.watermarks.len() == MAX_SEEN {
            self.watermarks.remove(0);
        }
        self.watermarks.push((id, through));
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        self.through = self.through.into_iter().chain(other.through).min();
        for &version in &other.versions {
            if !self.versions.contains(&version) {
                if self.versions.len() == MAX_SEEN {
                    self.versions.remove(0);
                }
                self.versions.push(version);
            }
        }
        for &(id, at) in &other.watermarks {
            if let Some((_, local)) = self.watermarks.iter_mut().find(|(key, _)| *key == id) {
                *local = (*local).max(at);
            } else {
                if self.watermarks.len() == MAX_SEEN {
                    self.watermarks.remove(0);
                }
                self.watermarks.push((id, at));
            }
        }
    }
}

pub(crate) fn decode_projects(bytes: &[u8]) -> SeenProjects {
    let Ok(Value::Object(projects)) = serde_json::from_slice(bytes) else {
        return SeenProjects::new();
    };
    projects
        .into_iter()
        .take(MAX_PROJECTS)
        .filter_map(|(key, value)| Some((key, TaskSeen::decode(&value)?)))
        .collect()
}

pub(crate) fn store_project(projects: &mut SeenProjects, key: String, seen: &TaskSeen) {
    if !projects.contains_key(&key) && projects.len() == MAX_PROJECTS {
        projects.pop_first();
    }
    projects.entry(key).or_default().merge(seen);
}

pub(crate) fn encode_projects(projects: SeenProjects) -> Vec<u8> {
    Value::Object(
        projects
            .into_iter()
            .map(|(key, seen)| (key, seen.encode()))
            .collect(),
    )
    .to_string()
    .into_bytes()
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
        let mut seen = TaskSeen::default();
        seen.seed(10.0);
        seen.acknowledge("mission", "first", 11);
        store
            .save_mission_task_seen("owned-project".into(), seen)
            .await
            .unwrap();
        drop(store);

        let store = Store::open(path).await.unwrap();
        let saved = store.mission_task_seen();
        let mut restored = saved["owned-project"].clone();
        restored.seed(20.0);
        assert!(restored.seen("mission", "first", 11.0));
        assert!(!restored.seen("mission", "second", 20.0));
    });
}
