use super::Panels;
use rune::Tx;
use rune_theme_codenomad::shell::{self, CENTER_MIN, PANEL_DEFAULT, PANEL_MIN};

#[derive(Clone, Copy, Debug)]
pub(super) struct ActivePanelResize {
    pub(super) index: usize,
    drag: shell::SplitterDrag,
    restore_preferred: f32,
}

impl Panels {
    pub(super) fn is_resizing(&self, index: usize) -> bool {
        self.resizing
            .is_some_and(|active| active.index == index && active.drag.is_active())
    }

    fn apply_preferred_width(&mut self, index: usize, width: f32) {
        let max = self.max_width(index);
        if width < max || self.preferred[index] <= max {
            self.preferred[index] = width.clamp(PANEL_MIN[index], max);
            self.dock_floating();
        }
    }

    fn default_width(&self, index: usize) -> f32 {
        if index == 1 && self.width > 0.0 {
            shell::default_right_panel(self.width)
        } else {
            PANEL_DEFAULT[index]
        }
    }

    pub(super) fn resize(&mut self, index: usize, resize: shell::Resize, tx: &mut Tx) {
        match resize {
            shell::Resize::Start { clicks } => {
                let mut drag = shell::SplitterDrag::default();
                let current = self.panel_width(index);
                let max = self.max_width(index);
                if drag.start(current, PANEL_MIN[index], max, clicks) {
                    self.resizing = Some(ActivePanelResize {
                        index,
                        drag,
                        restore_preferred: self.preferred[index],
                    });
                } else {
                    return;
                }
            }
            shell::Resize::Move { travel, .. } => {
                let next = match self.resizing.as_mut() {
                    Some(active) if active.index == index => active.drag.move_by(travel),
                    _ => return,
                };
                if let Some(width) = next {
                    self.apply_preferred_width(index, width);
                } else {
                    tx.live_only();
                    return;
                }
            }
            shell::Resize::End { cancelled } => {
                if !self.resizing.is_some_and(|active| active.index == index) {
                    return;
                }
                if let Some(mut active) = self.resizing.take()
                    && matches!(
                        active.drag.end(cancelled),
                        Some(shell::SplitDragOutcome::Cancelled { .. })
                    )
                {
                    self.preferred[index] = active.restore_preferred;
                    self.dock_floating();
                }
            }
            shell::Resize::Set(width) => {
                self.apply_preferred_width(index, width);
            }
            shell::Resize::Reset => {
                if self.is_resizing(index) {
                    self.resizing = None;
                }
                let default = self.default_width(index);
                let max = self.max_width(index);
                self.preferred[index] = default.clamp(PANEL_MIN[index], max);
                if index == 1 {
                    self.right_width_initialized = true;
                }
                self.dock_floating();
            }
        }
        tx.instant();
    }

    pub(super) fn max_width(&self, index: usize) -> f32 {
        let [left, right] = self.docked(self.wanted());
        let other = [right, left][index].unwrap_or_default();
        (self.width - CENTER_MIN - other).clamp(
            PANEL_MIN[index],
            f32::from(crate::workspace::MAX_PANEL_WIDTH),
        )
    }
}
