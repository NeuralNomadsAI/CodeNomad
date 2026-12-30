use super::is_open;
use crate::State;

#[derive(Default)]
pub(super) struct MarkerIndex {
    key: (u64, usize, usize, usize, usize, Option<usize>, String),
    /// Per message ID: `(all_hits_mask, selected_hit_mask)`.
    /// Bits: 1 = Text, 2 = Tool, 4 = Reasoning, 8 = fallback (any marker of that message).
    entries: std::collections::HashMap<String, (u8, u8)>,
}

impl MarkerIndex {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.key = Default::default();
    }
}

const MARK_TEXT: u8 = 1 << 0;
const MARK_TOOL: u8 = 1 << 1;
const MARK_REASONING: u8 = 1 << 2;
const MARK_FALLBACK: u8 = 1 << 3;

fn hit_kind_bit(kind: codenomad_client::search::Kind) -> u8 {
    match kind {
        codenomad_client::search::Kind::Text => MARK_TEXT,
        codenomad_client::search::Kind::Tool => MARK_TOOL,
        codenomad_client::search::Kind::Reasoning => MARK_REASONING,
    }
}

fn marker_kind_bit(kind: codenomad_client::timeline::MarkerKind) -> u8 {
    use codenomad_client::timeline::MarkerKind;
    match kind {
        MarkerKind::Reasoning => MARK_REASONING,
        MarkerKind::Tool => MARK_TOOL,
        MarkerKind::User | MarkerKind::Assistant | MarkerKind::System | MarkerKind::Compaction => {
            MARK_TEXT
        }
    }
}

/// Returns whether `marker` matches the active history search in the current session, and whether
/// it is the currently selected match.
pub(in crate::timeline) fn marker_match(
    s: &State,
    marker: &super::super::Marker,
) -> rune_theme_codenomad::timeline::SearchMark {
    use rune_theme_codenomad::timeline::SearchMark;

    if !is_open(s) {
        return SearchMark::None;
    }
    let timeline = &s.transcript_display.timeline;
    let Some(session) = timeline.backend.as_ref().map(|b| b.session.as_str()) else {
        return SearchMark::None;
    };
    let model = &timeline.search;
    let Some(page) = model.page() else {
        return SearchMark::None;
    };
    if page.hits.is_empty() {
        return SearchMark::None;
    }
    let key = (
        timeline.rail_version(),
        timeline.markers.as_ptr() as usize,
        timeline.rail_len(),
        page.hits.as_ptr() as usize,
        page.hits.len(),
        model.selected,
        session,
    );
    let mut index = model.marker_index.borrow_mut();
    let cache_hit = index.key.0 == key.0
        && index.key.1 == key.1
        && index.key.2 == key.2
        && index.key.3 == key.3
        && index.key.4 == key.4
        && index.key.5 == key.5
        && index.key.6 == key.6;
    if !cache_hit {
        index.entries.clear();
        for (i, hit) in page.hits.iter().enumerate() {
            if hit.session != session {
                continue;
            }
            let bit = hit_kind_bit(hit.kind);
            let entry = index.entries.entry(hit.message.clone()).or_insert((0, 0));
            entry.0 |= bit;
            if model.selected == Some(i) {
                entry.1 |= bit;
            }
        }
        if !index.entries.is_empty() {
            let mut present: std::collections::HashMap<&str, u8> =
                std::collections::HashMap::with_capacity(index.entries.len());
            for m in timeline.rail_markers() {
                if index.entries.contains_key(&m.message) {
                    *present.entry(m.message.as_str()).or_insert(0) |= marker_kind_bit(m.kind);
                }
            }
            for (message, (all_mask, selected_mask)) in &mut index.entries {
                let have = present.get(message.as_str()).copied().unwrap_or(0);
                if (*all_mask & !have) != 0 {
                    *all_mask |= MARK_FALLBACK;
                }
                if (*selected_mask & !have) != 0 {
                    *selected_mask |= MARK_FALLBACK;
                }
            }
        }
        index.key = (key.0, key.1, key.2, key.3, key.4, key.5, key.6.to_owned());
    }
    let Some(&(all_mask, selected_mask)) = index.entries.get(&marker.message) else {
        return SearchMark::None;
    };
    let bit = marker_kind_bit(marker.kind) | MARK_FALLBACK;
    if (selected_mask & bit) != 0 {
        SearchMark::Active
    } else if (all_mask & bit) != 0 {
        SearchMark::Match
    } else {
        SearchMark::None
    }
}

/// Lightweight fingerprint of the search state that affects timeline marker highlights so
/// `virtual_rows_version` refreshes visible rail bands whenever matches or selection change.
pub(in crate::timeline) fn marker_version(s: &State) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let open = is_open(s);
    open.hash(&mut h);
    if open {
        let model = &s.transcript_display.timeline.search;
        model.selected.hash(&mut h);
        model.text.hash(&mut h);
        if let Some(page) = model.page() {
            page.hits.len().hash(&mut h);
            for hit in &page.hits {
                hit.session.hash(&mut h);
                hit.message.hash(&mut h);
                (hit.kind as u8).hash(&mut h);
            }
            if let Some(sel) = model.selected.and_then(|i| page.hits.get(i)) {
                sel.session.hash(&mut h);
                sel.message.hash(&mut h);
                sel.part.hash(&mut h);
            }
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{Marker, MarkerKind};
    use codenomad_client::search::{Hit, Kind, Page};
    use rune_theme_codenomad::timeline::SearchMark;

    #[test]
    fn marker_match_falls_back_when_rail_filters_out_tool_and_updates_on_toggle() {
        let mut s = crate::init();
        let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = "here".into();
        s.transcript_display.timeline.backend = Some(backend);
        s.transcript_display.timeline.markers = vec![
            Marker {
                id: "m1:Assistant:0:false".into(),
                message: "m1".into(),
                kind: MarkerKind::Assistant,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool: None,
                pending: false,
            },
            Marker {
                id: "m1:Tool:0:false".into(),
                message: "m1".into(),
                kind: MarkerKind::Tool,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool: Some("read".into()),
                pending: false,
            },
        ];
        s.transcript_display.timeline.version = 1;
        let model = &mut s.transcript_display.timeline.search;
        model.open = true;
        model.text = "needle".into();
        model.selected = Some(0);
        model.results = Some(super::super::Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![Hit {
                    session: "here".into(),
                    message: "m1".into(),
                    role: "assistant".into(),
                    kind: Kind::Tool,
                    part: 0,
                    excerpt: "Technical needle".into(),
                }],
                cursor: None,
                scanned: 1,
                skipped: 0,
            },
        });

        s.transcript_display
            .timeline
            .sync_rail(crate::settings::timeline_mask_of(
                &serde_json::json!({ "read": false }),
            ));
        assert_eq!(s.transcript_display.timeline.rail_len(), 1);
        assert_eq!(
            marker_match(&s, s.transcript_display.timeline.rail_marker(0)),
            SearchMark::Active
        );

        s.transcript_display
            .timeline
            .sync_rail(crate::settings::timeline_mask_of(
                &serde_json::json!({ "read": true }),
            ));
        assert_eq!(s.transcript_display.timeline.rail_len(), 2);
        assert_eq!(
            marker_match(&s, s.transcript_display.timeline.rail_marker(0)),
            SearchMark::None
        );
        assert_eq!(
            marker_match(&s, s.transcript_display.timeline.rail_marker(1)),
            SearchMark::Active
        );
    }
}
