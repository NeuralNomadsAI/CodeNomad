use super::{Page, Result, Row, bounds::check};
use crate::content::Part;
use std::sync::Arc;

/// The server's ordered overlap is the continuity proof; IDs never determine ordering.
pub fn join(left: &[Row], right: &[Row]) -> Result<Vec<Row>> {
    if left.is_empty() {
        check(right)?;
        return Ok(right.to_vec());
    }
    if right.is_empty() {
        check(left)?;
        return Ok(left.to_vec());
    }
    let overlap = overlap(left, right)?;
    let prefix = left.len() - overlap;
    let mut rows = left[..prefix].to_vec();
    rows.extend_from_slice(right);
    // A page-head total includes the retained prefix. Walk that prefix locally
    // so omissions still apply, keeping only the intervening filtered work.
    reconcile_usage(left, &mut rows, prefix);
    check(&rows)?;
    Ok(rows)
}

fn reconcile_usage(left: &[Row], rows: &mut [Row], prefix: usize) {
    let relevant = |r: &Row| r.role == "assistant" || r.starts_usage_turn();
    let previous = left[..prefix].iter().rfind(|r| relevant(r));
    let offset = rows[prefix..].iter().position(relevant);
    let index = offset.map_or(rows.len() - 1, |i| prefix + i);
    let row = &mut rows[index];
    if row.starts_usage_turn() {
        return;
    }
    if let Some(old) = left.get(index) {
        if row.role == "assistant" && old.role == "assistant" {
            reconcile_shared_usage(old, row, previous.is_some_and(|r| r.role == "assistant"));
        }
        return;
    }
    let Some(previous) = previous else {
        return;
    };
    let Some((after, usage)) = row.projection().and_then(|p| p.prior_gap.as_ref()) else {
        return;
    };
    let cursor = left.last().unwrap();
    let gap = if after.as_ref() == previous.id {
        *usage
    } else if after.as_ref() == cursor.id
        && let Some((start, carry)) = cursor.projection().and_then(|p| p.prior_gap.as_ref())
        && start.as_ref() == previous.id
    {
        carry.plus(*usage)
    } else {
        return;
    };
    let assistant = row.role == "assistant";
    if let Some(Part::PriorUsage(p)) = Arc::make_mut(row).parts.last_mut() {
        if assistant {
            p.prior = gap;
            p.has_prior = true;
            p.prior_turn_complete = false;
            p.prior_gap = None;
        } else {
            // A whole continuation page can consist of notices.
            p.prior_gap = Some((previous.id.as_str().into(), gap));
        }
    }
}

// Only the first shared assistant can have a different predecessor on the
// two pages. Preserve the interval, never the older fragments or their markers.
fn reconcile_shared_usage(old: &Row, row: &mut Row, retained_assistant: bool) {
    let left = old.projection().filter(|p| p.has_prior);
    let right = row.projection();
    let use_left = match right.filter(|p| p.has_prior) {
        None => left.is_some(),
        Some(p) => {
            p.prior_turn_complete
                && retained_assistant
                && !left.is_some_and(|p| p.prior_turn_complete)
        }
    };
    if !use_left {
        return;
    }
    let mut metadata = right.cloned().unwrap_or_default();
    metadata.prior = left.map(|p| p.prior).unwrap_or_default();
    metadata.has_prior = left.is_some();
    metadata.prior_turn_complete = left.is_some_and(|p| p.prior_turn_complete);
    metadata.prior_gap = None;
    let parts = &mut Arc::make_mut(row).parts;
    if let Some(Part::PriorUsage(p)) = parts.last_mut() {
        *p = metadata;
    } else {
        parts.push(Part::PriorUsage(metadata));
    }
}

fn overlap(left: &[Row], right: &[Row]) -> Result<usize> {
    (1..=left.len().min(right.len()))
        .rev()
        .find(|&n| {
            left[left.len() - n..]
                .iter()
                .zip(&right[..n])
                .all(|(a, b)| a.id == b.id)
        })
        .ok_or_else(|| "history windows lost their overlap".into())
}

pub(crate) fn edge_page(
    page: &Page,
    shown: &[Row],
    edge: crate::transport::HistoryEdge,
) -> Result<()> {
    use crate::transport::HistoryEdge;
    check(&page.rows)?;
    let anchor = match edge {
        HistoryEdge::Oldest if page.older.is_some() => {
            return Err("oldest history has an older cursor".into());
        }
        HistoryEdge::Oldest => return Ok(()),
        HistoryEdge::Before => shown.first(),
        HistoryEdge::After => shown.last(),
    };
    if !shown.is_empty()
        && !page.rows.is_empty()
        && !page
            .rows
            .iter()
            .any(|row| anchor.is_some_and(|anchor| anchor.id == row.id))
    {
        return Err("history windows lost their overlap".into());
    }
    Ok(())
}

/// True when every row present in both snapshots keeps the same relative order.
pub fn order_consistent(left: &[Row], right: &[Row]) -> bool {
    let mut positions = std::collections::HashMap::with_capacity(left.len());
    for (index, row) in left.iter().enumerate() {
        positions.insert(row.id.as_str(), index);
    }
    let mut previous = None;
    for row in right {
        if let Some(&index) = positions.get(row.id.as_str()) {
            if previous.is_some_and(|prior| index <= prior) {
                return false;
            }
            previous = Some(index);
        }
    }
    true
}
