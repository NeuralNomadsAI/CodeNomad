use super::{Files, Result, Store};
use crate::mission_seen::{PendingSeen, SeenWrite};

impl Store {
    pub(crate) fn mission_task_seen(&self) -> crate::mission_seen::SeenProjects {
        use crate::mission_seen::{STORE_BYTES, decode_projects};
        self.files
            .load_file("mission-task-seen.json", STORE_BYTES)
            .ok()
            .flatten()
            .map_or_else(Default::default, |bytes| decode_projects(&bytes))
    }

    pub(crate) fn save_mission_task_seen(
        &self,
        write: SeenWrite,
    ) -> impl Future<Output = Result<()>> + use<> {
        use crate::mission_seen::{STORE_BYTES, decode_projects, encode_projects};
        let (done, reply) = tokio::sync::oneshot::channel::<Result<()>>();
        if let Ok(mut tail) = self.mission_seen_write.lock() {
            let previous = tail.take();
            let files = self.files.clone();
            // Chain at admission so executor scheduling cannot reorder the acknowledgements.
            *tail = Some(crate::platform::runtime().spawn(async move {
                let mut retry = match previous {
                    Some(previous) => previous.await.unwrap_or_default(),
                    None => PendingSeen::default(),
                };
                let result = tokio::task::spawn_blocking(move || {
                    let outcome = (|| {
                        let name = "mission-task-seen.json";
                        let mut projects = files
                            .load_file(name, STORE_BYTES)?
                            .map_or_else(Default::default, |bytes| decode_projects(&bytes));
                        retry.apply(&mut projects);
                        write.apply(&mut projects);
                        files.save_file(name, STORE_BYTES, &encode_projects(&projects))
                    })();
                    if outcome.is_err() {
                        retry.retain(write);
                    } else {
                        retry = PendingSeen::default();
                    }
                    drop(files);
                    let _ = done.send(outcome);
                    retry
                })
                .await;
                result.unwrap_or_default()
            }));
        }
        async move { reply.await? }
    }

    pub(crate) fn memory_seen(&self) -> Result<std::collections::BTreeMap<String, i64>> {
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| "state store unavailable")?;
        memory_seen(&self.files)
    }

    pub(crate) async fn mark_memory_seen(&self, key: String, at: i64) -> Result<()> {
        if key.len() > 1024 {
            return Err("Invalid memory consultation key".into());
        }
        let files = self.files.clone();
        let state_lock = self.state_lock.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = state_lock.lock().map_err(|_| "state store unavailable")?;
            let mut marks = memory_seen(&files)?;
            if marks.len() >= 256 && !marks.contains_key(&key) {
                if let Some(oldest) = marks
                    .iter()
                    .min_by_key(|(_, at)| *at)
                    .map(|(key, _)| key.clone())
                {
                    marks.remove(&oldest);
                }
            }
            let mark = marks.entry(key).or_default();
            *mark = (*mark).max(at);
            files.save_file("memory-seen.json", 320 * 1024, &serde_json::to_vec(&marks)?)
        })
        .await?
    }

    #[cfg(not(mobile))]
    pub(crate) fn preferences_frame(&self) -> Option<Vec<u8>> {
        let _guard = self.preferences_frame_lock.lock().ok()?;
        self.files.load_file("preferences.json", 512).ok().flatten()
    }

    #[cfg(not(mobile))]
    pub(crate) fn save_preferences_frame(&self, bytes: &[u8]) -> Result<()> {
        let _guard = self
            .preferences_frame_lock
            .lock()
            .map_err(|_| "state store unavailable")?;
        self.files.save_file("preferences.json", 512, bytes)
    }
}

fn memory_seen(files: &Files) -> Result<std::collections::BTreeMap<String, i64>> {
    let marks: std::collections::BTreeMap<String, i64> = files
        .load_file("memory-seen.json", 320 * 1024)?
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?
        .unwrap_or_default();
    if marks.len() > 256 || marks.keys().any(|k| k.len() > 1024) {
        return Err("Invalid memory consultation state".into());
    }
    Ok(marks)
}
