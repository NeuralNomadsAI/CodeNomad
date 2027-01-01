use super::{Display, SessionDisplay, StreamRender};
use std::collections::HashSet;

impl SessionDisplay {
    fn task_anchors_bytes(&self) -> usize {
        self.task_anchors
            .iter()
            .fold(0usize, |total, (key, state)| {
                total
                    .saturating_add(key.len())
                    .saturating_add(state.visible.iter().map(String::len).sum::<usize>())
                    .saturating_add(state.selected.iter().map(String::len).sum::<usize>())
            })
    }

    fn retained_bytes(&self) -> usize {
        let keys_len = |set: &HashSet<String>| set.iter().map(String::len).sum::<usize>();
        let map_keys_len =
            |keys: usize, bytes: usize| keys.saturating_mul(32).saturating_add(bytes);
        let mut total = keys_len(&self.toggled)
            .saturating_add(map_keys_len(
                self.expansion.len(),
                self.expansion.keys().map(String::len).sum(),
            ))
            .saturating_add(keys_len(&self.group_search_collapsed.1))
            .saturating_add(map_keys_len(
                self.revealed.len(),
                self.revealed.keys().map(String::len).sum(),
            ))
            .saturating_add(map_keys_len(
                self.task_revealed.len(),
                self.task_revealed.keys().map(String::len).sum(),
            ))
            .saturating_add(map_keys_len(
                self.task_mount_gen.len(),
                self.task_mount_gen.keys().map(String::len).sum(),
            ))
            .saturating_add(self.search_revealed.iter().map(String::len).sum::<usize>())
            .saturating_add(keys_len(&self.compact_diffs.1))
            .saturating_add(self.task_anchors_bytes());
        for (key, set) in &self.unwrapped {
            total = total
                .saturating_add(key.len())
                .saturating_add(set.len().saturating_mul(size_of::<usize>()));
        }
        for (key, set) in &self.diagram_sources {
            total = total
                .saturating_add(key.len())
                .saturating_add(set.len().saturating_mul(size_of::<usize>()));
        }
        total
    }
}

impl Display {
    pub(crate) fn evictable_rendered_bytes(&self, active_outline_ptr: Option<usize>) -> usize {
        let live_ansi: usize = self
            .live_ansi
            .borrow()
            .iter()
            .map(|(key, _)| key.len().saturating_add(1024))
            .sum();
        self.diffs
            .retained_bytes()
            .saturating_add(self.pictures.retained_bytes())
            .saturating_add(self.children.retained_bytes())
            .saturating_add(self.task_deliveries.borrow().retained_bytes())
            .saturating_add(live_ansi)
            .saturating_add(self.live_shells.retained_bytes())
            .saturating_add(self.active.task_anchors_bytes())
            .saturating_add(self.saved_sessions_bytes())
            .saturating_add(self.timeline.evictable_outline_bytes(active_outline_ptr))
    }

    pub(crate) fn retained_bytes(
        &self,
        seen_outlines: &mut std::collections::HashSet<usize>,
    ) -> usize {
        let live_ansi: usize = self
            .live_ansi
            .borrow()
            .iter()
            .map(|(key, _)| key.len().saturating_add(1024))
            .sum();
        self.diffs
            .retained_bytes()
            .saturating_add(self.pictures.retained_bytes())
            .saturating_add(self.children.retained_bytes())
            .saturating_add(self.task_deliveries.borrow().retained_bytes())
            .saturating_add(live_ansi)
            .saturating_add(self.live_shells.retained_bytes())
            .saturating_add(self.active.retained_bytes())
            .saturating_add(self.saved_sessions_bytes())
            .saturating_add(self.timeline.outline_retained_bytes(seen_outlines))
    }

    pub(crate) fn saved_sessions_bytes(&self) -> usize {
        self.saved
            .iter()
            .map(|(id, session)| id.len().saturating_add(session.retained_bytes()))
            .sum()
    }

    pub(crate) fn evict_inactive_sessions(&mut self) -> usize {
        let freed = self.saved_sessions_bytes();
        self.saved.clear();
        freed
    }

    pub(crate) fn evict_rendered(&mut self) {
        self.suspend_rendered();
        self.receipts.clear();
        self.saved.clear();
        self.timeline.evict_inactive_outline();
    }

    pub(crate) fn trim_offscreen_pictures(&mut self, bounds: [f32; 4]) -> bool {
        let view = (bounds[2] > 0.0 && bounds[3] > 0.0).then_some((&self.tool_clock, bounds));
        self.pictures.trim_offscreen_decoded(view)
    }

    pub(in crate::chat) fn suspend_rendered(&mut self) {
        self.suspend_rendered_inner(false);
    }

    pub(in crate::chat) fn suspend_rendered_unbound(&mut self) {
        self.suspend_rendered_inner(true);
    }

    fn suspend_rendered_inner(&mut self, unbind_pictures: bool) {
        self.messages.suspend();
        self.queue.suspend();
        self.diffs = Default::default();
        self.stream = StreamRender::default();
        self.live_ansi.get_mut().clear();
        self.live_shells.clear();
        self.children.clear();
        self.task_deliveries.get_mut().clear();
        self.tool_clock.reset();
        self.usage_family.close();
        if unbind_pictures {
            self.pictures.unbind();
        } else {
            self.pictures.clear();
        }
        self.receipts.suspend();
        self.active.task_anchors.clear();
        self.focused_key = None;
        self.task_focus_pinned.set(false);
        self.groups_cache.get_mut().take();
        self.local_images_cache.get_mut().clear();
        self.bare_paths.get_mut().clear();
        self.window_measure_cache.get_mut().clear();
        self.session_candidates_revision = self.session_candidates_revision.wrapping_add(1);
        self.non_append_content_revision = self.non_append_content_revision.wrapping_add(1);
    }

    pub(crate) fn reading_mut(&mut self) -> &mut super::super::reading::Reading {
        &mut self.active.reading
    }

    pub(crate) fn reading(&self) -> &super::super::reading::Reading {
        &self.active.reading
    }

    #[cfg(test)]
    pub(crate) fn clear_passive_observers(&mut self) {
        self.children.clear();
        self.pictures.clear();
        self.tool_clock.reset();
        self.live_shells.clear();
    }

    #[cfg(test)]
    pub(crate) fn passive_observer_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.children.entry_count(),
            self.pictures.image_count(),
            self.tool_clock.visible_count(),
            self.tool_clock.shown_count(),
        )
    }

    pub(crate) fn scope(&self) -> Option<(&str, &str, &str)> {
        self.workspace
            .as_ref()
            .filter(|_| !self.session.is_empty())
            .map(|(server, workspace)| (server.as_str(), workspace.as_str(), self.session.as_str()))
    }

    pub(crate) fn clear_session(&mut self, forget: bool) {
        let previous = std::mem::take(&mut self.session);
        let prev_active = std::mem::take(&mut self.active);
        if !previous.is_empty() {
            if forget {
                self.saved.remove(&previous);
            } else {
                self.saved.insert(previous, prev_active);
            }
        }
        self.messages = Default::default();
        self.queue = Default::default();
        self.timeline = Default::default();
        self.search_highlight = None;
        self.stream = StreamRender::default();
        self.live_ansi.get_mut().clear();
        self.live_shells.clear();
        self.children.clear();
        self.task_deliveries.get_mut().clear();
        self.tool_clock.reset();
        self.usage_family = Default::default();
        self.pictures.unbind();
        self.receipts.clear();
        self.diffs = Default::default();
        self.focused_key = None;
        self.task_focus_pinned.set(false);
        self.groups_cache.get_mut().take();
        self.local_images_cache.get_mut().clear();
        self.bare_paths.get_mut().clear();
        self.window_measure_cache.get_mut().clear();
        self.session_candidates_revision = self.session_candidates_revision.wrapping_add(1);
        self.non_append_content_revision = self.non_append_content_revision.wrapping_add(1);
    }

    /// Binds the conversation's folder opened again under a new workspace: what the reader sees,
    /// its place and open blocks, stays.
    pub(crate) fn bind_reopened(&mut self, server: &str, workspace: &str, session: &str) {
        let view = std::mem::take(&mut self.active);
        let mut former = std::mem::take(&mut self.timeline);
        let selected = std::mem::take(&mut self.selection_scope);
        self.bind(server, workspace, session);
        self.selection_scope = selected;
        self.active = view;
        self.timeline.carry_search(&mut former);
    }

    pub fn bind(&mut self, server: &str, workspace: &str, session: &str) {
        if !self
            .workspace
            .as_ref()
            .is_some_and(|(a, b)| a == server && b == workspace)
        {
            *self = Self {
                workspace: Some((server.into(), workspace.into())),
                session: session.into(),
                ..Self::default()
            };
        } else if self.session != session {
            self.messages = Default::default();
            self.queue = Default::default();
            self.timeline = Default::default();
            self.search_highlight = None;
            let mut next = self.saved.remove(session).unwrap_or_default();
            next.reading.clear_row_guard();
            let previous = std::mem::replace(&mut self.session, session.into());
            let mut prev_active = std::mem::replace(&mut self.active, next);
            if !previous.is_empty() {
                prev_active.reading.clear_row_guard();
                self.saved.insert(previous, prev_active);
            }
            self.stream = StreamRender::default();
            self.live_ansi.get_mut().clear();
            self.live_shells.clear();
            self.children.clear();
            self.task_deliveries.get_mut().clear();
            self.tool_clock.reset();
            self.usage_family.close();
            self.pictures.unbind();
            self.receipts.clear();
            self.diffs = Default::default();
            self.focused_key = None;
            self.task_focus_pinned.set(false);
            self.groups_cache.get_mut().take();
            self.local_images_cache.get_mut().clear();
            self.bare_paths.get_mut().clear();
            self.window_measure_cache.get_mut().clear();
            self.session_candidates_revision = self.session_candidates_revision.wrapping_add(1);
            self.non_append_content_revision = self.non_append_content_revision.wrapping_add(1);
        }
    }

    pub(in crate::chat) fn note_in_place_row_update(&mut self) {
        self.in_place_row_updates = self.in_place_row_updates.wrapping_add(1);
    }

    pub(in crate::chat) fn note_group_neutral_delta(&mut self) {
        self.in_place_group_neutral_deltas = self.in_place_group_neutral_deltas.wrapping_add(1);
    }

    pub(in crate::chat) fn groups_revision(&self, revision: u64) -> u64 {
        revision.wrapping_sub(self.in_place_group_neutral_deltas)
    }

    pub(crate) fn note_session_candidates_changed(&mut self) {
        self.session_candidates_revision = self.session_candidates_revision.wrapping_add(1);
        self.non_append_content_revision = self.non_append_content_revision.wrapping_add(1);
        self.local_images_cache.get_mut().invalidate_session();
    }

    pub(in crate::chat) fn session_candidates_revision(&self) -> u64 {
        self.session_candidates_revision
    }

    pub(in crate::chat) fn note_non_append_content_change(&mut self) {
        self.non_append_content_revision = self.non_append_content_revision.wrapping_add(1);
    }

    pub(in crate::chat) fn non_append_content_revision(&self) -> u64 {
        self.non_append_content_revision
    }

    pub(in crate::chat) fn row_keys_version(
        &self,
        revision: u64,
        visible_len: usize,
        pending_len: usize,
        scope: &std::rc::Rc<()>,
    ) -> (usize, usize, u64, usize) {
        (
            visible_len,
            pending_len,
            revision.wrapping_sub(self.in_place_row_updates),
            std::rc::Rc::as_ptr(scope) as usize,
        )
    }
}
