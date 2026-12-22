use super::{Display, RENDER_INTERVAL};
use crate::State;

pub(in crate::chat) fn message_header_focus_owner(key: &str) -> Option<&str> {
    if let Some(rest) = key.strip_prefix("message-actions-") {
        return Some(rest.strip_suffix(":trigger").unwrap_or(rest));
    }
    key.strip_prefix("copy-message-")
        .or_else(|| key.strip_prefix("speak-message-"))
        .or_else(|| key.strip_prefix("fork-message-"))
        .or_else(|| key.strip_prefix("revert-message-"))
        .or_else(|| key.strip_prefix("prune-message-"))
}

fn transcript_action_owner(key: Option<&str>) -> Option<&str> {
    let key = key?;
    if let Some(rest) = super::super::queue::focused_action_owner(key) {
        return Some(rest);
    }
    if let Some(rest) = message_header_focus_owner(key) {
        return Some(rest);
    }
    if let Some(rest) = key
        .strip_prefix("toggle-card-reasoning-")
        .or_else(|| key.strip_prefix("toggle-reasoning-"))
        .or_else(|| key.strip_prefix("copy-reasoning-"))
        .or_else(|| key.strip_prefix("delete-reasoning-"))
    {
        return Some(rest);
    }
    if let Some(rest) = key
        .strip_prefix("toggle-group-")
        .or_else(|| key.strip_prefix("background-group-"))
        .or_else(|| key.strip_prefix("delete-group-"))
    {
        return Some(rest);
    }
    if let Some(rest) = key.strip_prefix("toggle-") {
        return Some(rest.strip_suffix("-tool_input").unwrap_or(rest));
    }
    if let Some(rest) = key
        .strip_prefix("goto-")
        .or_else(|| key.strip_prefix("background-"))
        .or_else(|| key.strip_prefix("header-input-"))
        .or_else(|| key.strip_prefix("delete-"))
    {
        return Some(rest);
    }
    if let Some(rest) = key.strip_prefix("copy-") {
        return rest.strip_suffix("-output");
    }
    key.strip_suffix("-wrap")
}

impl Display {
    pub(in crate::chat) fn live_ansi(
        &self,
        key: &str,
        source: &str,
        wrap: bool,
        query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
    ) -> rune::El {
        let mut cache = self.live_ansi.borrow_mut();
        let prior = cache
            .iter()
            .position(|(id, _)| id == key)
            .and_then(|index| cache.remove(index));
        if source.len() > 256 * 1024 {
            return rune_theme_codenomad::ansi::search_code(source, wrap, query);
        }
        let (id, mut stream) = prior.unwrap_or_else(|| (key.into(), Default::default()));
        let output = stream.code(source, wrap, query);
        if cache.len() == 8 {
            cache.pop_front();
        }
        cache.push_back((id, stream));
        output
    }

    pub fn stream_version(&self) -> u64 {
        self.stream.version
    }

    pub(in crate::chat) fn note_throttled_stream_delta(&mut self) {
        self.stream.pending = true;
    }

    pub(in crate::chat) fn stream_throttle_active(&self, now: Option<f64>) -> bool {
        self.stream.due > 0.0 && now.is_none_or(|t| t < self.stream.due)
    }

    pub(in crate::chat) fn reset_stream_throttle(&mut self) {
        self.stream.due = 0.0;
        self.stream.pending = false;
    }

    pub fn poll(s: &mut State, changed: bool, now: f64, tx: &mut rune::Tx) -> bool {
        let next_focus = tx.focused().map(str::to_owned);
        let mut focus_changed = false;
        if s.transcript_display.focused_key != next_focus {
            let owner_changed =
                transcript_action_owner(s.transcript_display.focused_key.as_deref())
                    != transcript_action_owner(next_focus.as_deref());
            s.transcript_display.focused_key = next_focus;
            if s.transcript_display.task_focus_pinned.replace(false) || owner_changed {
                s.revision += 1;
                focus_changed = true;
            }
        }
        let clock = if !s.history_detached
            && matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
        {
            let bounds = s.tool_diff_preferences.history_bounds.get();
            s.transcript_display.tool_clock.poll(now, bounds, tx)
        } else {
            s.transcript_display.tool_clock.pause();
            false
        };
        let timeline = crate::timeline::poll(s, tx)
            | crate::timeline::search::poll(s, now, tx)
            | super::super::tools::children::Children::poll_actions(s, tx)
            | super::super::tools::live_shell::LiveShells::poll(s, now, tx)
            | super::super::links::bare_paths::poll(s, now, tx)
            | clock;
        let dirty = timeline | focus_changed | s.transcript_display.pictures.poll_zoom(now, tx);
        #[cfg(target_arch = "wasm32")]
        let dirty = if s.transcript_display.diffs.sync_renderers() {
            s.revision += 1;
            true
        } else {
            dirty
        };
        if changed {
            s.transcript_display.stream.pending |=
                s.messages.iter().enumerate().rev().any(|(index, row)| {
                    !row.completed
                        && row.parts.iter().enumerate().any(|(part_index, part)| {
                            matches!(part, crate::content::Part::Text(t)
                            if t.provenance != crate::content::TextProvenance::Closed
                                && super::super::transcript::paints_part(s, index, part_index)
                                && super::super::document::exceeds_units(
                                    &t.text,
                                    super::super::document::TOOL_LIMIT,
                                ))
                                || matches!(part, crate::content::Part::Reasoning(t)
                                if t.provenance != crate::content::TextProvenance::Closed
                                    && t.units > super::super::document::TOOL_LIMIT
                                    && super::super::transcript::reasoning_body_visible(
                                        s, index, part_index,
                                    ))
                        })
                });
        }
        let stream = &mut s.transcript_display.stream;
        if !stream.pending {
            return dirty;
        }
        if now < stream.due {
            tx.wake_at(stream.due);
            return dirty;
        }
        stream.pending = false;
        stream.due = now + RENDER_INTERVAL;
        stream.version += 1;
        s.transcript_display.note_in_place_row_update();
        s.transcript_display.note_group_neutral_delta();
        s.transcript_display
            .reading_mut()
            .note_content_layout_change();
        s.revision += 1;
        true
    }
}
