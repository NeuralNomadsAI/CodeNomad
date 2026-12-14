use super::parse::parse_patch;
use super::preferences::Preferences;
use crate::components::diff::{DiffMode, DiffState};
use rune_theme_codenomad::layout::DrawnRect;
use std::{
    collections::VecDeque,
    rc::{Rc, Weak},
};

pub(super) const RETAINED: usize = 32;

pub(super) fn intersects([x, y, w, h]: [f32; 4], [left, top, width, height]: [f32; 4]) -> bool {
    w > 0.0
        && h > 0.0
        && width > 0.0
        && height > 0.0
        && x < left + width
        && left < x + w
        && y < top + height
        && top < y + h
}

pub(super) struct Entry {
    pub(super) key: String,
    pub(super) bounds: Weak<DrawnRect>,
    pub(super) patch: String,
    pub(super) file: String,
    pub(super) state: DiffState,
    pub(super) lines: usize,
}

#[derive(Default)]
pub(in crate::chat) struct Cache {
    pub(super) entries: VecDeque<Entry>,
    detached: DiffState,
    #[cfg(target_arch = "wasm32")]
    renderers: (u64, u64),
}

impl Cache {
    #[cfg(target_arch = "wasm32")]
    pub(in crate::chat) fn sync_renderers(&mut self) -> bool {
        let next = rune_theme_codenomad::markdown::web_renderers();
        if next.0 != self.renderers.0 {
            for entry in &mut self.entries {
                entry.state.rest();
                entry.state.invalidate_highlights();
            }
        }
        std::mem::replace(&mut self.renderers, next) != next
    }

    pub(in crate::chat) fn retained_bytes(&self) -> usize {
        self.entries.iter().fold(0usize, |total, entry| {
            total
                .saturating_add(entry.key.len())
                .saturating_add(entry.patch.len())
                .saturating_add(entry.file.len())
                .saturating_add(entry.lines.saturating_mul(96))
        })
    }

    pub(in crate::chat) fn sync(&mut self, mode: impl Fn(&str) -> DiffMode) {
        for entry in &mut self.entries {
            entry.state.set_mode(mode(&entry.key));
        }
    }

    pub(super) fn read(&self, key: &str) -> &DiffState {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map_or(&self.detached, |entry| &entry.state)
    }

    pub(super) fn edit(&mut self, key: &str) -> &mut DiffState {
        self.entries
            .iter_mut()
            .find(|entry| entry.key == key)
            .map_or(&mut self.detached, |entry| &mut entry.state)
    }

    pub(super) fn load(
        &mut self,
        key: &str,
        patch: &str,
        path: &str,
        bounds: &Rc<DrawnRect>,
        preferences: &Preferences,
        (mode, wrap): (DiffMode, bool),
    ) -> bool {
        let mut former = self
            .entries
            .iter()
            .position(|entry| entry.key == key)
            .and_then(|index| self.entries.remove(index));
        if let Some(entry) = &mut former
            && entry.patch == patch
            && entry.file == path
        {
            entry.bounds = Rc::downgrade(bounds);
            let changed = entry.state.wrap() != wrap;
            if changed {
                entry.state.set_wrap(wrap);
            }
            self.entries.extend(former);
            return changed;
        }
        if self.entries.len() >= RETAINED {
            let Some(index) = self.entries.iter().position(|entry| {
                entry.bounds.upgrade().is_none_or(|bounds| {
                    !intersects(bounds.get(), preferences.history_bounds.get())
                })
            }) else {
                return false;
            };
            self.entries.remove(index);
        }
        let files = parse_patch(patch, path);
        let single_file = files.len() == 1;
        let lines = files
            .iter()
            .filter(|file| !file.hunks.is_empty())
            .map(|file| {
                let header_rows = if single_file { 0 } else { 2 };
                header_rows
                    + file
                        .hunks
                        .iter()
                        .map(|hunk| 2 + hunk.lines.len())
                        .sum::<usize>()
            })
            .sum();
        let mut state = match former {
            Some(mut entry) => {
                entry.state.set_files(files);
                entry.state
            }
            None => DiffState::new(files),
        };
        state.set_mode(mode);
        state.set_wrap(wrap);
        self.entries.push_back(Entry {
            key: key.into(),
            bounds: Rc::downgrade(bounds),
            patch: patch.into(),
            file: path.into(),
            state,
            lines,
        });
        true
    }
}
