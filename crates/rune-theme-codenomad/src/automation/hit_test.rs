use super::{DropTarget, LiveTarget, STATUS_TRIGGER_ID_PREFIX};
use rune::{ElementInfo, Pick, Picked, Runtime};

const RECT_TOLERANCE: f32 = 2.0;

pub(super) fn element_name(element: &ElementInfo) -> Option<&str> {
    element.label.as_deref().or(element.text.as_deref())
}

pub(super) fn resolve_wheel_point<S: 'static>(
    rt: &Runtime<S>,
    target: Option<&LiveTarget>,
    fallback_point: Option<[f32; 2]>,
) -> Result<(f32, f32), String> {
    if let Some(target) = target {
        return resolve_visible_unoccluded_point(rt, target, "scroll");
    }
    let (vw, vh) = rt.viewport();
    if vw <= 0.0 || vh <= 0.0 {
        return Err("CodeNomad window viewport has zero size".to_owned());
    }
    if let Some([x, y]) = fallback_point
        && x >= 0.0
        && x < vw
        && y >= 0.0
        && y < vh
    {
        return Ok((x, y));
    }
    Ok((vw * 0.5, vh * 0.5))
}

/// Resolve the visible centre of `target` in view points and verify it is neither clipped off
/// screen, hidden/inert, nor covered by another element or modal.
pub(super) fn resolve_visible_unoccluded_point<S: 'static>(
    rt: &Runtime<S>,
    target: &LiveTarget,
    verb: &str,
) -> Result<(f32, f32), String> {
    resolve_point(rt, target, verb, None)
}

pub(super) fn resolve_point<S: 'static>(
    rt: &Runtime<S>,
    target: &LiveTarget,
    verb: &str,
    drop_target: Option<&DropTarget>,
) -> Result<(f32, f32), String> {
    let elements = rt.elements();
    let matched = if let Some(drop_target) = drop_target {
        let matches = |element: &&ElementInfo| {
            !element.exiting
                && live_key_matches(&elements, element, target)
                && element.role == drop_target.role
        };
        let error = || format!("{} is no longer in the page; inspect again", target.ref_id);
        let mut candidates = elements.iter().filter(matches);
        let element = if drop_target.anonymous.is_some() {
            candidates.find(|element| element.path == drop_target.path)
        } else {
            candidates.next().filter(|_| candidates.next().is_none())
        }
        .ok_or_else(error)?;
        if let Some((commit, name)) = &drop_target.anonymous
            && *commit != rt.stats.commits
        {
            let name = name
                .as_deref()
                .filter(|name| !name.is_empty())
                .ok_or_else(error)?;
            let has_name = |element: &&ElementInfo| element_name(element) == Some(name);
            if !has_name(&element)
                || elements
                    .iter()
                    .filter(matches)
                    .filter(has_name)
                    .take(2)
                    .count()
                    != 1
            {
                return Err(error());
            }
        }
        Some(element)
    } else {
        find_live_element(&elements, target)
    };
    let (vw, vh) = rt.viewport();

    let (raw_rect, visible_rect, target_path) = if let Some(el) = matched {
        if el.exiting {
            return Err(format!(
                "{} is no longer in the page; inspect again",
                target.ref_id
            ));
        }
        if el.opacity <= 0.0 || el.layer_opacity <= 0.0 {
            return Err(format!("{} is not visible", target.ref_id));
        }
        if el.inert {
            return Err(format!(
                "{} is covered or inert; close any open dialog or overlay first, then inspect again",
                target.ref_id
            ));
        }
        (el.rect, el.visible, Some(el.path.as_str()))
    } else if status_header_key(target).is_none()
        && let Some(bounds) = target.bounds
    {
        (bounds, bounds, None)
    } else {
        return Err(format!("{} has no visible box to {verb}", target.ref_id));
    };

    if raw_rect[2] <= 0.0 || raw_rect[3] <= 0.0 {
        return Err(format!("{} has no visible box to {verb}", target.ref_id));
    }

    let x0 = visible_rect[0].max(0.0);
    let y0 = visible_rect[1].max(0.0);
    let x1 = (visible_rect[0] + visible_rect[2]).min(vw);
    let y1 = (visible_rect[1] + visible_rect[3]).min(vh);
    if x1 <= x0 || y1 <= y0 {
        return Err(format!(
            "{} is outside the visible viewport; scroll it into view first",
            target.ref_id
        ));
    }

    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;

    check_not_covered(rt, &elements, target, target_path, raw_rect, cx, cy)?;
    Ok((cx, cy))
}

fn check_not_covered<S: 'static>(
    rt: &Runtime<S>,
    elements: &[ElementInfo],
    target: &LiveTarget,
    target_path: Option<&str>,
    target_rect: [f32; 4],
    cx: f32,
    cy: f32,
) -> Result<(), String> {
    let interactive_hit = rt.element_at_with(cx, cy, Pick::new().interactive(true));
    if let Some(hit) = interactive_hit.as_ref() {
        let same_family = match target_path {
            Some(path) => paths_related(hit.path(), path),
            None => rects_nested(hit.rect(), target_rect),
        };
        if !same_family {
            let blocker = describe_picked(hit, elements);
            return Err(format!(
                "{} is covered by {blocker}; close or move it first, then inspect again",
                target.ref_id
            ));
        }
    }

    // Also catch opaque non-interactive overlays painted above the target (e.g. a filled cover
    // card or modal surface without a press handler), while ignoring transparent layout wrappers.
    if let Some(visual_hit) = rt.element_at(cx, cy) {
        let same_family = match target_path {
            Some(path) => paths_related(visual_hit.path(), path),
            None => rects_nested(visual_hit.rect(), target_rect),
        };
        if !same_family
            && let Some(vis_el) = elements.iter().find(|e| e.path == visual_hit.path())
            && is_opaque_cover(vis_el)
        {
            let blocker = describe_element(vis_el);
            return Err(format!(
                "{} is covered by {blocker}; close or move it first, then inspect again",
                target.ref_id
            ));
        }
    }

    // If an active modal sits elsewhere in the tree and blocked `interactive_hit` from reaching
    // our target, refuse instead of clicking behind a modal dialog/listbox.
    if interactive_hit.is_none() && has_blocking_modal(rt, target) {
        return Err(format!(
            "{} is covered by an active modal; close or move it first, then inspect again",
            target.ref_id
        ));
    }

    Ok(())
}

fn has_blocking_modal<S: 'static>(rt: &Runtime<S>, target: &LiveTarget) -> bool {
    if target.in_modal {
        return false;
    }
    fn tree_has_modal(node: &serde_json::Value) -> bool {
        if node
            .get("states")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("modal")))
        {
            return true;
        }
        node.get("children")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|children| children.iter().any(tree_has_modal))
    }
    tree_has_modal(&rt.accessibility_json())
}

fn is_opaque_cover(el: &ElementInfo) -> bool {
    el.fill.a > 0.05 || el.text.is_some() || el.border_color.is_some_and(|c| c.a > 0.05)
}

fn paths_related(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

fn rects_nested(a: [f32; 4], b: [f32; 4]) -> bool {
    rect_contains(a, b, RECT_TOLERANCE) || rect_contains(b, a, RECT_TOLERANCE)
}

fn rect_contains(outer: [f32; 4], inner: [f32; 4], tol: f32) -> bool {
    inner[0] >= outer[0] - tol
        && inner[1] >= outer[1] - tol
        && inner[0] + inner[2] <= outer[0] + outer[2] + tol
        && inner[1] + inner[3] <= outer[1] + outer[3] + tol
}

pub(super) fn find_live_element<'a>(
    elements: &'a [ElementInfo],
    target: &LiveTarget,
) -> Option<&'a ElementInfo> {
    if status_header_key(target).is_some() {
        let mut matches = elements
            .iter()
            .filter(|el| !el.exiting && live_key_matches(elements, el, target));
        return matches.next().filter(|_| matches.next().is_none());
    }
    if let Some(ref key) = target.key
        && !target.key_ambiguous
        && let Some(found) = elements
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key.as_str()))
    {
        return Some(found);
    }

    let bounds = target.bounds?;
    let mut best: Option<(&ElementInfo, f32)> = None;
    for el in elements {
        if el.exiting {
            continue;
        }
        if let Some(ref key) = target.key
            && el.key.as_deref() != Some(key.as_str())
        {
            continue;
        }
        let delta = (el.rect[0] - bounds[0]).abs()
            + (el.rect[1] - bounds[1]).abs()
            + (el.rect[2] - bounds[2]).abs()
            + (el.rect[3] - bounds[3]).abs();
        if delta > RECT_TOLERANCE * 4.0 {
            continue;
        }
        let role_penalty = if el.role == target.role || target.role == "text" && el.text.is_some() {
            0.0
        } else {
            1.0
        };
        let score = delta + role_penalty;
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((el, score));
        }
    }
    best.map(|(el, _)| el)
}

fn status_header_key(target: &LiveTarget) -> Option<&str> {
    target
        .key
        .as_deref()?
        .strip_prefix(STATUS_TRIGGER_ID_PREFIX)
}

pub(super) fn live_key_matches(
    elements: &[ElementInfo],
    element: &ElementInfo,
    target: &LiveTarget,
) -> bool {
    if let Some(header) = status_header_key(target) {
        return element.key.as_deref() == Some("trigger")
            && element.path.rsplit_once('/').is_some_and(|(parent, _)| {
                elements
                    .iter()
                    .any(|el| !el.exiting && el.path == parent && el.key.as_deref() == Some(header))
            });
    }
    element.key == target.key
}

fn describe_picked(picked: &Picked, elements: &[ElementInfo]) -> String {
    if let Some(el) = elements.iter().find(|e| e.path == picked.path()) {
        return describe_element(el);
    }
    if let Some(key) = picked.key() {
        return format!("element {}", serde_json::Value::from(key));
    }
    "another element".to_owned()
}

fn describe_element(el: &ElementInfo) -> String {
    let role = if el.role.is_empty() {
        "element"
    } else {
        el.role
    };
    let name = el
        .label
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| el.text.as_deref().filter(|s| !s.trim().is_empty()))
        .or(el.key.as_deref());
    match name {
        Some(name) => format!("{role} {}", serde_json::Value::from(name)),
        None => role.to_owned(),
    }
}
