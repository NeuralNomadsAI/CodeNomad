use std::sync::Mutex;

use serde_json::{Value, json};
use uuid::Uuid;

use super::sound_providers::complete_patch;
use super::{
    Failure, Kind, Settings, device_tabs,
    document::{self, Doc, Location, Unreadable, merge, owner},
    migrate,
    normalize::{normalize_config, normalize_server, speech_pairing},
    palette::check_palette_patch,
    patches::{apply_secure_env_vars_mask, preserve_legacy_transcript_defaults, strip_new_object_nulls},
    remote_project_history,
};

#[cfg(test)]
impl Settings {
    pub(crate) fn set_desktop_voice_env_for_test(&self, identity: Option<String>, channel: String) {
        *self.desktop_voice_env.lock().unwrap_or_else(|e| e.into_inner()) = Some((identity, channel));
    }
    pub(crate) fn desktop_voice_env_for_test(&self) -> Option<(Option<String>, String)> {
        self.desktop_voice_env.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn set_speech_env_for_test(&self, api_key: Option<&str>, base_url: Option<&str>) {
        *self.speech_env.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((api_key.map(str::to_owned), base_url.map(str::to_owned)));
    }
    pub(crate) fn speech_env_for_test(&self) -> Option<(Option<String>, Option<String>)> {
        self.speech_env.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(crate) fn lock_write_for_test(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn arm_write_hooks(&self) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Receiver<()>) {
        let (enter_tx, enter_rx) = tokio::sync::oneshot::channel();
        let (exit_tx, exit_rx) = tokio::sync::oneshot::channel();
        *self.write_enter.lock().unwrap_or_else(|e| e.into_inner()) = Some(enter_tx);
        *self.write_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(exit_tx);
        (enter_rx, exit_rx)
    }
}

impl Settings {
    pub fn open(location: Location) -> std::io::Result<Self> {
        for path in [&location.config, &location.state, &location.legacy_json, &location.instances] {
            crate::bench::checked_fixture_path(path)?;
        }
        migrate::layout(&location)?;
        Ok(Self::new(location))
    }

    pub fn new(location: Location) -> Self {
        Settings {
            location,
            write: Mutex::new(()),
            #[cfg(test)]
            write_enter: Mutex::new(None),
            #[cfg(test)]
            write_exit: Mutex::new(None),
            #[cfg(test)]
            desktop_voice_env: Mutex::new(None),
            #[cfg(test)]
            speech_env: Mutex::new(None),
        }
    }

    pub(super) fn file(&self, kind: Kind) -> &std::path::Path {
        if kind == Kind::Config { &self.location.config } else { &self.location.state }
    }

    /// `getServerId`: the persisted `server.serverId`, else a claimed identity saved there.
    pub fn server_id(&self) -> Result<Uuid, Box<dyn std::error::Error>> {
        let _write = self.write.lock().unwrap();
        let stored = |doc: &Doc| -> Result<Option<Uuid>, Box<dyn std::error::Error>> {
            match owner_strict(doc, Kind::Config, "server").map_err(|_| "Invalid server settings")?.get("serverId") {
                None => Ok(None),
                Some(id) => Ok(Some(Uuid::try_parse(id.as_str().ok_or("Invalid server identity")?)?)),
            }
        };
        let unreadable = |_| "Settings document could not be read";
        if let Some(id) = stored(&document::read(&self.location.config).map_err(unreadable)?)? {
            return Ok(id);
        }
        let _lock = document::lock_for_write(&self.location.config)?;
        let id = document::claim_identity(&self.location.config)?;
        let mut doc = document::read(&self.location.config).map_err(unreadable)?;
        if let Some(current) = stored(&doc)? {
            return if current == id { Ok(id) } else { Err("Conflicting persisted server identity".into()) };
        }
        let mut server = owner(doc.get("server"));
        server.insert("serverId".into(), json!(id));
        doc.insert("server".into(), Value::Object(server));
        document::write(&self.location.config, &doc)?;
        Ok(id)
    }

    /// `getDoc`: the display document (an unreadable one is empty); config is normalized,
    /// and repaired on disk only when it is read authoritatively.
    fn doc(&self, kind: Kind) -> Doc {
        let file = self.file(kind);
        if kind == Kind::State {
            let (mut current, order) = document::read_with_history_order(file).unwrap_or_default();
            remote_project_history::compact_doc(&mut current, None, &order);
            return current;
        }
        let current = document::read(file).unwrap_or_default();
        let normalized = normalize_config(current.clone());
        if normalized != current {
            let _write = self.write.lock().unwrap();
            if let Ok(_lock) = document::lock_for_write(file)
                && let Ok(fresh) = document::read(file)
            {
                let repaired = normalize_config(fresh.clone());
                if repaired != fresh {
                    let _ = document::write(file, &repaired);
                }
                return repaired;
            }
        }
        normalized
    }

    /// `getOwner`: a display owner (`server` normalized, anything else an empty mapping).
    pub fn owner(&self, kind: Kind, name: &str) -> Doc {
        let value = owner(self.doc(kind).get(name));
        if kind == Kind::Config && name == "server" { normalize_server(value) } else { value }
    }

    /// Reads the normalized `server` config owner under the settings write lock so derived state
    /// (such as the release feed monitor) updates strictly in commit order without inverting locks.
    pub fn with_server_owner_locked<T>(&self, f: impl FnOnce(&Doc) -> T) -> T {
        let _write = self.write.lock().unwrap();
        let lock = document::lock_for_write(&self.location.config).ok();
        let current = document::read(&self.location.config).unwrap_or_default();
        let normalized = normalize_config(current.clone());
        if lock.is_some() && normalized != current {
            let _ = document::write(&self.location.config, &normalized);
        }
        let server = normalize_server(owner(normalized.get("server")));
        f(&server)
    }

    pub(super) fn state_owner_with_order(&self, name: &str) -> (Doc, Vec<String>) {
        let file = self.file(Kind::State);
        let (mut current, mut order) = document::read_with_history_order(file).unwrap_or_default();
        if name == "ui"
            && let Some(compacted_order) = remote_project_history::compact_doc(&mut current, None, &order)
        {
            order = compacted_order;
        }
        (owner(current.get(name)), order)
    }

    /// `getRawConfigOwner`: fresh authority, without normalization or fallbacks.
    pub fn raw_config_owner(&self, name: &str) -> Result<Doc, Unreadable> {
        owner_strict(&document::read(&self.location.config)?, Kind::Config, name)
    }

    pub(crate) fn private_state_owner(&self, name: &str) -> Result<Doc, Unreadable> {
        self.private_state_owner_with_order(name).map(|(doc, _)| doc)
    }

    pub(super) fn private_state_owner_with_order(&self, name: &str) -> Result<(Doc, Vec<String>), Unreadable> {
        let (mut doc, mut order) = document::read_with_history_order(&self.location.state)?;
        if name == "ui"
            && let Some(compacted_order) = remote_project_history::compact_doc(&mut doc, None, &order)
        {
            order = compacted_order;
        }
        Ok((owner_strict(&doc, Kind::State, name)?, order))
    }

    pub(crate) fn replace_private_state(
        &self,
        name: &str,
        key: &str,
        expected: Option<&Value>,
        value: Option<Value>,
    ) -> Result<bool, Unreadable> {
        let _write = self.write.lock().unwrap();
        let _lock = document::lock_for_write(&self.location.state).map_err(|_| Unreadable)?;
        let (mut doc, mut order) = document::read_with_history_order(&self.location.state)?;
        let history_order = remote_project_history::compact_doc(&mut doc, None, &order);
        if let Some(compacted) = &history_order {
            order = compacted.clone();
        }
        let mut owner = owner_strict(&doc, Kind::State, name)?;
        if owner.get(key) != expected {
            return Ok(false);
        }
        match value {
            Some(value) => owner.insert(key.to_owned(), value),
            None => owner.remove(key),
        };
        doc.insert(name.to_owned(), Value::Object(owner));
        let final_order = if !order.is_empty() { Some(order.as_slice()) } else { None };
        document::write_with_history_order(&self.location.state, &doc, final_order).map_err(|_| Unreadable)?;
        Ok(true)
    }

    /// `mergePatchOwner`: the merge starts from the document on disk now (an unreadable state
    /// document is refused rather than overwritten). Returns the saved owner.
    #[cfg(test)]
    pub fn patch(&self, kind: Kind, name: &str, patch: &Value) -> Result<Value, Failure> {
        self.patch_checked_with_order(kind, name, patch, &[], |_, _| Ok(())).map(|(saved, _)| saved)
    }

    pub(crate) fn patch_checked_committed(
        &self,
        kind: Kind,
        name: &str,
        patch: &Value,
        patch_history_order: &[String],
        mut check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
        on_committed: impl FnOnce(&Value, &[String]),
    ) -> Result<(Value, Vec<String>), Failure> {
        if !patch.is_object() {
            return Err(Failure::Invalid("Patch must be a JSON object".into()));
        }
        #[cfg(test)]
        struct ExitSignal<'a>(&'a Mutex<Option<tokio::sync::oneshot::Sender<()>>>);
        #[cfg(test)]
        impl Drop for ExitSignal<'_> {
            fn drop(&mut self) {
                if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = tx.send(());
                }
            }
        }
        #[cfg(test)]
        let _exit_signal = ExitSignal(&self.write_exit);
        #[cfg(test)]
        if let Some(tx) = self.write_enter.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(());
        }
        let _write = self.write.lock().unwrap();
        let file = self.file(kind);
        let _lock = document::lock_for_write(file).map_err(|_| Unreadable)?;
        let (mut before, mut combined_order) = if kind == Kind::State {
            document::read_with_history_order(file)?
        } else {
            (document::read(file)?, Vec::new())
        };
        if kind == Kind::State
            && let Some(before_order) = remote_project_history::compact_doc(&mut before, None, &combined_order)
        {
            combined_order = before_order;
        }
        let current = owner_strict(&before, kind, name)?;
        let effective = if kind == Kind::Config && name == "ui" {
            preserve_legacy_transcript_defaults(before.get("ui"), patch)
        } else if kind == Kind::Config && name == "server" {
            let paired = complete_patch(self, &speech_pairing(patch, &current), &current)
                .map_err(|message| Failure::Invalid(message.into()))?;
            std::borrow::Cow::Owned(apply_secure_env_vars_mask(before.get("server"), &paired)?.into_owned())
        } else if kind == Kind::State && name != "sessionPermissionBlocks" {
            strip_new_object_nulls(before.get(name), patch)
        } else {
            std::borrow::Cow::Borrowed(patch)
        };
        let merged = owner(Some(&merge(&Value::Object(current), effective.as_ref())));
        let merged = if kind == Kind::Config && name == "server" { normalize_server(merged) } else { merged };
        if kind == Kind::State && name == "ui" {
            check_palette_patch(before.get(name), &merged, patch)?;
        }
        let mut doc = before.clone();
        let mut merged = merged;
        if kind == Kind::State
            && name == "ui"
            && let Some(tabs) = merged.get_mut("deviceTabs").and_then(Value::as_object_mut)
        {
            for snapshot in tabs.values_mut() {
                device_tabs::compact_windows(snapshot);
                let Some(rows) = snapshot.get_mut("rows").and_then(Value::as_object_mut) else { continue };
                if rows.len() > 200 {
                    let mut times: Vec<_> =
                        rows.iter().map(|(key, row)| (row["time"].as_u64().unwrap_or_default(), key.clone())).collect();
                    times.sort_unstable();
                    for (_, key) in times.into_iter().take(rows.len() - 200) {
                        rows.remove(&key);
                    }
                }
            }
        }
        doc.insert(name.into(), Value::Object(merged));
        let history_order = if kind == Kind::State {
            let mut seen: std::collections::HashSet<String> = combined_order.iter().cloned().collect();
            for key in patch_history_order {
                if seen.insert(key.clone()) {
                    combined_order.push(key.clone());
                }
            }
            remote_project_history::compact_doc(&mut doc, Some(&before), &combined_order)
        } else {
            None
        };
        check(&before, &doc)?;
        let mut rename_failure: Option<Failure> = None;
        let write_result = document::write_with_history_order_checked(file, &doc, history_order.as_deref(), |yaml| {
            // Match opencode/session_environment.rs on environment edits. Large Missions libraries
            // remain editable, and oversized profiles can be repaired one deletion at a time.
            if kind == Kind::Config
                && name == "server"
                && yaml.len() > 1024 * 1024
                && (effective.get("environmentVariables").is_some() || effective.get("secureEnvVars").is_some())
                && !file.metadata().is_ok_and(|stat| stat.len() > yaml.len() as u64)
            {
                return Err(std::io::Error::other("Environment settings exceed the session configuration limit"));
            }
            if let Err(failure) = check(&before, &doc) {
                rename_failure = Some(failure);
                return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "pre-rename check rejected"));
            }
            Ok(())
        });
        if let Some(failure) = rename_failure {
            return Err(failure);
        }
        write_result.map_err(|e| Failure::Invalid(e.to_string()))?;
        let final_order = history_order.unwrap_or(combined_order);
        let saved = Value::Object(owner(doc.get(name)));
        on_committed(&saved, &final_order);
        Ok((saved, final_order))
    }

    #[cfg(test)]
    pub(super) fn patch_checked_with_order(
        &self,
        kind: Kind,
        name: &str,
        patch: &Value,
        patch_history_order: &[String],
        check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
    ) -> Result<(Value, Vec<String>), Failure> {
        self.patch_checked_committed(kind, name, patch, patch_history_order, check, |_, _| {})
    }
}

/// `getAuthoritativeOwner`: a present owner that is not a mapping is unreadable.
fn owner_strict(doc: &Doc, kind: Kind, name: &str) -> Result<Doc, Unreadable> {
    let Some(value) = doc.get(name) else { return Ok(Doc::new()) };
    let value = value.as_object().ok_or(Unreadable)?;
    if kind == Kind::Config && name == "ui" && value.get("settings").is_some_and(|s| !s.is_object()) {
        return Err(Unreadable);
    }
    Ok(value.clone())
}
