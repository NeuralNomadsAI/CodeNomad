//! Filter the rail after chat visibility and grouping. The reading line and jump
//! targets retain their original marker IDs, including temporarily hidden ones.
use super::{Marker, MarkerKind, Timeline};
use crate::{State, settings::TranscriptRow};
use serde_json::Value;
use std::{collections::HashSet, ops::Range};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Rail {
    source: u64,
    settings: Value,
    // None is the unfiltered fast path. Entries are indices into Timeline::markers.
    kept: Option<Vec<usize>>,
    active: Option<String>,
    extra: Option<Details>,
    revision: u64,
}

/// Substitute the active message's complete run for its filtered run without
/// copying or shifting the remainder of a long conversation on every scroll.
#[derive(Clone, PartialEq, Eq)]
struct Details {
    source: Range<usize>,
    kept: Range<usize>,
}

impl Details {
    fn added(&self) -> usize {
        self.source.len() - self.kept.len()
    }
}

fn visible(marker: &Marker, settings: &Value, groups: &HashSet<&str>) -> bool {
    match marker.kind {
        MarkerKind::User | MarkerKind::Assistant | MarkerKind::Compaction => true,
        MarkerKind::Reasoning => settings["thinking"] != false,
        MarkerKind::System => settings["system"] != false,
        MarkerKind::Tool => {
            marker.pending
                || groups.contains(marker.id.as_str())
                || settings[TranscriptRow::tool_key(marker.tool.as_deref().unwrap_or_default())]
                    != false
        }
    }
}

pub(super) fn sync(s: &mut State, tx: &mut rune::Tx) -> bool {
    use rune_theme_codenomad::timeline::{row_top, scroll_rail_to, visible_markers};
    let prefs = s.settings.shared.borrow();
    let t = &mut s.transcript_display.timeline;
    let mut scroll = t.scroll.get();
    // When details above a newly active, already visible marker collapse,
    // keep that marker at the same height instead of pulling it up the rail.
    let anchor = (t.rail.extra.is_some()
        && t.rail.source == t.version
        && t.rail.active != t.jump.active
        && !t.jump.is_browsing())
    .then(|| t.active_source())
    .flatten()
    .and_then(|source| Some((source, t.rail_index(source)?)))
    .filter(|(_, index)| visible_markers(scroll.at, t.rail_len()).contains(index));
    let changed = t.sync_rail(prefs.timeline_filters());
    if changed
        && let Some((source, before)) = anchor
        && let Some(after) = t.rail_index(source)
        && after < before
    {
        let target = (scroll.at.offset[1] - row_top(before - after)).max(0.0);
        scroll.programmatic_rail = Some(target);
        scroll.rail_glide = None;
        t.scroll.set(scroll);
        scroll_rail_to(target, tx);
    }
    changed
}

impl Timeline {
    fn sync_rail(&mut self, settings: &Value) -> bool {
        let rebuild = self.rail.source != self.version || self.rail.settings != *settings;
        if !rebuild && self.rail.active == self.jump.active {
            return false;
        }
        let active = self.active_source();
        let rail = &mut self.rail;
        if rebuild {
            rail.source = self.version;
            rail.settings = settings.clone();
            let filtered = settings
                .as_object()
                .is_some_and(|options| options.values().any(|v| v == false));
            rail.kept = filtered.then(|| {
                // A collapsed group represents every visible member, not just its first tool.
                let groups = self
                    .folded_tools
                    .values()
                    .filter_map(|(head, key)| (settings[*key] != false).then_some(head.as_str()))
                    .collect();
                self.markers
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| visible(m, settings, &groups).then_some(i))
                    .collect()
            });
        }
        rail.active.clone_from(&self.jump.active);
        let extra = rail.kept.as_ref().and_then(|kept| {
            let index = active?;
            if kept.binary_search(&index).is_ok() {
                return None;
            }
            if !rebuild
                && rail
                    .extra
                    .as_ref()
                    .is_some_and(|e| e.source.contains(&index))
            {
                return rail.extra.clone();
            }
            let message = &self.markers[index].message;
            let start = self.markers[..index]
                .iter()
                .rposition(|m| m.message != *message)
                .map_or(0, |i| i + 1);
            let end = index
                + self.markers[index..]
                    .iter()
                    .take_while(|m| m.message == *message)
                    .count();
            Some(Details {
                source: start..end,
                kept: kept.partition_point(|i| *i < start)..kept.partition_point(|i| *i < end),
            })
        });
        let changed = rebuild || rail.extra != extra;
        rail.extra = extra;
        if changed {
            rail.revision = rail.revision.wrapping_add(1);
        }
        changed
    }

    pub(super) fn rail_version(&self) -> u64 {
        self.version.wrapping_add(self.rail.revision)
    }

    pub(super) fn has_rail(&self) -> bool {
        self.rail_len() > 0 || (self.rail.kept.is_none() && self.has_raw_markers)
    }

    pub(super) fn rail_len(&self) -> usize {
        self.rail.kept.as_ref().map_or(self.markers.len(), |kept| {
            kept.len() + self.rail.extra.as_ref().map_or(0, Details::added)
        })
    }

    pub(super) fn source_index(&self, mut i: usize) -> usize {
        let Some(kept) = &self.rail.kept else {
            return i;
        };
        if let Some(extra) = &self.rail.extra
            && i >= extra.kept.start
        {
            let offset = i - extra.kept.start;
            if offset < extra.source.len() {
                return extra.source.start + offset;
            }
            i -= extra.added();
        }
        kept[i]
    }

    pub(super) fn rail_index(&self, source: usize) -> Option<usize> {
        let Some(kept) = &self.rail.kept else {
            return Some(source);
        };
        if let Some(extra) = &self.rail.extra {
            if extra.source.contains(&source) {
                return Some(extra.kept.start + (source - extra.source.start));
            }
            if source >= extra.source.end {
                return Some(kept.binary_search(&source).ok()? + extra.added());
            }
        }
        kept.binary_search(&source).ok()
    }

    pub(super) fn temporary(&self, source: usize) -> bool {
        self.rail
            .extra
            .as_ref()
            .is_some_and(|e| e.source.contains(&source))
            && self
                .rail
                .kept
                .as_ref()
                .is_some_and(|k| k.binary_search(&source).is_err())
    }
}
