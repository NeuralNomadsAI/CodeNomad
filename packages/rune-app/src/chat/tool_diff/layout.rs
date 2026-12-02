use super::preferences::{Preferences, valid_extent};
use crate::State;
use rune::Tx;

impl Preferences {
    pub(crate) fn stack_layout(
        s: &mut State,
        [_, _, w, h]: [f32; 4],
        scroll_stack: bool,
        tx: &mut Tx,
    ) {
        if !valid_extent(w, h) {
            tx.live_only();
            return;
        }
        let p = &mut s.tool_diff_preferences;
        let [prev_w, prev_h] = p.stack_size;
        if (prev_w - w).abs() <= 0.5 && (prev_h - h).abs() <= 0.5 {
            if p.reveal_composer_if_needed(scroll_stack, s.draft.focused) {
                p.arm_composer_caret_reveal();
                s.revision += 1;
                tx.instant();
                tx.scroll_into_view("composer");
                return;
            }
            tx.live_only();
            return;
        }
        p.stack_size = [w, h];
        let shrank_h = prev_h > 0.0 && h < prev_h - 0.5;
        let shrank_w = prev_w > 0.0 && w < prev_w - 0.5;
        let changed_w = prev_w > 0.0 && (w - prev_w).abs() > 0.5;
        if (shrank_h || changed_w) && s.draft.focused {
            if scroll_stack {
                p.stack_scrolled = true;
                // Keep armed after width changes so composer_layout re-reveals if wrapped dock
                // chrome changes height on the following commit.
                p.reveal_focused_composer = changed_w;
                p.arm_composer_caret_reveal();
                s.revision += 1;
                tx.instant();
                tx.scroll_into_view("composer");
            } else if shrank_h || shrank_w {
                p.stack_scrolled = false;
                p.reveal_focused_composer = true;
                s.revision += 1;
            } else {
                p.stack_scrolled = false;
                tx.live_only();
            }
            return;
        }
        if shrank_h || changed_w {
            p.stack_scrolled = scroll_stack;
            if let Some((field_key, inner_scroll)) = Self::focused_agent_control(s) {
                tx.instant();
                tx.scroll_into_view(field_key);
                if scroll_stack && let Some(scroll_key) = inner_scroll {
                    tx.scroll_into_view(scroll_key);
                }
                return;
            }
        }
        let p = &mut s.tool_diff_preferences;
        if h > prev_h + 0.5 && w >= prev_w - 0.5 {
            p.reveal_focused_composer = false;
        }
        if p.reveal_composer_if_needed(scroll_stack, s.draft.focused) {
            p.arm_composer_caret_reveal();
            s.revision += 1;
            tx.instant();
            tx.scroll_into_view("composer");
            return;
        }
        tx.live_only();
    }

    pub(crate) fn pending_content_layout(s: &mut State, [_, _, w, h]: [f32; 4], tx: &mut Tx) {
        if !valid_extent(w, h) {
            tx.live_only();
            return;
        }
        let p = &mut s.tool_diff_preferences;
        let [prev_w, prev_h] = p.pending_content_size;
        p.pending_content_size = [w, h];
        let resized = valid_extent(prev_w, prev_h);
        if resized && (h < prev_h - 0.5 || (w - prev_w).abs() > 0.5) {
            let stack_scrolled = p.stack_scrolled;
            if let Some((field_key, inner_scroll)) = Self::focused_agent_control(s) {
                tx.instant();
                tx.scroll_into_view(field_key);
                if stack_scrolled && let Some(scroll_key) = inner_scroll {
                    tx.scroll_into_view(scroll_key);
                }
                return;
            }
        }
        tx.live_only();
    }

    pub(crate) fn pending_fields_layout(s: &mut State, [_, _, w, h]: [f32; 4], tx: &mut Tx) {
        if !valid_extent(w, h) {
            tx.live_only();
            return;
        }
        let p = &mut s.tool_diff_preferences;
        let [prev_w, prev_h] = p.pending_fields_size;
        p.pending_fields_size = [w, h];
        let resized = valid_extent(prev_w, prev_h);
        if resized && ((h - prev_h).abs() > 0.5 || (w - prev_w).abs() > 0.5) {
            let stack_scrolled = p.stack_scrolled;
            if let Some((field_key, inner_scroll)) = Self::focused_agent_control(s) {
                tx.instant();
                tx.scroll_into_view(field_key);
                if stack_scrolled && let Some(scroll_key) = inner_scroll {
                    tx.scroll_into_view(scroll_key);
                }
                return;
            }
        }
        tx.live_only();
    }

    pub(crate) fn agent_panel_layout(
        s: &mut State,
        [_, _, w, h]: [f32; 4],
        scroll_stack: bool,
        tx: &mut Tx,
    ) {
        if !valid_extent(w, h) {
            tx.live_only();
            return;
        }
        let multi_pending = s.agent.as_ref().is_some_and(|a| a.ids().len() > 1);
        let p = &mut s.tool_diff_preferences;
        let prev_h = p.agent_panel_height;
        let prev_multi = p.multi_pending;
        p.agent_panel_height = h;
        p.multi_pending = multi_pending;
        let height_changed = prev_h > 0.0 && (h - prev_h).abs() > 0.5;
        let nav_changed = prev_h > 0.0 && multi_pending != prev_multi;
        if (height_changed || nav_changed) && scroll_stack {
            if s.draft.focused {
                p.stack_scrolled = true;
                p.reveal_focused_composer = false;
                p.arm_composer_caret_reveal();
                s.revision += 1;
                tx.instant();
                tx.scroll_into_view("composer");
                return;
            }
            if let Some((field_key, inner_scroll)) = Self::focused_agent_control(s) {
                tx.instant();
                tx.scroll_into_view(field_key);
                if let Some(scroll_key) = inner_scroll {
                    tx.scroll_into_view(scroll_key);
                }
                return;
            }
        }
        tx.live_only();
    }

    pub(crate) fn composer_layout(s: &mut State, scroll_stack: bool, tx: &mut Tx) {
        let p = &mut s.tool_diff_preferences;
        let error_changed = s.attachments.error != p.attachment_error_shown;
        p.attachment_error_shown = s.attachments.error;
        if error_changed && scroll_stack && s.draft.focused {
            p.reveal_focused_composer = true;
        }
        if p.reveal_composer_if_needed(scroll_stack, s.draft.focused) {
            p.arm_composer_caret_reveal();
            s.revision += 1;
            tx.instant();
            tx.scroll_into_view("composer");
            return;
        }
        tx.live_only();
    }

    pub(crate) fn composer_field_layout(s: &mut State, [_, _, w, h]: [f32; 4], tx: &mut Tx) {
        if !valid_extent(w, h) {
            tx.live_only();
            return;
        }
        let p = &mut s.tool_diff_preferences;
        let [prev_w, prev_h] = p.composer_field_size;
        p.composer_field_size = [w, h];
        if !s.draft.focused {
            p.reveal_composer_caret = false;
            p.follow_stack_caret.set(None);
            tx.live_only();
            return;
        }
        let resized = valid_extent(prev_w, prev_h);
        if resized && (h < prev_h - 0.5 || (w - prev_w).abs() > 0.5) {
            p.arm_composer_caret_reveal();
            s.revision += 1;
            return;
        }
        tx.live_only();
    }

    pub(crate) fn history_layout(
        s: &mut State,
        [_, _, w, h]: [f32; 4],
        scroll_stack: bool,
        tx: &mut Tx,
    ) {
        let p = &mut s.tool_diff_preferences;
        let reveal_composer = p.reveal_composer_if_needed(scroll_stack, s.draft.focused);
        if !valid_extent(w, h) || p.history_size == [w, h] {
            if w.is_finite() && w > 0.0 && p.history_size[0] <= 0.0 {
                p.history_size[0] = w;
            }
            if reveal_composer {
                p.arm_composer_caret_reveal();
                s.revision += 1;
                tx.instant();
                tx.scroll_into_view("composer");
            } else {
                tx.live_only();
            }
        } else {
            let old_width = p.history_size[0];
            let resized = valid_extent(p.history_size[0], p.history_size[1]);
            let width_changed = resized && (w - p.history_size[0]).abs() > 0.5;
            let width_grew = resized && w > p.history_size[0] + 0.5;
            p.history_size = [w, h];
            p.history_epoch += 1;
            s.revision += 1;
            if width_grew
                && let Some(reader) = &mut s.reader
                && reader.defers_scroll()
            {
                reader.note_width_growth();
            }
            if resized {
                crate::chat::reading::preserve_on_resize(s, tx, width_changed, width_grew);
            }
            crate::chat::message_actions::resize_queue_focus(s, old_width, w, tx);
            if reveal_composer {
                s.tool_diff_preferences.arm_composer_caret_reveal();
                tx.instant();
                tx.scroll_into_view("composer");
            }
        }
    }
}
