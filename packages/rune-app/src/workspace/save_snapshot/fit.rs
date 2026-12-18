use super::super::{
    Error, MAX_BYTES, MAX_STRINGS, Snapshot, Tab, drop_excess_project_names, encode,
    project_name_drop_order, snapshot_budget::choose, snapshot_bytes, snapshot_string_units,
};
use super::mixed_tier::{MAX_DP_CELLS, MixedAction, TextItem, select_mixed_tier};
use super::{part_bytes, priority};
use crate::composer::draft_storage::SavedParts;

pub(super) fn fit_text(snapshot: &mut Snapshot) -> Result<(), Error> {
    drop_excess_project_names(snapshot)?;
    let excess = snapshot_string_units(snapshot)?.saturating_sub(MAX_STRINGS);
    if excess == 0 {
        return Ok(());
    }
    let mut items = Vec::new();
    for (tab, entry) in snapshot.tabs.iter().enumerate() {
        let Tab::Workspace(saved) = entry else {
            continue;
        };
        let active = snapshot.active == Some(tab);
        for (id, text) in &saved.drafts {
            let id_units = id.encode_utf16().count();
            let text_only_units = id_units + text.encode_utf16().count();
            let has_attachment = saved.attachment_drafts.contains(id);
            items.push(TextItem {
                tab,
                id: id.clone(),
                priority: priority(active, saved, id),
                text_only_units,
                whole_units: if has_attachment {
                    text_only_units + id_units
                } else {
                    text_only_units
                },
                has_text: true,
                has_attachment,
            });
        }
        for id in &saved.attachment_drafts {
            if saved.drafts.contains_key(id) {
                continue;
            }
            let id_units = id.encode_utf16().count();
            items.push(TextItem {
                tab,
                id: id.clone(),
                priority: priority(active, saved, id),
                text_only_units: id_units,
                whole_units: id_units,
                has_text: false,
                has_attachment: true,
            });
        }
    }
    let max_tier = items.iter().map(|item| item.priority).max().unwrap_or(0);
    for tier in 0..=max_tier {
        // First try preserving every attachment marker (mixed and standalone) across all
        // priorities <= `tier` by shedding only text.
        let text_weights: Vec<(u8, usize)> = items
            .iter()
            .map(|item| {
                (
                    item.priority,
                    if item.priority > tier || !item.has_text {
                        0
                    } else {
                        item.text_only_units
                    },
                )
            })
            .collect();
        if let Some(selected) = choose(&text_weights, excess) {
            for index in selected {
                let item = &items[index];
                if let Tab::Workspace(saved) = &mut snapshot.tabs[item.tab] {
                    saved.drafts.remove(&item.id);
                    if let Some(parts) = saved.attachment_parts.get_mut(&item.id) {
                        parts.mark_incomplete();
                    }
                }
            }
            return Ok(());
        }

        // Shedding text and standalone markers at `<= tier` cannot cover `excess`: choose
        // Keep / TextOnly / DropWhole per draft across all `priority <= tier`.
        let eligible: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| (item.priority <= tier).then_some(idx))
            .collect();
        let Some(actions) = select_mixed_tier(&items, &eligible, excess, MAX_DP_CELLS) else {
            continue;
        };
        for (row, action) in actions.into_iter().enumerate() {
            let item = &items[eligible[row]];
            match action {
                MixedAction::Keep => {}
                MixedAction::TextOnly => {
                    if let Tab::Workspace(saved) = &mut snapshot.tabs[item.tab] {
                        saved.drafts.remove(&item.id);
                        if let Some(parts) = saved.attachment_parts.get_mut(&item.id) {
                            parts.mark_incomplete();
                        }
                    }
                }
                MixedAction::DropWhole => {
                    if let Tab::Workspace(saved) = &mut snapshot.tabs[item.tab] {
                        if item.has_text {
                            saved.drafts.remove(&item.id);
                        }
                        if item.has_attachment {
                            saved.attachment_drafts.remove(&item.id);
                            saved.attachment_parts.remove(&item.id);
                        }
                    }
                }
            }
        }
        return Ok(());
    }
    Err(Error::Limit)
}

pub(super) fn fit_parts(snapshot: &mut Snapshot) -> Result<Vec<u8>, Error> {
    let mut bytes = snapshot_bytes(snapshot)?;
    if bytes.len() > MAX_BYTES {
        for index in project_name_drop_order(snapshot) {
            let changed = match &mut snapshot.tabs[index] {
                Tab::Workspace(saved) => saved.project_name.take().is_some(),
                Tab::Blank | Tab::SideCar(_) => false,
            };
            if changed {
                bytes = snapshot_bytes(snapshot)?;
                if bytes.len() <= MAX_BYTES {
                    return Ok(bytes);
                }
            }
        }
    }
    let excess = bytes.len().saturating_sub(MAX_BYTES);
    if excess == 0 {
        return Ok(bytes);
    }
    let mut payloads = Vec::new();
    for (tab, entry) in snapshot.tabs.iter().enumerate() {
        let Tab::Workspace(saved) = entry else {
            continue;
        };
        for (id, parts) in &saved.attachment_parts {
            let size = part_bytes(parts)?;
            let mut trimmed = parts.clone();
            let trim = if trimmed.discard_pasted_text() {
                size.saturating_sub(part_bytes(&trimmed)?)
            } else {
                0
            };
            let clear = size.saturating_sub(part_bytes(&SavedParts::missing())?);
            payloads.push((
                tab,
                id.clone(),
                priority(snapshot.active == Some(tab), saved, id),
                trim,
                trimmed,
                clear,
            ));
        }
    }
    let max_tier = payloads.iter().map(|p| p.2).max().unwrap_or(0);
    for tier in 0..=max_tier {
        for only_paste in [true, false] {
            let weights = payloads
                .iter()
                .map(|(_, _, priority, trim, _, clear)| {
                    (
                        *priority,
                        if *priority > tier {
                            0
                        } else if only_paste {
                            *trim
                        } else {
                            *clear
                        },
                    )
                })
                .collect::<Vec<_>>();
            let Some(selected) = choose(&weights, excess) else {
                continue;
            };
            for index in selected {
                let (tab, id, _, _, trimmed, _) = &payloads[index];
                if let Tab::Workspace(saved) = &mut snapshot.tabs[*tab] {
                    saved.attachment_parts.insert(
                        id.clone(),
                        if only_paste {
                            trimmed.clone()
                        } else {
                            SavedParts::missing()
                        },
                    );
                }
            }
            return encode(snapshot);
        }
    }
    Err(Error::Limit)
}
