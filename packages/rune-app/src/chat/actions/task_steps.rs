use super::{Display, TaskStepsState};
use crate::State;

const TASK_ANCHOR_LIMIT: usize = 64;

impl Display {
    pub(in crate::chat) fn focused_key(&self) -> Option<&str> {
        self.focused_key.as_deref()
    }

    pub(in crate::chat) fn mark_task_focus_pinned(&self) {
        self.task_focus_pinned.set(true);
    }

    pub(in crate::chat) fn task_anchors(&self, key: &str) -> &[String] {
        self.active
            .task_anchors
            .iter()
            .find(|(id, _)| id == key)
            .filter(|(_, state)| !state.at_bottom)
            .map_or(&[], |(_, state)| state.visible.as_slice())
    }

    pub(in crate::chat) fn task_selected(&self, key: &str) -> &[String] {
        self.active
            .task_anchors
            .iter()
            .find(|(id, _)| id == key)
            .map_or(&[], |(_, state)| state.selected.as_slice())
    }

    pub(in crate::chat) fn task_revealed(&self, key: &str) -> usize {
        self.active.task_revealed.get(key).copied().unwrap_or(0)
    }

    pub(in crate::chat) fn task_mount_gen(&self, key: &str) -> u64 {
        self.active.task_mount_gen.get(key).copied().unwrap_or(0)
    }

    pub(in crate::chat) fn set_task_visible(&mut self, key: &str, visible: Vec<String>) {
        let state = self.task_steps_entry(key);
        state.visible = visible;
    }

    pub(in crate::chat) fn set_task_selected(&mut self, key: &str, selected: Vec<String>) -> bool {
        if !selected.is_empty() {
            let child_marker = format!("{key}-");
            for (other_key, other) in &mut self.active.task_anchors {
                if other_key != key
                    && !other_key.contains(&child_marker)
                    && !key.contains(&format!("{other_key}-"))
                {
                    other.selected.clear();
                }
            }
        }
        let state = self.task_steps_entry(key);
        let released = !state.selected.is_empty() && selected.is_empty() && state.at_bottom;
        state.selected = selected;
        released
    }

    pub(in crate::chat) fn set_task_at_bottom(&mut self, key: &str, at_bottom: bool) -> bool {
        let state = self.task_steps_entry(key);
        let returned_to_bottom = !state.at_bottom && at_bottom;
        state.at_bottom = at_bottom;
        returned_to_bottom
    }

    pub(in crate::chat) fn reveal_task_at_least(s: &mut State, key: &str, count: usize) {
        let entry = s
            .transcript_display
            .active
            .task_revealed
            .entry(key.into())
            .or_default();
        *entry = (*entry).max(count);
        s.revision += 1;
    }

    fn task_steps_entry(&mut self, key: &str) -> &mut TaskStepsState {
        if let Some(pos) = self
            .active
            .task_anchors
            .iter()
            .position(|(id, _)| id == key)
        {
            if let Some(entry) = self.active.task_anchors.remove(pos) {
                self.active.task_anchors.push_back(entry);
            }
        } else {
            if self.active.task_anchors.len() >= TASK_ANCHOR_LIMIT {
                let evict = self
                    .active
                    .task_anchors
                    .iter()
                    .position(|(_, state)| state.selected.is_empty())
                    .unwrap_or(0);
                self.active.task_anchors.remove(evict);
            }
            self.active
                .task_anchors
                .push_back((key.into(), TaskStepsState::default()));
        }
        &mut self
            .active
            .task_anchors
            .back_mut()
            .expect("entry pushed above")
            .1
    }

    pub(in crate::chat) fn clear_step_anchors(&mut self, prefix: &str) {
        let nested = format!("{prefix}-");
        let pane = format!("{prefix}-task-steps");
        let pane_nested = format!("{pane}-");
        self.active.task_anchors.retain(|(key, _)| {
            key != prefix
                && !key.starts_with(&nested)
                && key != &pane
                && !key.contains(&pane_nested)
        });
        let mount_gen = self.active.task_mount_gen.entry(pane.clone()).or_default();
        *mount_gen = mount_gen.wrapping_add(1);
        if self
            .focused_key
            .as_deref()
            .is_some_and(|key| key.contains(&pane_nested) || key.ends_with(&pane))
        {
            self.focused_key = None;
            self.task_focus_pinned.set(false);
        }
    }
}
