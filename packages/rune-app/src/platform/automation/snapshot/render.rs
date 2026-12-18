//! Budget measurement, fair sibling allocation, and outline line emission.
use super::{
    CapturedTree, RefStore, RenderedSnapshot, SnapshotOptions,
    format::{normalize, quote},
    view::{BuildContext, ViewNode, build_views, filter_view},
};

const REF_COST: usize = 10;

enum Emitted<'a> {
    View { view: &'a ViewNode, budget: usize },
    More(usize),
}

pub(crate) fn render_snapshot(
    tree: &CapturedTree,
    refs: &mut RefStore,
    options: SnapshotOptions<'_>,
) -> Result<RenderedSnapshot, String> {
    if options.root_ref.is_none() && options.query.is_none() {
        refs.retain_live(tree);
    }

    let root = if let Some(root_ref) = options.root_ref {
        let Some(target) = refs.get(root_ref) else {
            return Err(format!(
                "{root_ref} is no longer in the page; inspect again"
            ));
        };
        let identity = target.identity.clone();
        tree.root
            .find_by_identity(&identity)
            .ok_or_else(|| format!("{root_ref} is no longer in the page; inspect again"))?
    } else {
        &tree.root
    };

    let mut forest = build_views(root, &BuildContext::default());
    let raw_query = options.query.map(str::trim).filter(|q| !q.is_empty());
    if let Some(query) = raw_query {
        let needle = normalize(query);
        forest = forest
            .into_iter()
            .flat_map(|item| filter_view(item, &needle))
            .collect();
    }

    let total = measure_forest(&mut forest, 0, REF_COST + refs.namespace.len());
    if forest.is_empty() {
        let text = match raw_query {
            Some(query) => format!("No element matches {}", quote(query)),
            None => "No accessible elements found".to_owned(),
        };
        return Ok(RenderedSnapshot {
            text,
            collapsed: 0,
            total: 0,
            shown: 0,
        });
    }

    let budget = options.budget.max(200);
    let mut lines = Vec::new();
    let mut collapsed = 0usize;
    let mut shown = 0usize;

    let top = allocate(&forest, 0, budget).unwrap_or_else(|| {
        let mut fallback = vec![Emitted::View {
            view: &forest[0],
            budget: minimum(&forest[0]),
        }];
        if forest.len() > 1 {
            fallback.push(Emitted::More(forest.len() - 1));
        }
        fallback
    });
    emit_list(&top, 0, refs, &mut lines, &mut collapsed, &mut shown);

    Ok(RenderedSnapshot {
        text: lines.join("\n"),
        collapsed,
        total,
        shown,
    })
}

fn measure_forest(items: &mut [ViewNode], depth: usize, ref_cost: usize) -> usize {
    let mut total = 0;
    for item in items.iter_mut() {
        let inside = measure_forest(&mut item.children, depth + 1, ref_cost);
        item.node_count = 1 + inside;
        let child_full: usize = item.children.iter().map(|child| child.full).sum();
        item.own = depth * 2 + 3 + utf16_len(&item.head) + utf16_len(&item.tail) + ref_cost;
        item.full = item.own + child_full;
        total += item.node_count;
    }
    total
}

fn minimum(item: &ViewNode) -> usize {
    item.own
        + if item.children.is_empty() {
            0
        } else {
            utf16_len(&hidden_suffix(item.node_count - 1))
        }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn allocate<'a>(items: &'a [ViewNode], depth: usize, budget: usize) -> Option<Vec<Emitted<'a>>> {
    if items.is_empty() {
        return Some(Vec::new());
    }
    let minimums: Vec<usize> = items.iter().map(minimum).collect();
    let floor: usize = minimums.iter().sum();
    if floor <= budget {
        let mut low = 0usize;
        let mut high = items.iter().map(|item| item.full).max().unwrap_or(0);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            let share: usize = items
                .iter()
                .enumerate()
                .map(|(index, item)| item.full.min(minimums[index].max(middle)))
                .sum();
            if share <= budget {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        return Some(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| Emitted::View {
                    view: item,
                    budget: item.full.min(minimums[index].max(low)),
                })
                .collect(),
        );
    }

    let gap = depth * 2 + 16;
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut used = gap;
    let mut front = 0usize;
    let mut back = items.len();
    while front < back {
        let from_front = head.len() <= tail.len();
        let index = if from_front { front } else { back - 1 };
        if used + minimums[index] > budget {
            break;
        }
        used += minimums[index];
        if from_front {
            head.push(front);
            front += 1;
        } else {
            back -= 1;
            tail.push(back);
        }
    }
    if head.is_empty() && tail.is_empty() {
        return None;
    }
    tail.reverse();
    let omitted = items.len() - head.len() - tail.len();
    let mut out = Vec::with_capacity(head.len() + tail.len() + usize::from(omitted > 0));
    for index in head {
        out.push(Emitted::View {
            view: &items[index],
            budget: minimums[index],
        });
    }
    if omitted > 0 {
        out.push(Emitted::More(omitted));
    }
    for index in tail {
        out.push(Emitted::View {
            view: &items[index],
            budget: minimums[index],
        });
    }
    Some(out)
}

fn emit_list(
    items: &[Emitted<'_>],
    depth: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    collapsed: &mut usize,
    shown: &mut usize,
) {
    for item in items {
        match item {
            Emitted::More(count) => {
                lines.push(format!("{}- (+{count} more)", indent(depth)));
                *collapsed += 1;
            }
            Emitted::View { view, budget } => {
                render_view(view, depth, *budget, refs, lines, collapsed, shown);
            }
        }
    }
}

fn render_view(
    item: &ViewNode,
    depth: usize,
    budget: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    collapsed: &mut usize,
    shown: &mut usize,
) {
    if item.full <= budget {
        emit_full(item, depth, refs, lines, shown);
        return;
    }
    let child_budget = budget.saturating_sub(item.own);
    let Some(layout) = allocate(&item.children, depth + 1, child_budget) else {
        emit_line(
            item,
            depth,
            &hidden_suffix(item.node_count - 1),
            refs,
            lines,
            shown,
        );
        *collapsed += 1;
        return;
    };
    emit_line(item, depth, "", refs, lines, shown);
    emit_list(&layout, depth + 1, refs, lines, collapsed, shown);
}

fn emit_full(
    item: &ViewNode,
    depth: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    shown: &mut usize,
) {
    emit_line(item, depth, "", refs, lines, shown);
    for child in &item.children {
        emit_full(child, depth + 1, refs, lines, shown);
    }
}

fn emit_line(
    item: &ViewNode,
    depth: usize,
    suffix: &str,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    shown: &mut usize,
) {
    let ref_id = refs.issue(&item.identity, item.target.clone());
    lines.push(format!(
        "{}- {} [{ref_id}]{}{suffix}",
        indent(depth),
        item.head,
        item.tail
    ));
    *shown += 1;
}

fn hidden_suffix(count: usize) -> String {
    format!(" (+{count} hidden)")
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}
