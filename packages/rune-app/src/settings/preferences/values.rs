use super::{Choice, Owner, Preferences, document};
use crate::settings::transcript_preset::{self, Row};
use serde_json::Value;

impl Preferences {
    pub(in crate::settings) fn show_timeline(&self) -> bool {
        self.config
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot["settings"]["showMessageTimeline"].as_bool())
            .unwrap_or(true)
    }

    pub(in crate::settings) fn scroll_controls_in_timeline_corner(&self) -> bool {
        self.config
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot["settings"]["scrollControlsInTimelineCorner"].as_bool())
            == Some(true)
    }

    pub(in crate::settings) fn usage_visibility(&self, pending: bool) -> &'static str {
        self.transcript_mode(Row::Usage, pending)
    }

    #[cfg(test)]
    pub(in crate::settings) fn set_usage_visibility(&mut self, mode: &'static str) {
        self.set_transcript(Some(Row::Usage), mode);
    }

    fn transcript_settings(&self) -> &Value {
        self.saved(Owner::Config)
            .map_or(&Value::Null, |data| &data["settings"])
    }

    pub(in crate::settings) fn transcript_mode(&self, row: Row, pending: bool) -> &'static str {
        if pending && let Some(mode) = self.config.pending_transcript_mode(row) {
            return mode;
        }
        row.mode(self.transcript_settings())
    }

    pub(in crate::settings) fn transcript_preset(&self) -> &'static str {
        transcript_preset::selected(self.transcript_settings())
    }

    pub(in crate::settings) fn transcript_custom_available(&self) -> bool {
        self.transcript_preset_display() == "custom" || self.transcript_has_saved_custom()
    }

    pub(in crate::settings) fn transcript_has_saved_custom(&self) -> bool {
        self.config
            .pending_transcript_has_saved_custom()
            .unwrap_or_else(|| self.transcript_settings()["transcriptCustomPreset"].is_object())
    }

    pub(in crate::settings) fn transcript_preset_display(&self) -> &'static str {
        let Some((pending, base_preset, pending_usage_exp)) = self
            .config
            .pending_transcript_preset(transcript_preset::saved_preset(self.transcript_settings()))
        else {
            return self.transcript_preset();
        };
        if pending != "custom" {
            return pending;
        }
        if base_preset == "custom" {
            return "custom";
        }
        let usage_expansion = pending_usage_exp
            .unwrap_or_else(|| transcript_preset::usage_expansion(self.transcript_settings()));
        if transcript_preset::matches_named_details(
            base_preset,
            |row| self.transcript_mode(row, true),
            usage_expansion,
        ) {
            base_preset
        } else {
            "custom"
        }
    }

    pub(in crate::settings) fn transcript_ready(&self) -> bool {
        self.saved(Owner::Config).is_some()
            && self.can_retry()
            && !self.config.read_failed()
            && !self.transport_lost
    }

    pub(in crate::settings) fn set_transcript(&mut self, row: Option<Row>, mode: &'static str) {
        if self.transcript_ready()
            && row.is_none_or(|row| self.transcript_mode(row, true) != mode)
            && self.config.stage_transcript_batch([(
                row.map_or(Choice::TranscriptPreset, Choice::TranscriptRow),
                mode,
            )])
        {
            self.revision += 1;
        }
    }

    pub(in crate::settings) fn set_transcript_batch(
        &mut self,
        rows: impl IntoIterator<Item = (Row, &'static str)>,
    ) {
        if !self.transcript_ready() {
            return;
        }
        let batch: Vec<_> = rows
            .into_iter()
            .filter(|&(row, mode)| self.transcript_mode(row, true) != mode)
            .map(|(row, mode)| (Choice::TranscriptRow(row), mode))
            .collect();
        if !batch.is_empty() && self.config.stage_transcript_batch(batch) {
            self.revision += 1;
        }
    }

    pub(in crate::settings) fn shortcut(&self, action: &str) -> Option<&[Value]> {
        self.config.snapshot.as_ref()?["settings"]["hotkeyOverrides"][action]
            .as_array()
            .map(Vec::as_slice)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(in crate::settings) fn stage_file_save(&mut self, binding: Value) {
        self.stage_shortcut(crate::settings::shortcuts::FILE_SAVE, binding);
    }

    pub(in crate::settings) fn stage_shortcut(&mut self, id: &'static str, binding: Value) {
        if self.can_retry()
            && self.saved(Owner::Config).is_some()
            && !self.config.resetting_shortcuts()
        {
            self.config.stage_shortcut(id, binding);
            self.revision += 1;
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(in crate::settings) fn file_save_pending(&self) -> bool {
        self.shortcuts_pending()
    }

    pub(in crate::settings) fn shortcuts_pending(&self) -> bool {
        self.config.shortcuts_pending()
    }

    pub(in crate::settings) fn shortcut_failed(&self, id: Option<&'static str>) -> bool {
        self.config
            .choice_failed(id.map_or(Choice::ShortcutReset, Choice::Shortcut))
    }

    pub(in crate::settings) fn resetting_shortcuts(&self) -> bool {
        self.config.resetting_shortcuts()
    }

    pub(in crate::settings) fn reset_shortcuts(&mut self) {
        if self.can_retry() && self.saved(Owner::Config).is_some() {
            self.config.reset_shortcuts();
            self.revision += 1;
        }
    }

    pub(in crate::settings) fn queues_follow_ups(&self) -> bool {
        self.saved(Owner::Config)
            .is_some_and(|data| data["settings"]["followUpBehavior"] == "queue")
    }

    pub(in crate::settings) fn recent_folders(&self) -> Vec<(String, Option<u64>, Option<String>)> {
        crate::settings::decode_recent_folders(self.recent_folders_raw().unwrap_or_default())
    }

    pub(in crate::settings) fn last_clone_parent(&self) -> Option<String> {
        if let Some(pending) = self.state.requested_last_clone_parent() {
            let trimmed = pending.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
        self.saved(Owner::State)?
            .get("lastCloneParent")?
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    }

    pub(in crate::settings) fn set_last_clone_parent(&mut self, folder_path: &str) {
        let trimmed = folder_path.trim();
        if trimmed.is_empty() || self.authentication_required {
            return;
        }
        if self.last_clone_parent().as_deref() == Some(trimmed) {
            return;
        }
        self.state.stage_last_clone_parent(trimmed.to_owned());
    }

    pub(in crate::settings) fn model_thinking_selection(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Option<String> {
        if provider_id.is_empty() || model_id.is_empty() {
            return None;
        }
        let key = format!("{provider_id}/{model_id}");
        if let Some(pending) = self.state.requested_thinking_selection(&key) {
            return pending
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
        }
        self.saved(Owner::State)?
            .get("models")?
            .get("thinkingSelections")?
            .get(&key)?
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    }

    pub(in crate::settings) fn thinking_selection_pending(&self) -> bool {
        self.state.thinking_selection_pending()
    }

    pub(in crate::settings) fn set_model_thinking_selection(
        &mut self,
        provider_id: &str,
        model_id: &str,
        variant: Option<&str>,
    ) {
        if provider_id.is_empty() || model_id.is_empty() || self.authentication_required {
            return;
        }
        let key = format!("{provider_id}/{model_id}");
        let value = variant
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        self.state.stage_thinking_selection(key, value);
    }

    pub(in crate::settings) fn model_favorites(&self) -> Vec<(String, String)> {
        if let Some(pending) = self.state.requested_model_list(Choice::ModelFavorites) {
            return pending.to_vec();
        }
        document::parse_model_list(
            self.saved(Owner::State)
                .and_then(|state| state.get("models"))
                .and_then(|models| models.get("favorites")),
        )
    }

    pub(in crate::settings) fn toggle_favorite_model(&mut self, provider_id: &str, model_id: &str) {
        const MAX_FAVORITE_MODELS: usize = 50;
        if provider_id.is_empty() || model_id.is_empty() || self.authentication_required {
            return;
        }
        let mut list = self.model_favorites();
        if let Some(pos) = list
            .iter()
            .position(|(p, id)| p == provider_id && id == model_id)
        {
            list.remove(pos);
        } else {
            list.insert(0, (provider_id.to_owned(), model_id.to_owned()));
            if list.len() > MAX_FAVORITE_MODELS {
                list.drain(MAX_FAVORITE_MODELS..);
            }
        }
        self.state.stage_model_list(Choice::ModelFavorites, list);
    }

    pub(in crate::settings) fn model_favorites_only(&self) -> bool {
        if let Some(pending) = self.state.requested_model_favorites_only() {
            return pending;
        }
        self.saved(Owner::State)
            .and_then(|state| state.get("models"))
            .and_then(|models| models.get("favoritesOnly"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub(in crate::settings) fn set_model_favorites_only(&mut self, enabled: bool) {
        if self.authentication_required || self.model_favorites_only() == enabled {
            return;
        }
        self.state.stage_model_favorites_only(enabled);
    }

    pub(in crate::settings) fn recent_models(&self) -> Vec<(String, String)> {
        if let Some(pending) = self.state.requested_model_list(Choice::ModelRecents) {
            return pending.to_vec();
        }
        document::parse_model_list(
            self.saved(Owner::State)
                .and_then(|state| state.get("models"))
                .and_then(|models| models.get("recents")),
        )
    }

    pub(in crate::settings) fn add_recent_model(&mut self, provider_id: &str, model_id: &str) {
        const MAX_RECENT_MODELS: usize = 5;
        if provider_id.is_empty() || model_id.is_empty() || self.authentication_required {
            return;
        }
        let mut list = self.recent_models();
        if list
            .first()
            .is_some_and(|(p, id)| p == provider_id && id == model_id)
        {
            return;
        }
        list.retain(|(p, id)| !(p == provider_id && id == model_id));
        list.insert(0, (provider_id.to_owned(), model_id.to_owned()));
        if list.len() > MAX_RECENT_MODELS {
            list.drain(MAX_RECENT_MODELS..);
        }
        self.state.stage_model_list(Choice::ModelRecents, list);
    }

    pub(in crate::settings) fn recent_folders_raw(&self) -> Option<Vec<Value>> {
        let state = self.saved(Owner::State)?;
        // A loaded state without recents (a fresh profile) has an empty history; an
        // unreadable value stays untouched.
        match state.get("recentFolders") {
            None | Some(Value::Null) => Some(Vec::new()),
            Some(rows) => rows.as_array().cloned(),
        }
    }

    pub(in crate::settings) fn update_recent_folders_optimistic(&mut self, value: &Value) {
        if let Some(recents) = value.get("recentFolders").filter(|v| v.is_array())
            && let Some(state) = self.state.snapshot.as_mut().and_then(Value::as_object_mut)
        {
            state.insert("recentFolders".into(), recents.clone());
            self.revision += 1;
        }
    }

    pub(in crate::settings) fn apply_recent_folders_snapshot(&mut self, value: &Value) {
        self.update_recent_folders_optimistic(value);
        self.invalidate_from_sse(Owner::State);
    }

    pub(in crate::settings) fn sidecar_recents_raw(
        &self,
    ) -> Option<serde_json::Map<String, Value>> {
        let state = self.saved(Owner::State)?;
        match state.get("sidecarRecents") {
            None | Some(Value::Null) => Some(serde_json::Map::new()),
            Some(Value::Object(map)) => Some(map.clone()),
            Some(_) => None,
        }
    }

    pub(in crate::settings) fn sidecar_recents(&self) -> Vec<(String, u64)> {
        let Some(map) = self.sidecar_recents_raw() else {
            return Vec::new();
        };
        let mut entries: Vec<(String, u64)> = map
            .into_iter()
            .filter_map(|(id, value)| {
                let id = id.trim();
                if id.is_empty() {
                    return None;
                }
                let ts = value.as_u64().or_else(|| {
                    value
                        .as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| n as u64)
                })?;
                Some((id.to_owned(), ts))
            })
            .collect();
        entries.sort_by(|(id_a, ts_a), (id_b, ts_b)| ts_b.cmp(ts_a).then_with(|| id_a.cmp(id_b)));
        entries
    }

    pub(in crate::settings) fn update_sidecar_recents_optimistic(&mut self, patch: &Value) {
        let Some(changes) = patch.get("sidecarRecents").and_then(Value::as_object) else {
            return;
        };
        let Some(state) = self.state.snapshot.as_mut().and_then(Value::as_object_mut) else {
            return;
        };
        let mut next = state
            .get("sidecarRecents")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (id, value) in changes {
            if value.is_null() {
                next.remove(id);
            } else {
                next.insert(id.clone(), value.clone());
            }
        }
        state.insert("sidecarRecents".into(), Value::Object(next));
        self.revision += 1;
    }

    pub(in crate::settings) fn apply_sidecar_recents_snapshot(&mut self, value: &Value) {
        if let Some(state) = self.state.snapshot.as_mut().and_then(Value::as_object_mut) {
            match value.get("sidecarRecents") {
                Some(Value::Object(map)) => {
                    state.insert("sidecarRecents".into(), Value::Object(map.clone()));
                }
                None | Some(Value::Null) => {
                    state.remove("sidecarRecents");
                }
                Some(_) => {}
            }
            self.revision += 1;
        }
        self.invalidate_from_sse(Owner::State);
    }

    pub(in crate::settings) fn multi_backend(&self) -> bool {
        match self
            .saved(Owner::Config)
            .and_then(|config| config.get("settings"))
            .and_then(|settings| settings.get("multiBackend"))
        {
            None => true,
            Some(serde_json::Value::Bool(enabled)) => *enabled,
            Some(_) => false,
        }
    }

    fn matches_remote_servers_owner(&self, owner: &str) -> bool {
        !self.authentication_required
            && self
                .backend
                .as_ref()
                .is_some_and(|backend| backend.client_id == owner)
    }

    pub(in crate::settings) fn apply_remote_servers_snapshot(&mut self, value: serde_json::Value) {
        self.state.apply_authoritative_mutation_snapshot(value);
        self.revision += 1;
        for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn apply_remote_servers_snapshot_for_owner(
        &mut self,
        owner: &str,
        value: serde_json::Value,
    ) {
        if self.matches_remote_servers_owner(owner) {
            self.apply_remote_servers_snapshot(value);
        }
    }

    pub(in crate::settings) fn invalidate_remote_servers(&mut self) {
        self.state.invalidate_authoritative();
        for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn invalidate_remote_servers_for_owner(&mut self, owner: &str) {
        if self.matches_remote_servers_owner(owner) {
            self.invalidate_remote_servers();
        }
    }

    pub(in crate::settings) fn remote_servers(
        &self,
    ) -> Vec<codenomad_client::settings::servers::RemoteServerProfile> {
        self.saved(Owner::State).map_or_else(Vec::new, |state| {
            codenomad_client::settings::servers::parse_profiles(state)
        })
    }
}
