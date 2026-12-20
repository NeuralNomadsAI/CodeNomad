use rune::TextEdit;
use rune_theme_codenomad::document_reader::editor::{LineAnchor, SourceLayout};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Default)]
pub(in crate::files::document) struct SavedPosition {
    selection: [(usize, usize); 2],
    scroll: ScrollPosition,
}

impl SavedPosition {
    pub(super) fn capture(edit: &TextEdit, scroll: ScrollPosition) -> Self {
        let location = |at: usize| {
            let mut at = at.min(edit.text.len());
            while !edit.text.is_char_boundary(at) {
                at -= 1;
            }
            let prefix = &edit.text[..at];
            let line = prefix.bytes().filter(|&byte| byte == b'\n').count();
            let column = prefix
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .encode_utf16()
                .count();
            (line, column)
        };
        Self {
            selection: [edit.anchor, edit.focus].map(location),
            scroll,
        }
    }

    pub(in crate::files::document) fn for_line_target(
        target: rune_theme_codenomad::markdown::bare_paths::FileLineTarget,
    ) -> Self {
        let start_line = target.start_line.saturating_sub(1);
        let start_col = target.start_col.map_or(0, |c| c.saturating_sub(1));
        let selection = if let Some(end_line) = target.end_line {
            [(start_line, 0), (end_line.saturating_sub(1), usize::MAX)]
        } else {
            [(start_line, start_col), (start_line, start_col)]
        };
        let scroll_line = start_line.saturating_sub(2);
        Self {
            selection,
            scroll: ScrollPosition {
                offset: [0.0, 0.0],
                layout: None,
                anchor: Some(LineAnchor::new(scroll_line, 0)),
            },
        }
    }

    pub(in crate::files::document) fn for_scroll_y(y: f32) -> Self {
        let y = if y.is_finite() { y.max(0.0) } else { 0.0 };
        Self {
            selection: [(0, 0), (0, 0)],
            scroll: ScrollPosition {
                offset: [0.0, y],
                layout: None,
                anchor: None,
            },
        }
    }

    pub(super) fn restore_selection(self, edit: &mut TextEdit) {
        let boundary = |(line, column)| {
            let mut offset = 0;
            for (index, value) in edit.text.split('\n').enumerate() {
                if index == line {
                    let mut units = 0;
                    for ch in value.chars() {
                        units += ch.len_utf16();
                        if units > column {
                            break;
                        }
                        offset += ch.len_utf8();
                    }
                    return offset;
                }
                offset += value.len() + 1;
            }
            edit.text.len()
        };
        [edit.anchor, edit.focus] = self.selection.map(boundary);
    }
}

#[derive(Default)]
pub(super) struct Position {
    selection: Option<SavedPosition>,
    pub(super) viewport: Rc<Viewport>,
}

impl Position {
    pub(super) fn new(saved: Option<SavedPosition>) -> Self {
        Self {
            selection: saved,
            viewport: Rc::new(Viewport {
                position: Cell::new(saved.map_or_else(ScrollPosition::default, |view| view.scroll)),
                pending: Cell::new(true),
                mounted: Cell::new(false),
                reflow: Cell::new(0),
            }),
        }
    }

    pub(super) fn restore_selection(&mut self, edit: &mut TextEdit) -> bool {
        let Some(saved) = self.selection.take() else {
            return false;
        };
        saved.restore_selection(edit);
        true
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct ScrollPosition {
    offset: [f32; 2],
    layout: Option<SourceLayout>,
    anchor: Option<LineAnchor>,
}

#[derive(Default)]
pub(crate) struct Viewport {
    position: Cell<ScrollPosition>,
    pending: Cell<bool>,
    mounted: Cell<bool>,
    reflow: Cell<u64>,
}

impl Viewport {
    pub(super) fn saved_scroll(&self, text: &str) -> ScrollPosition {
        self.saved_projection(text, None)
    }

    pub(super) fn saved_projection(&self, text: &str, lines: Option<&[usize]>) -> ScrollPosition {
        let mut saved = self.position.get();
        if saved.anchor.is_none() {
            saved.anchor = saved
                .layout
                .and_then(|layout| capture(layout, text, saved.offset[1], lines));
        }
        saved
    }

    pub(super) fn before_text_replacement(&self, text: &str) {
        self.before_projection(text, None);
    }

    pub(super) fn before_projection(&self, text: &str, lines: Option<&[usize]>) {
        let saved = self.saved_projection(text, lines);
        if saved.anchor.is_some() {
            self.position.set(saved);
            self.arm();
            self.reflow.set(self.reflow.get().wrapping_add(1));
        }
    }

    pub(crate) fn reflow(&self) -> u64 {
        self.reflow.get()
    }

    pub(super) fn arm(&self) {
        self.pending.set(true);
    }

    pub(super) fn mounted(&self) -> bool {
        self.mounted.get()
    }

    pub(crate) fn captured_scroll(&self) -> [f32; 2] {
        self.position.get().offset
    }

    pub(crate) fn observe(&self, offset: [f32; 2], layout: SourceLayout) {
        let previous = self.position.get();
        if !self.pending.get()
            && previous.layout == Some(layout)
            && offset.iter().all(|value| value.is_finite())
        {
            self.position.set(ScrollPosition {
                offset,
                layout: Some(layout),
                anchor: None,
            });
        }
    }

    pub(crate) fn prioritize_match(&self, offset: [f32; 2]) {
        if self.pending.get() {
            let mut position = self.position.get();
            position.offset = offset;
            position.anchor = None;
            position.layout = None;
            self.position.set(position);
        }
    }

    pub(crate) fn restore_projected(
        &self,
        key: &str,
        text: &str,
        layout: SourceLayout,
        lines: Option<&[usize]>,
        tx: &mut rune::Tx,
    ) {
        self.mounted.set(true);
        let old = self.position.get();
        let moved = old.layout != Some(layout);
        if self.pending.replace(false) || moved {
            let [x, mut y] = old.offset;
            if let Some(anchor) = old.anchor.or_else(|| {
                old.layout
                    .filter(|_| moved)
                    .and_then(|layout| capture(layout, text, y, lines))
            }) {
                let anchor = lines.map_or(anchor, |lines| {
                    let line = lines.partition_point(|&line| line <= anchor.line());
                    anchor.at_line(line.saturating_sub(1))
                });
                y = layout.restore(text, anchor).unwrap_or(y);
            }
            self.position.set(ScrollPosition {
                offset: [x, y],
                layout: Some(layout),
                anchor: None,
            });
            tx.scroll_to_instant(key, x, y);
        } else {
            tx.live_only();
        }
    }
}

fn capture(
    layout: SourceLayout,
    text: &str,
    y: f32,
    lines: Option<&[usize]>,
) -> Option<LineAnchor> {
    let anchor = layout.capture(text, y)?;
    Some(lines.map_or(anchor, |lines| {
        anchor.at_line(lines.get(anchor.line()).copied().unwrap_or(anchor.line()))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_tracks_line_and_utf16_column_when_earlier_lines_change() {
        let mut edit = TextEdit::new("old\né🦀z");
        edit.anchor = "old\né🦀".len();
        edit.focus = "old\n".len();
        let saved = SavedPosition::capture(&edit, ScrollPosition::default());
        let mut changed = TextEdit::new("longer prefix\né🦀z");
        saved.restore_selection(&mut changed);
        assert_eq!(changed.anchor, "longer prefix\né🦀".len());
        assert_eq!(changed.focus, "longer prefix\n".len());
    }
}
