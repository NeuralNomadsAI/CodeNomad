use crate::State;
use rune_theme_codenomad::{git_diff::DiffMode, layout::DrawnRect};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ComposerCaretPins {
    pub(crate) inner: Option<(f32, f32)>,
    pub(crate) stack: Option<(f32, f32)>,
}

pub(super) type DraftSig = (
    (usize, usize),
    (u64, usize),
    Option<(u64, Option<(usize, usize)>)>,
);

pub(super) fn fnv1a_bytes(text: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in text.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub(super) fn draft_sig(edit: &rune::TextEdit) -> DraftSig {
    let preedit = edit
        .preedit()
        .map(|(text, cursor)| (fnv1a_bytes(text) ^ (text.len() as u64), cursor));
    (
        (edit.anchor, edit.focus),
        (fnv1a_bytes(&edit.text), edit.text.len()),
        preedit,
    )
}

pub(super) fn valid_extent(w: f32, h: f32) -> bool {
    w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
}

pub(crate) struct Preferences {
    pub(super) mode: DiffMode,
    confirmed_mode: Option<DiffMode>,
    pub(super) compact: bool,
    pub(super) layout_epoch: u64,
    pub(super) history_size: [f32; 2],
    pub(super) history_epoch: u64,
    pub(super) stack_size: [f32; 2],
    pub(super) stack_scrolled: bool,
    pub(super) reveal_focused_composer: bool,
    pub(super) agent_panel_height: f32,
    pub(super) multi_pending: bool,
    pub(super) attachment_error_shown: bool,
    pub(super) pending_content_size: [f32; 2],
    pub(super) pending_fields_size: [f32; 2],
    pub(super) composer_field_size: [f32; 2],
    pub(super) composer_caret_epoch: u64,
    pub(super) reveal_composer_caret: bool,
    pub(super) pinned_caret: Option<(ComposerCaretPins, u64)>,
    pub(super) last_draft_sig: Cell<Option<DraftSig>>,
    pub(super) follow_stack_caret: Cell<Option<(DraftSig, f32)>>,
    pub(super) stack_caret_fired_rev: Option<u64>,
    focused_agent_control: Option<String>,
    pub(super) last_agent_focus: Cell<Option<(u64, Option<DraftSig>, Option<(i32, i32)>)>>,
    pub(crate) stack_scroll: Rc<Cell<(f32, f32)>>,
    pub(crate) composer_scroll: Rc<Cell<(f32, f32)>>,
    pub(crate) session_list_scroll: Rc<Cell<(f32, f32)>>,
    pub(crate) right_panel_status_scroll: Rc<Cell<(f32, f32)>>,
    pub(crate) hovered_other_scrollers: u8,
    pub(crate) composer_bounds: DrawnRect,
    pub(crate) history_bounds: DrawnRect,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: DiffMode::Split,
            confirmed_mode: None,
            compact: false,
            layout_epoch: 0,
            history_size: [0.0; 2],
            history_epoch: 0,
            stack_size: [0.0; 2],
            stack_scrolled: false,
            reveal_focused_composer: false,
            agent_panel_height: 0.0,
            multi_pending: false,
            attachment_error_shown: false,
            pending_content_size: [0.0; 2],
            pending_fields_size: [0.0; 2],
            composer_field_size: [0.0; 2],
            composer_caret_epoch: 0,
            reveal_composer_caret: false,
            pinned_caret: None,
            last_draft_sig: Cell::new(None),
            follow_stack_caret: Cell::new(None),
            stack_caret_fired_rev: None,
            focused_agent_control: None,
            last_agent_focus: Cell::new(None),
            stack_scroll: Rc::new(Cell::new((0.0, 0.0))),
            composer_scroll: Rc::new(Cell::new((0.0, 0.0))),
            session_list_scroll: Rc::new(Cell::new((0.0, 0.0))),
            right_panel_status_scroll: Rc::new(Cell::new((0.0, 0.0))),
            hovered_other_scrollers: 0,
            composer_bounds: DrawnRect::new([0.0; 4]),
            history_bounds: DrawnRect::new([0.0; 4]),
        }
    }
}

impl Preferences {
    pub(crate) fn effective_mode(&self, compact_split: bool) -> DiffMode {
        match (self.compact, compact_split) {
            (true, true) => DiffMode::Split,
            (true, false) => DiffMode::Unified,
            (false, _) => self.mode,
        }
    }

    pub(super) fn effective_wrap(s: &State, mode: DiffMode, wrap_key: &str) -> bool {
        mode == DiffMode::Split || !s.transcript_display.toggled(wrap_key)
    }

    pub(crate) fn layout(s: &mut State, width: f32) -> bool {
        let compact = crate::breakpoints::is_compact_diff_width(width);
        if compact == s.tool_diff_preferences.compact {
            return false;
        }
        s.tool_diff_preferences.compact = compact;
        s.tool_diff_preferences.layout_epoch += 1;
        Self::sync(s);
        s.revision += 1;
        true
    }

    pub(crate) fn sync_into(&self, display: &mut crate::transcript_state::Display) {
        display.sync_diff_modes(self.layout_epoch, |split| self.effective_mode(split));
        for i in 0..display.diffs.entries.len() {
            let entry = &display.diffs.entries[i];
            let wrap = entry.state.mode() == DiffMode::Split
                || !display.toggled(&format!("{}-wrap", entry.key));
            display.diffs.entries[i].state.set_wrap(wrap);
        }
    }

    pub(crate) fn sync(s: &mut State) {
        s.tool_diff_preferences.sync_into(&mut s.transcript_display);
    }

    pub(crate) fn sync_default_into(
        &mut self,
        display: &mut crate::transcript_state::Display,
        revision: &mut u64,
        split: Option<bool>,
    ) -> bool {
        let mode = split.map(|split| {
            if split {
                DiffMode::Split
            } else {
                DiffMode::Unified
            }
        });
        if self.confirmed_mode == mode {
            return false;
        }
        self.confirmed_mode = mode;
        let mode = mode.unwrap_or(DiffMode::Split);
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.sync_into(display);
        *revision += 1;
        true
    }

    pub(crate) fn history_width(&self) -> f32 {
        let [_, _, w, _] = self.history_bounds.get();
        if w.is_finite() && w > 0.0 {
            w
        } else if self.history_size[0].is_finite() && self.history_size[0] > 0.0 {
            self.history_size[0]
        } else {
            0.0
        }
    }

    pub(crate) fn has_pending_resize(&self) -> bool {
        let [_, _, w, h] = self.history_bounds.get();
        self.history_resized(w, h)
    }

    pub(crate) fn history_resized(&self, w: f32, h: f32) -> bool {
        valid_extent(w, h)
            && valid_extent(self.history_size[0], self.history_size[1])
            && ((self.history_size[0] - w).abs() > 0.5 || (self.history_size[1] - h).abs() > 0.5)
    }

    pub(crate) fn reset_history_size(&mut self) {
        self.history_size = [0.0; 2];
        self.stack_size = [0.0; 2];
        self.stack_scrolled = false;
        self.reveal_focused_composer = false;
        self.agent_panel_height = 0.0;
        self.multi_pending = false;
        self.attachment_error_shown = false;
        self.pending_content_size = [0.0; 2];
        self.pending_fields_size = [0.0; 2];
        self.composer_field_size = [0.0; 2];
        self.reveal_composer_caret = false;
        self.pinned_caret = None;
        self.last_draft_sig.set(None);
        self.follow_stack_caret.set(None);
        self.stack_caret_fired_rev = None;
        self.focused_agent_control = None;
        self.last_agent_focus.set(None);
        self.stack_scroll.set((0.0, 0.0));
        self.composer_scroll.set((0.0, 0.0));
        self.hovered_other_scrollers = 0;
        self.composer_bounds.set([0.0; 4]);
        self.history_bounds.set([0.0; 4]);
    }

    pub(crate) fn focused_agent_control_key(&self) -> Option<&str> {
        self.focused_agent_control.as_deref()
    }

    pub(crate) fn sync_focused_agent_control(s: &mut State, focused: Option<&str>) -> bool {
        let reconciled = s
            .agent
            .as_mut()
            .is_some_and(crate::agent::Ui::reconcile_custom_focus);
        let next = if s.screen.is_launcher() {
            None
        } else {
            crate::agent::focused_control_key(s, focused).map(|(key, _)| key)
        };
        if s.tool_diff_preferences.focused_agent_control != next {
            s.tool_diff_preferences.focused_agent_control = next;
            s.revision += 1;
            true
        } else {
            reconciled
        }
    }

    pub(super) fn focused_agent_control(s: &State) -> Option<(String, Option<String>)> {
        crate::agent::focused_control_key(
            s,
            s.tool_diff_preferences.focused_agent_control.as_deref(),
        )
    }

    pub(super) fn arm_composer_caret_reveal(&mut self) {
        self.composer_caret_epoch += 1;
        self.reveal_composer_caret = true;
    }

    pub(super) fn reveal_composer_if_needed(&mut self, scroll_stack: bool, focused: bool) -> bool {
        let newly_scrolled = scroll_stack && !self.stack_scrolled;
        self.stack_scrolled = scroll_stack;
        if scroll_stack && focused && (self.reveal_focused_composer || newly_scrolled) {
            self.reveal_focused_composer = false;
            return true;
        }
        if !focused {
            self.reveal_focused_composer = false;
        }
        false
    }
}
