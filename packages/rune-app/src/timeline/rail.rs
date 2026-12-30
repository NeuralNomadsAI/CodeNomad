//! Fixed-geometry projection of source timeline markers onto the visible rail.
use super::{Marker, MarkerKind, Timeline, demanded, owner};
use crate::{
    State,
    settings::{TIMELINE_ALL_VISIBLE_MASK, TranscriptRow, timeline_mask_visible},
};
use rune_theme_codenomad::timeline::{self, ScrollPosition};
use std::collections::HashSet;

pub(super) struct Rail {
    source: u64,
    mask: u32,
    kept: Option<Vec<usize>>,
    revision: u64,
    highlighted_rail: Option<usize>,
    highlight_for: Option<(u64, u64, String)>,
}

impl Default for Rail {
    fn default() -> Self {
        Self {
            source: u64::MAX,
            mask: TIMELINE_ALL_VISIBLE_MASK,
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

pub(crate) fn sync_rail_filters(s: &mut State, tx: &mut rune::Tx) -> bool {
    let mask = crate::settings::timeline_mask(s);
    let changed = owner(s).sync_rail(mask);
    if !demanded(s) {
        return false;
    }
    if changed {
        tx.wake_after(std::time::Duration::ZERO);
        (s.wake)();
    }
    changed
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
    pub(super) fn sync_rail(&mut self, mask: u32) -> bool {
        if self.rail.source == self.version && self.rail.mask == mask {
            return self.sync_highlight();
        }
        let kept = if mask == TIMELINE_ALL_VISIBLE_MASK {
            None
        } else {
            let visible_group_heads: HashSet<&str> = self
                .folded_tools
                .values()
                .filter(|(_, tool_key)| timeline_mask_visible(mask, tool_key))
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
                            timeline_mask_visible(mask, key)
                                || visible_group_heads.contains(m.id.as_str())
                        }
                        MarkerKind::Reasoning => timeline_mask_visible(mask, "thinking"),
                        MarkerKind::System => timeline_mask_visible(mask, "system"),
                    })
                    .map(|(idx, _)| idx)
                    .collect(),
            )
        };
        self.rail.source = self.version;
        self.rail.mask = mask;
        let kept_changed = self.rail.kept != kept;
        if kept_changed {
            self.rail.kept = kept;
            self.rail.revision = self.rail.revision.wrapping_add(1);
        }
        let highlight_changed = self.sync_highlight();
        kept_changed || highlight_changed
    }

    pub(super) fn sync_highlight(&mut self) -> bool {
        let cache_hit = match (&self.jump.active, &self.rail.highlight_for) {
            (None, None) => self.rail.highlighted_rail.is_none(),
            (Some(active), Some((version, revision, id))) => {
                *version == self.version && *revision == self.rail.revision && id == active
            }
            _ => false,
        };
        if cache_hit {
            return false;
        }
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
    use crate::settings::timeline_mask_of;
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
        let mask = timeline_mask_of(&json!({
            "thinking": false,
            "read": false,
            "bash": false,
            "system": false,
        }));
        assert!(t.sync_rail(mask));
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
        assert!(!t.sync_rail(mask));
    }

    #[test]
    fn collapsed_tool_group_stays_visible_if_any_member_is_enabled() {
        let mut t = Timeline::default();
        let head = marker("a1", MarkerKind::Tool, 0, Some("shell"), false);
        t.markers = vec![head.clone()];
        t.folded_tools
            .insert("a1:Tool:1:false".into(), (head.id.clone(), "read"));
        t.version = 1;

        assert!(t.sync_rail(timeline_mask_of(&json!({ "bash": false, "read": true }))));
        assert_eq!(t.rail_len(), 1);
        assert_eq!(t.rail_marker(0).id, head.id);

        assert!(t.sync_rail(timeline_mask_of(&json!({ "bash": false, "read": false }))));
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
        t.sync_rail(timeline_mask_of(
            &json!({ "thinking": false, "read": false, "system": false }),
        ));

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
        t.sync_rail(timeline_mask_of(&json!({ "system": false })));
        t.jump.active = Some("s0:System:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), None);

        // Empty rail yields None.
        t.markers = vec![marker("s0", MarkerKind::System, 0, None, false)];
        t.version = 3;
        t.rail.reset_kept();
        t.sync_rail(timeline_mask_of(&json!({ "system": false })));
        assert!(!t.has_rail());
        assert_eq!(t.highlighted_rail_index(), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn poll_syncs_rail_and_wakes_on_timeline_visibility_only_change() {
        use crate::files::test_http::{Http, wait};
        use rune::{Cx, El, Env, Runtime};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        fn view(s: &State, cx: &mut Cx<State>) -> El {
            rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
        }

        let http = Http::attested("srv", &["settings-atomic-patches"]);
        let mut s = crate::init();
        let woke = Arc::new(AtomicBool::new(false));
        let woke_flag = woke.clone();
        let (wake_tx, mut wake_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        s.wake = Arc::new(move || {
            woke_flag.store(true, Ordering::SeqCst);
            let _ = wake_tx.send(());
        });
        s.phase = crate::Phase::Ready;
        crate::settings::fixture_backend(&mut s, http.backend.clone());
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "showThinkingBlocks": true,
                "timelineVisibility": { "thinking": true }
            }),
        );
        let t = owner(&mut s);
        t.width = 800.0;
        t.outline = Some(Arc::new(super::super::Outline {
            entries: vec![
                serde_json::from_value(json!({
                    "id": "m1", "seq": 1, "type": "assistant", "tools": 0, "reasoning": 1, "text": 1,
                }))
                .unwrap(),
            ],
            total: 1,
            cacheable: true,
            saved: None,
        }));
        t.changed = true;
        t.index_changed = true;
        let mut rt = Runtime::new(s, view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            crate::poll(s, 0.02, tx);
        });
        assert_eq!(rt.state.transcript_display.timeline.rail_len(), 2);
        let rev_before = rt.state.revision;

        // Stage a timelineVisibility-only write and dispatch it; the committed snapshot is still true.
        rt.update(|s, tx| {
            crate::settings::fixture_set_timeline_visibility(s, "thinking", false);
            crate::poll(s, 0.03, tx);
        });
        assert_eq!(rt.state.transcript_display.timeline.rail_len(), 2);

        let settled = crate::platform::block_on(async {
            let mut _events = Vec::new();
            wait(async {
                loop {
                    let mut req = http.accept().await;
                    if req.header.starts_with("GET /api/events?") {
                        req.send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"",
                        )
                        .await;
                        _events.push(req);
                        continue;
                    }
                    if req.header.starts_with("GET /api/meta") {
                        req.reply(
                            200,
                            json!({
                                "apiContract": 1,
                                "serverId": "srv",
                                "capabilities": ["settings-atomic-patches"]
                            }),
                        )
                        .await;
                        continue;
                    }
                    if req.header.starts_with("GET /api/storage/config/ui") {
                        req.reply(
                            200,
                            json!({
                                "settings": {
                                    "showThinkingBlocks": true,
                                    "timelineVisibility": { "thinking": true }
                                }
                            }),
                        )
                        .await;
                        continue;
                    }
                    if req.header.starts_with("GET ") {
                        req.reply(200, json!({})).await;
                        continue;
                    }
                    assert!(
                        req.header.starts_with("PATCH /api/storage/config/ui "),
                        "unexpected request: {}",
                        req.header
                    );
                    assert_eq!(
                        req.body,
                        json!({ "settings": { "timelineVisibility": { "thinking": false } } })
                    );
                    while wake_rx.try_recv().is_ok() {}
                    req.reply(
                        200,
                        json!({
                            "settings": {
                                "showThinkingBlocks": true,
                                "timelineVisibility": { "thinking": false }
                            }
                        }),
                    )
                    .await;
                    break;
                }
                let mut settled = None;
                for step in 0..8 {
                    wait(wake_rx.recv()).await.unwrap();
                    woke.store(false, Ordering::SeqCst);
                    let before = rt.state.transcript_display.timeline.rail_len();
                    let mut changed = false;
                    rt.update(|s, tx| {
                        changed = crate::poll(s, 0.04 + step as f64 * 0.01, tx);
                    });
                    if rt.state.transcript_display.timeline.rail_len() == 1 {
                        assert_eq!(before, 2);
                        settled = Some((changed, woke.load(Ordering::SeqCst)));
                        break;
                    }
                }
                settled
            })
            .await
        });

        let (settled_poll, settled_wake) = settled.expect("rail did not sync after PATCH");
        assert!(settled_poll);
        assert_eq!(rt.state.revision, rev_before);
        assert_eq!(rt.state.transcript_display.timeline.rail_len(), 1);
        assert!(settled_wake);
    }

    #[test]
    fn sync_rail_filters_updates_hidden_rail_without_waking() {
        use rune::{Cx, El, Env, Runtime};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        fn view(_: &State, _: &mut Cx<State>) -> El {
            rune::el()
        }

        let mut s = crate::init();
        let woke = Arc::new(AtomicBool::new(false));
        let woke_flag = woke.clone();
        s.wake = Arc::new(move || woke_flag.store(true, Ordering::SeqCst));
        s.phase = crate::Phase::Ready;
        crate::settings::fixture_transcript(
            &mut s,
            json!({
                "showMessageTimeline": false,
                "showThinkingBlocks": true,
                "timelineVisibility": { "thinking": true }
            }),
        );
        let t = owner(&mut s);
        t.width = 800.0;
        t.markers = vec![
            marker("u1", MarkerKind::User, 0, None, false),
            marker("a1", MarkerKind::Reasoning, 0, None, false),
        ];
        t.version = 1;
        t.sync_rail(TIMELINE_ALL_VISIBLE_MASK);
        assert_eq!(t.rail_len(), 2);

        let mut rt = Runtime::new(s, view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            assert!(!demanded(s));
            crate::settings::fixture_transcript(
                s,
                json!({
                    "showMessageTimeline": false,
                    "showThinkingBlocks": true,
                    "timelineVisibility": { "thinking": false }
                }),
            );
            assert!(!sync_rail_filters(s, tx));
        });
        assert_eq!(rt.state.transcript_display.timeline.rail_len(), 1);
        assert!(!woke.load(Ordering::SeqCst));

        crate::settings::fixture_transcript(
            &mut rt.state,
            json!({
                "showMessageTimeline": true,
                "showThinkingBlocks": true,
                "timelineVisibility": { "thinking": false }
            }),
        );
        assert!(demanded(&rt.state));
        assert_eq!(rt.state.transcript_display.timeline.rail_len(), 1);
    }

    #[test]
    fn reveal_active_targets_fallback_rail_index_when_active_marker_is_filtered_out() {
        use rune::{Cx, El, Env, Runtime};

        fn view(_: &State, _: &mut Cx<State>) -> El {
            rune::el()
        }

        let mut s = crate::init();
        let mut markers = Vec::new();
        for i in 0..17 {
            markers.push(marker(&format!("u{i}"), MarkerKind::User, 0, None, false));
        }
        markers.push(marker("s17", MarkerKind::System, 0, None, false));
        markers.push(marker("a18", MarkerKind::Assistant, 0, None, false));
        markers.push(marker("s19", MarkerKind::System, 0, None, false));
        let t = owner(&mut s);
        t.markers = markers;
        t.version = 1;
        t.sync_rail(timeline_mask_of(&json!({ "system": false })));
        t.jump.active = Some("s19:System:0:false".into());
        t.sync_highlight();
        assert_eq!(t.highlighted_rail_index(), Some(17));

        let mut at = ScrollPosition::default();
        at.viewport = [32.0, 40.0];
        at.max = [0.0, 1000.0];
        at.offset = [0.0, 0.0];
        let mut scroll = t.scroll.get();
        scroll.at = at;
        t.scroll.set(scroll);

        let expected = timeline::reveal_target(17, at).expect("fallback rail index off screen");
        let source_target = timeline::reveal_target(19, at).expect("source index off screen");
        assert_ne!(expected, source_target);

        let mut rt = Runtime::new(s, view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            assert!(super::super::navigation::reveal_active(s, tx, false));
        });
        assert_eq!(
            rt.state.transcript_display.timeline.scroll.get().rail_glide,
            Some(expected)
        );
    }
}
