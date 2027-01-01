use super::Display;
use crate::State;
use std::collections::{BTreeMap, BTreeSet, HashMap};

impl Display {
    pub(crate) fn mark_search_revealed(&mut self, key: &str) {
        if key.is_empty() {
            return;
        }
        let entries = &mut self.active.search_revealed;
        if let Some(pos) = entries.iter().position(|existing| existing == key) {
            entries.remove(pos);
        } else if entries.len() >= 64 {
            entries.pop_front();
        }
        entries.push_back(key.into());
    }

    pub(in crate::chat) fn search_revealed(&self, key: &str) -> bool {
        self.active
            .search_revealed
            .iter()
            .any(|existing| existing == key)
    }

    pub fn toggled(&self, key: &str) -> bool {
        self.active.toggled.contains(key)
    }

    pub(crate) fn expanded(&self, key: &str, default: bool) -> bool {
        self.active
            .expansion
            .get(key)
            .map_or(default, |(_, expanded)| *expanded)
    }

    pub(in crate::chat) fn group_expanded(&self, keys: &[String]) -> Option<bool> {
        keys.iter()
            .flat_map(|key| {
                let direct = self.active.expansion.get(key).copied();
                let member = key
                    .strip_prefix("group-")
                    .and_then(|member| self.active.expansion.get(member).copied())
                    .filter(|(_, expanded)| *expanded);
                [direct, member].into_iter().flatten()
            })
            .max_by_key(|(serial, _)| *serial)
            .map(|(_, expanded)| expanded)
    }

    pub(in crate::chat) fn set_expanded(s: &mut State, key: &str, expanded: bool) {
        if key.starts_with("tool-") {
            crate::timeline::structure_changed(s);
        }
        let pin_group = (!expanded && key.starts_with("tool-"))
            .then(|| {
                let groups = super::super::tool_groups::Groups::project(s);
                let keys = groups.tool_group_keys_for(key)?;
                (s.transcript_display.group_expanded(keys) == Some(true)).then(|| keys.to_vec())
            })
            .flatten();
        let active = &mut s.transcript_display.active;
        active.expansion_serial = active.expansion_serial.wrapping_add(1);
        let serial = active.expansion_serial;
        active.expansion.insert(key.into(), (serial, expanded));
        if let Some(keys) = pin_group {
            let default_expanded =
                crate::settings::transcript_mode(s, crate::settings::TranscriptRow::Groups)
                    == "expanded";
            if !s
                .transcript_display
                .group_expanded(&keys)
                .unwrap_or(default_expanded)
            {
                let active = &mut s.transcript_display.active;
                for group_key in keys {
                    active.expansion.insert(group_key, (serial, true));
                }
            }
        }
        s.revision += 1;
        crate::chat::reader::arm_backfill(s, true);
    }

    pub(in crate::chat) fn set_group_expanded(s: &mut State, keys: &[String], expanded: bool) {
        crate::timeline::structure_changed(s);
        let active = &mut s.transcript_display.active;
        active.expansion_serial = active.expansion_serial.wrapping_add(1);
        let serial = active.expansion_serial;
        for key in keys {
            active.expansion.insert(key.clone(), (serial, expanded));
        }
        s.revision += 1;
        crate::chat::reader::arm_backfill(s, true);
    }

    pub(in crate::chat) fn group_search_collapsed(&self, search_id: u64, keys: &[String]) -> bool {
        let (id, collapsed) = &self.active.group_search_collapsed;
        search_id != 0 && *id == search_id && keys.iter().any(|key| collapsed.contains(key))
    }

    pub(in crate::chat) fn set_group_search_collapsed(
        s: &mut State,
        search_id: u64,
        keys: &[String],
        collapsed: bool,
    ) {
        crate::timeline::structure_changed(s);
        let entry = &mut s.transcript_display.active.group_search_collapsed;
        if entry.0 != search_id {
            entry.0 = search_id;
            entry.1.clear();
        }
        if collapsed {
            for key in keys {
                entry.1.insert(key.clone());
            }
        } else {
            for key in keys {
                entry.1.remove(key);
            }
        }
        s.revision += 1;
        crate::chat::reader::arm_backfill(s, true);
    }

    pub(in crate::chat) fn card_search_expanded(
        &self,
        search_id: u64,
        key: &str,
        default: bool,
    ) -> bool {
        if search_id != 0 && self.active.execute_search.0 == search_id {
            self.active
                .execute_search
                .1
                .get(key)
                .copied()
                .unwrap_or(default)
        } else {
            default
        }
    }

    pub(in crate::chat) fn set_card_search_expanded(
        s: &mut State,
        search_id: u64,
        key: &str,
        expanded: bool,
    ) {
        let state = &mut s.transcript_display.active.execute_search;
        if state.0 != search_id {
            state.0 = search_id;
            state.1.clear();
        }
        state.1.insert(key.into(), expanded);
        s.revision += 1;
    }

    pub(in crate::chat) fn execute_search_expanded(
        &self,
        search_id: u64,
        key: &str,
        default: bool,
    ) -> bool {
        self.card_search_expanded(search_id, key, default)
    }

    pub(in crate::chat) fn set_execute_search_expanded(
        s: &mut State,
        search_id: u64,
        key: &str,
        expanded: bool,
    ) {
        Self::set_card_search_expanded(s, search_id, key, expanded);
    }

    pub(in crate::chat) fn compact_split(&self, epoch: u64, key: &str) -> bool {
        self.active.compact_diffs.0 == epoch && self.active.compact_diffs.1.contains(key)
    }

    pub(in crate::chat) fn set_compact_split(&mut self, epoch: u64, key: &str, split: bool) {
        let (current, cards) = &mut self.active.compact_diffs;
        if *current != epoch {
            cards.clear();
            *current = epoch;
        }
        if split {
            cards.insert(key.into());
        } else {
            cards.remove(key);
        }
    }

    pub(in crate::chat) fn sync_diff_modes(
        &mut self,
        epoch: u64,
        mode: impl Fn(bool) -> rune_theme_codenomad::git_diff::DiffMode,
    ) {
        let (current, cards) = &self.active.compact_diffs;
        self.diffs
            .sync(|key| mode(*current == epoch && cards.contains(key)));
    }

    pub fn steps(&self, key: &str) -> usize {
        self.active.revealed.get(key).copied().unwrap_or_default()
    }

    pub(in crate::chat) fn revealed_revision(&self) -> u64 {
        self.active.revealed_revision
    }

    pub fn unwrapped(&self, key: &str) -> BTreeSet<usize> {
        self.active.unwrapped.get(key).cloned().unwrap_or_default()
    }

    pub fn toggle_code(s: &mut State, key: &str, index: usize) {
        toggle_index(&mut s.transcript_display.active.unwrapped, key, index);
        s.revision += 1;
    }

    pub(in crate::chat) fn diagram_sources(&self, key: &str) -> BTreeSet<usize> {
        self.active
            .diagram_sources
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    pub(in crate::chat) fn toggle_diagram_source(s: &mut State, key: &str, index: usize) {
        toggle_index(&mut s.transcript_display.active.diagram_sources, key, index);
        s.revision += 1;
    }

    pub(in crate::chat) fn diagram_search_overrides(
        &self,
        search_id: u64,
        key: &str,
    ) -> BTreeMap<usize, bool> {
        if search_id == 0 || self.active.diagram_search.0 != search_id {
            return BTreeMap::new();
        }
        self.active
            .diagram_search
            .1
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    pub(in crate::chat) fn set_diagram_search_override(
        s: &mut State,
        search_id: u64,
        key: &str,
        index: usize,
        source_only: bool,
    ) {
        let entry = &mut s.transcript_display.active.diagram_search;
        if entry.0 != search_id {
            entry.0 = search_id;
            entry.1.clear();
        }
        entry
            .1
            .entry(key.into())
            .or_default()
            .insert(index, source_only);
        s.revision += 1;
    }

    pub fn toggle(s: &mut State, key: &str) {
        let toggled = &mut s.transcript_display.active.toggled;
        if !toggled.remove(key) {
            toggled.insert(key.into());
        }
        s.revision += 1;
    }

    pub fn reveal_next(s: &mut State, key: &str) {
        let steps = s
            .transcript_display
            .active
            .revealed
            .entry(key.into())
            .or_default();
        *steps = steps.saturating_add(1);
        s.transcript_display.active.revealed_revision = s
            .transcript_display
            .active
            .revealed_revision
            .wrapping_add(1);
        if key.starts_with("parts-gap-") {
            crate::timeline::structure_changed(s);
        }
        s.revision += 1;
    }

    pub(crate) fn reveal_parts(&mut self, id: &str, steps: usize, revision: &mut u64) {
        let gap = format!("parts-gap-{id}");
        while self.steps(&gap) < steps {
            let revealed = self.active.revealed.entry(gap.clone()).or_default();
            *revealed = revealed.saturating_add(1);
            self.active.revealed_revision = self.active.revealed_revision.wrapping_add(1);
            self.timeline.mark_structure_changed();
            *revision += 1;
        }
    }
}

fn toggle_index(groups: &mut HashMap<String, BTreeSet<usize>>, key: &str, index: usize) {
    let indices = groups.entry(key.into()).or_default();
    if !indices.remove(&index) {
        indices.insert(index);
    }
}
