//! Fixed-geometry projection of source timeline markers onto the visible rail.
use super::{Marker, MarkerKind, Timeline};
use crate::settings::{TranscriptRow, timeline_all_visible, timeline_visible_in};
use rune_theme_codenomad::timeline::{self, ScrollPosition};
use serde_json::Value;
use std::collections::HashSet;

pub(super) struct Rail {
    source: u64,
    settings: Value,
    kept: Option<Vec<usize>>,
    revision: u64,
    highlighted_rail: Option<usize>,
    highlight_for: Option<(u64, u64, String)>,
}

impl Default for Rail {
    fn default() -> Self {
        Self {
            source: u64::MAX,
            settings: Value::Null,
            kept: None,
            revision: 0,
            highlighted_rail: None,
            highlight_for: None,
        }
    }
}

impl Rail {
    pub(super) fn reset_kept(&mut self) {
        self.source = u64::MAX;
        self.kept = None;
        self.highlighted_rail = None;
        self.highlight_for = None;
        self.revision = self.revision.wrapping_add(1);
    }
}

fn resolve_highlighted_rail(
    markers: &[Marker],
    kept: Option<&[usize]>,
    active: Option<&str>,
) -> Option<usize> {
    let active = active?;
    let source = markers.iter().position(|m| m.id == active)?;
    let Some(kept) = kept else {
        return Some(source);
    };
    if kept.is_empty() {
        return None;
    }
    match kept.binary_search(&source) {
        Ok(rail_idx) => Some(rail_idx),
        Err(insert_pos) => {
            let message = markers[source].message.as_str();
            if insert_pos > 0 && markers[kept[insert_pos - 1]].message == message {
                Some(insert_pos - 1)
            } else if insert_pos < kept.len() && markers[kept[insert_pos]].message == message {
                Some(insert_pos)
            } else {
                insert_pos.checked_sub(1)
            }
        }
    }
}

impl Timeline {
    pub(super) fn sync_rail(&mut self, filters: &Value) -> bool {
        if self.rail.source == self.version && self.rail.settings == *filters {
            return self.sync_highlight();
        }
        let kept = if timeline_all_visible(filters) {
            None
        } else {
            let visible_group_heads: HashSet<&str> = self
                .folded_tools
                .values()
                .filter(|(_, tool_key)| timeline_visible_in(filters, tool_key))
                .map(|(head, _)| head.as_str())
                .collect();
            Some(
                self.markers
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| match m.kind {
                        MarkerKind::User | MarkerKind::Assistant | MarkerKind::Compaction => true,
                        MarkerKind::Tool if m.pending => true,
                        MarkerKind::Tool => {
                            let key =
                                TranscriptRow::tool_key(m.tool.as_deref().unwrap_or_default());
                            timeline_visible_in(filters, key)
                                || visible_group_heads.contains(m.id.as_str())
                        }
                        MarkerKind::Reasoning => timeline_visible_in(filters, "thinking"),
                        MarkerKind::System => timeline_visible_in(filters, "system"),
                    })
                    .map(|(idx, _)| idx)
                    .collect(),
            )
        };
        self.rail.source = self.version;
        if self.rail.settings != *filters {
            self.rail.settings = filters.clone();
        }
        let kept_changed = self.rail.kept != kept;
        if kept_changed {
            self.rail.kept = kept;
            self.rail.revision = self.rail.revision.wrapping_add(1);
        }
        let highlight_changed = self.sync_highlight();
        kept_changed || highlight_changed
    }

    pub(super) fn sync_highlight(&mut self) -> bool {
        let next = resolve_highlighted_rail(
            &self.markers,
            self.rail.kept.as_deref(),
            self.jump.active.as_deref(),
        );
        let changed = self.rail.highlighted_rail != next;
        self.rail.highlighted_rail = next;
        self.rail.highlight_for = self
            .jump
            .active
            .as_ref()
            .map(|active| (self.version, self.rail.revision, active.clone()));
        changed
    }

    pub(super) fn rail_version(&self) -> u64 {
        self.version.rotate_left(17) ^ self.rail.revision.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }

    pub(super) fn rail_len(&self) -> usize {
        self.rail.kept.as_ref().map_or(self.markers.len(), Vec::len)
    }

    pub(super) fn has_rail(&self) -> bool {
        self.rail_len() > 0
    }

    pub(super) fn source_index(&self, rail_index: usize) -> usize {
        self.rail
            .kept
            .as_ref()
            .map_or(rail_index, |kept| kept[rail_index])
    }

    pub(super) fn rail_marker(&self, rail_index: usize) -> &Marker {
        &self.markers[self.source_index(rail_index)]
    }

    pub(super) fn rail_markers(&self) -> impl Iterator<Item = &Marker> {
        (0..self.rail_len()).map(move |i| self.rail_marker(i))
    }

    pub(super) fn visible_rail_markers(
        &self,
        pos: ScrollPosition,
    ) -> impl Iterator<Item = &Marker> {
        timeline::visible_markers(pos, self.rail_len()).map(move |i| self.rail_marker(i))
    }

    pub(super) fn find_visible_rail_marker(
        &self,
        pos: ScrollPosition,
        id: &str,
    ) -> Option<&Marker> {
        self.visible_rail_markers(pos).find(|m| m.id == id)
    }

    pub(super) fn highlighted_rail_index(&self) -> Option<usize> {
        let active = self.jump.active.as_deref()?;
        let cached = self
            .rail
            .highlight_for
            .as_ref()
            .is_some_and(|(version, revision, id)| {
                *version == self.version && *revision == self.rail.revision && id == active
            });
        if cached {
            self.rail.highlighted_rail
        } else {
            resolve_highlighted_rail(&self.markers, self.rail.kept.as_deref(), Some(active))
        }
    }

    pub(super) fn is_highlighted_rail(&self, rail_index: usize) -> bool {
        self.highlighted_rail_index() == Some(rail_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn marker(
        message: &str,
        kind: MarkerKind,
        ordinal: u64,
        tool: Option<&str>,
        pending: bool,
    ) -> Marker {
        Marker {
            id: format!("{message}:{kind:?}:{ordinal}:false"),
            message: message.into(),
            kind,
            ordinal,
            continued: false,
            omitted_before: false,
            tool: tool.map(str::to_owned),
            pending,
        }
    }

    #[test]
    fn filters_hide_disabled_kinds_while_keeping_core_and_pending_markers() {
        let mut t = Timeline {
            markers: vec![
                marker("u1", MarkerKind::User, 0, None, false),
                marker("a1", MarkerKind::Reasoning, 0, None, false),
                marker("a1", MarkerKind::Tool, 0, Some("read"), false),
                marker("a1", MarkerKind::Tool, 1, Some("shell"), true),
                marker("a1", MarkerKind::Assistant, 0, None, false),
                marker("s1", MarkerKind::System, 0, None, false),
                marker("c1", MarkerKind::Compaction, 0, None, false),
            ],
            version: 1,
            ..Default::default()
        };
        let filters = json!({
            "thinking": false,
            "read": false,
            "bash": false,
            "system": false,
        });
        assert!(t.sync_rail(&filters));
        let ids: Vec<&str> = t.rail_markers().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "u1:User:0:false",
                "a1:Tool:1:false",
                "a1:Assistant:0:false",
                "c1:Compaction:0:false",
            ]
        );
        assert!(t.has_rail());
        assert!(!t.sync_rail(&filters));
    }

    #[test]
    fn collapsed_tool_group_stays_visible_if_any_member_is_enabled() {
        let mut t = Timeline::default();
        let head = marker("a1", MarkerKind::Tool, 0, Some("shell"), false);
        t.markers = vec![head.clone()];
        t.folded_tools
            .insert("a1:Tool:1:false".into(), (head.id.clone(), "read"));
        t.version = 1;

        assert!(t.sync_rail(&json!({ "bash": false, "read": true })));
        assert_eq!(t.rail_len(), 1);
        assert_eq!(t.rail_marker(0).id, head.id);

        assert!(t.sync_rail(&json!({ "bash": false, "read": false })));
        assert!(!t.has_rail());
        assert_eq!(t.rail_len(), 0);
    }

    #[test]
    fn highlighted_rail_falls_back_to_same_message_then_preceding_marker() {
        let mut t = Timeline {
            markers: vec![
                marker("u1", MarkerKind::User, 0, None, false),
                marker("a1", MarkerKind::Reasoning, 0, None, false),
                marker("a1", MarkerKind::Assistant, 0, None, false),
                marker("a1", MarkerKind::Tool, 0, Some("read"), false),
                marker("s1", MarkerKind::System, 0, None, false),
            ],
            version: 1,
            ..Default::default()
        };
        t.sync_rail(&json!({ "thinking": false, "read": false, "system": false }));

        // Exact match on a visible marker.
        t.jump.active = Some("a1:Assistant:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), Some(1));

        // Filtered reasoning before a visible assistant in the same message -> same-message following.
        t.jump.active = Some("a1:Reasoning:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), Some(1));
        assert_eq!(t.rail_marker(1).id, "a1:Assistant:0:false");

        // Filtered tool after a visible assistant in the same message -> same-message preceding.
        t.jump.active = Some("a1:Tool:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), Some(1));

        // Filtered system message with no visible markers -> nearest preceding visible marker.
        t.jump.active = Some("s1:System:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), Some(1));

        // Nothing preceding when the first marker itself is filtered out.
        t.markers = vec![
            marker("s0", MarkerKind::System, 0, None, false),
            marker("u1", MarkerKind::User, 0, None, false),
        ];
        t.version = 2;
        t.rail.reset_kept();
        t.sync_rail(&json!({ "system": false }));
        t.jump.active = Some("s0:System:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), None);

        // Empty rail yields None.
        t.markers = vec![marker("s0", MarkerKind::System, 0, None, false)];
        t.version = 3;
        t.rail.reset_kept();
        t.sync_rail(&json!({ "system": false }));
        assert!(!t.has_rail());
        assert_eq!(t.highlighted_rail_index(), None);
    }
}
