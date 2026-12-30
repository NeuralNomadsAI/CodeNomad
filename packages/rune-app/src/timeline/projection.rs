use super::{Marker, filters, owner};
use crate::State;
use codenomad_client::timeline::{self, MarkerKind, Resident, WindowPosition};
use std::collections::HashMap;

pub(super) fn reproject(s: &mut State) -> bool {
    let t = &s.transcript_display.timeline;
    let groups = s.transcript_display.project_groups(s);
    let tools = groups.collapsed_tools(s);
    let mut heads = HashMap::<_, String>::new();
    let mut folded_tools = HashMap::new();
    let blocks: Vec<_> = s
        .messages
        .iter()
        .map(|r| {
            s.transcript_display
                .anchor_blocks(r, s.transcript_display.message_steps(&r.id), false)
                .into_iter()
                .filter_map(|b| {
                    if b.marker.kind == MarkerKind::Tool
                        && let Some(&group) = tools.get(b.key.as_str())
                    {
                        let id = Marker::from(b.marker).id;
                        if let Some(head) = heads.get(group) {
                            let tool_key = crate::settings::TranscriptRow::tool_key(
                                b.marker.tool_name.unwrap_or_default(),
                            );
                            folded_tools.insert(id, (head.clone(), tool_key));
                            return None;
                        }
                        heads.insert(group, id);
                    }
                    Some(b.marker)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let owned: Vec<_> = s
        .messages
        .iter()
        .zip(&blocks)
        .map(|(row, markers)| {
            (
                row.id.clone(),
                markers.iter().copied().map(Marker::from).collect(),
            )
        })
        .collect();
    let rows: Vec<_> = s
        .messages
        .iter()
        .zip(&blocks)
        .map(|(row, markers)| Resident {
            message: &row.id,
            markers,
        })
        .collect();
    if !t.index_changed
        && !t.filters_changed
        && owned == t.resident
        && folded_tools == t.folded_tools
        && t.detached == s.history_detached
    {
        return false;
    }
    let index = t
        .outline
        .as_ref()
        .map_or(&[][..], |outline| outline.entries.as_slice());
    let position = if s.history_detached {
        WindowPosition::Historical
    } else {
        WindowPosition::Latest
    };
    let filter = |markers: Vec<timeline::Marker<'_>>| {
        let has_raw = !markers.is_empty();
        let (markers, folded) = filters::project(s, markers);
        (has_raw, markers, folded)
    };
    let projected = timeline::project(index, &rows, position).map(filter);
    let fallback = if !index.is_empty()
        && matches!(&projected, Err(e) if !e.is::<timeline::UnplacedWindow>())
    {
        timeline::project(&[], &rows, position).ok().map(filter)
    } else {
        None
    };
    let detached = s.history_detached;
    let t = owner(s);
    let new_index = std::mem::take(&mut t.index_changed);
    t.filters_changed = false;
    t.detached = detached;
    t.resident = owned;
    let tools_changed = t.folded_tools != folded_tools;
    match projected {
        Ok((has_raw, markers, folded)) => {
            let mut changed = std::mem::take(&mut t.projection_error);
            if tools_changed
                || has_raw != t.has_raw_markers
                || markers != t.markers
                || folded != t.folded
            {
                t.folded_tools = folded_tools;
                t.has_raw_markers = has_raw;
                t.markers = markers;
                t.folded = folded;
                t.version = t.version.wrapping_add(1);
                t.rail.reset_kept();
                filters::reselect(s);
                let filters = crate::settings::timeline_filters(s);
                owner(s).sync_rail(&filters);
                changed = true;
            }
            changed
        }
        Err(e) if e.is::<timeline::UnplacedWindow>() => {
            let changed = !t.projection_error;
            t.projection_error = true;
            t.refresh |= !new_index;
            changed
        }
        Err(_) => {
            let mut changed = !t.projection_error;
            t.projection_error = true;
            if let Some((has_raw, markers, folded)) = fallback
                && (tools_changed
                    || has_raw != t.has_raw_markers
                    || markers != t.markers
                    || folded != t.folded)
            {
                t.folded_tools = folded_tools;
                t.has_raw_markers = has_raw;
                t.markers = markers;
                t.folded = folded;
                t.version = t.version.wrapping_add(1);
                t.rail.reset_kept();
                filters::reselect(s);
                let filters = crate::settings::timeline_filters(s);
                owner(s).sync_rail(&filters);
                changed = true;
            }
            changed
        }
    }
}
