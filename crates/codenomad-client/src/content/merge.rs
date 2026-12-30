//! Live/persisted page merging for streaming assistant rows and active tools.
use super::{Part, Reasoning, TextProvenance, Tool, media, text_body, tool_live};
use crate::history::Result;

/// Fast pre-check indicating whether `merge_page` has any overlapping incomplete assistant row
/// or active tool to reconcile, allowing callers to skip cloning `page.rows` on calm pages.
pub fn merge_page_needed(live: &[crate::history::Row], page: &[crate::history::Row]) -> bool {
    if live.is_empty() || page.is_empty() {
        return false;
    }
    let mut live_ids: Option<std::collections::HashSet<&str>> = None;
    let mut probes = 0usize;
    for row in page {
        if row.role != "assistant"
            || (row.completed
                && !row
                    .parts
                    .iter()
                    .any(|p| matches!(p, Part::Tool(t) if t.is_active())))
        {
            continue;
        }
        if probes < 4 {
            probes += 1;
            if live.iter().rev().any(|r| r.id == row.id) {
                return true;
            }
        } else {
            let ids = live_ids.get_or_insert_with(|| live.iter().map(|r| r.id.as_str()).collect());
            if ids.contains(row.id.as_str()) {
                return true;
            }
        }
    }
    false
}

/// Reconciles `rows` against `live` only when an overlapping active assistant row exists,
/// avoiding a full `Vec<Row>` clone on settled pages.
pub fn merge_page_if_needed(live: &[crate::history::Row], rows: &mut Vec<crate::history::Row>) {
    if merge_page_needed(live, rows) {
        let mut merged = rows.clone();
        if merge_page(live, &mut merged).is_ok() {
            *rows = merged;
        }
    }
}

/// Merge open fragments without making an older persisted prefix replace live text.
pub fn merge_page(live: &[crate::history::Row], page: &mut [crate::history::Row]) -> Result<()> {
    if live.is_empty() || page.is_empty() {
        return crate::history::check(page);
    }
    let mut live_by_id: std::collections::HashMap<&str, &crate::history::Row> =
        std::collections::HashMap::with_capacity(live.len());
    for row in live {
        live_by_id.entry(row.id.as_str()).or_insert(row);
    }
    for row in page.iter_mut().filter(|r| r.role == "assistant") {
        // A stand-in is not mixed with the copy it replaces: Copy and Speak follow what is shown.
        if row.parts.contains(&Part::TooLarge) {
            continue;
        }
        if row.completed {
            if let Some(&prior) = live_by_id.get(row.id.as_str())
                && row
                    .parts
                    .iter()
                    .any(|p| matches!(p, Part::Tool(t) if t.is_active()))
            {
                let live_tools: std::collections::HashMap<&str, &std::sync::Arc<Tool>> = prior
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Tool(t) => Some((t.id.as_str(), t)),
                        _ => None,
                    })
                    .collect();
                let row = std::sync::Arc::make_mut(row);
                let mut images = media::remaining_image_bytes(&row.parts, None);
                for part in &mut row.parts {
                    if let Part::Tool(fetched) = part
                        && fetched.is_active()
                        && let Some(live_tool) = live_tools.get(fetched.id.as_str())
                    {
                        tool_live::merge(live_tool, fetched, &mut images);
                    }
                }
            }
            continue;
        }
        let Some(&prior) = live_by_id.get(row.id.as_str()) else {
            continue;
        };
        let row = std::sync::Arc::make_mut(row);
        row.usage = row.usage.or(prior.usage);
        let texts: Vec<_> = prior
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Text(t) => Some(t),
                _ => None,
            })
            .collect();
        let mut ordinal = 0;
        for part in &mut row.parts {
            let Part::Text(fetched) = part else { continue };
            if let Some(live) = texts.get(ordinal) {
                fetched.missing_next |= live.missing_next;
                if fetched.provenance != TextProvenance::Closed
                    && live.text.starts_with(&fetched.text)
                    && (live.text != fetched.text
                        || live.bounded
                        || live.provenance == TextProvenance::Closed)
                {
                    fetched.text.clone_from(&live.text);
                    fetched.text_run_ordinal = fetched.text_run_ordinal.or(live.text_run_ordinal);
                    fetched.provenance = live.provenance;
                    fetched.bounded = live.bounded;
                }
            }
            ordinal += 1;
        }
        let source_keys = part_keys(&prior.parts);
        let mut keys = part_keys(&row.parts);
        let mut images = media::remaining_image_bytes(&row.parts, None);
        for (i, part) in prior.parts.iter().enumerate() {
            if let Some(target) = keys.iter().position(|key| key == &source_keys[i]) {
                match (part, &mut row.parts[target]) {
                    (Part::Tool(live), Part::Tool(fetched)) => {
                        tool_live::merge(live, fetched, &mut images)
                    }
                    (Part::Reasoning(live), Part::Reasoning(fetched))
                        if fetched.provenance != TextProvenance::Closed
                            && live.text.starts_with(&fetched.text)
                            && (live.text.len() > fetched.text.len()
                                || live.units > fetched.units
                                || live.provenance == TextProvenance::Closed) =>
                    {
                        *fetched = Reasoning {
                            part_index: fetched.part_index,
                            run_ordinal: fetched.run_ordinal.or(live.run_ordinal),
                            created: fetched.created.or(live.created),
                            ..live.clone()
                        };
                    }
                    _ => {}
                }
                continue;
            }
            if matches!(
                part,
                Part::Tool(tool)
                    if !tool.is_active() && tool.part_index.is_some()
            ) {
                continue;
            }
            let after = source_keys[..i]
                .iter()
                .rev()
                .find_map(|key| keys.iter().position(|k| k == key));
            let before = source_keys[i + 1..]
                .iter()
                .find_map(|key| keys.iter().position(|k| k == key));
            let count = row.display_parts().len();
            let at = if matches!(part, Part::PriorUsage(_)) {
                count
            } else if count >= 1000 {
                return Err("message part bound reached".into());
            } else {
                after.map(|p| p + 1).or(before).unwrap_or(count)
            };
            let mut inserted = part.clone();
            if let Part::Tool(tool) = &mut inserted {
                media::fit_images(tool, &mut images);
            }
            row.parts.insert(at, inserted);
            keys.insert(at, source_keys[i].clone());
        }
        row.body = text_body(&row.parts);
    }
    crate::history::check(page)
}

#[derive(Clone, PartialEq, Eq)]
enum PartKey {
    Text(usize),
    Tool(String),
    Reasoning(usize),
    SubagentReport(String),
    System,
    Shell,
    Skill(String),
    File(String),
    PriorUsage,
    TooLarge,
}

fn part_keys(parts: &[Part]) -> Vec<PartKey> {
    let mut ordinal = 0;
    parts
        .iter()
        .map(|p| match p {
            Part::Text(_) => {
                let key = PartKey::Text(ordinal);
                ordinal += 1;
                key
            }
            Part::Tool(t) => PartKey::Tool(t.id.clone()),
            Part::Reasoning(part) => PartKey::Reasoning(part.ordinal),
            Part::SubagentReport(report) => PartKey::SubagentReport(report.child.clone()),
            Part::System(_) => PartKey::System,
            Part::Shell(_) => PartKey::Shell,
            Part::Skill(s) => PartKey::Skill(s.id.clone()),
            Part::File(f) => PartKey::File(f.id.clone()),
            Part::PriorUsage(_) => PartKey::PriorUsage,
            Part::TooLarge => PartKey::TooLarge,
        })
        .collect()
}
