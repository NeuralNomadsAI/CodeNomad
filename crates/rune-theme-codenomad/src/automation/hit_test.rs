use super::{DropTarget, LiveTarget, STATUS_TRIGGER_ID_PREFIX};
use rune::rune_json::Value;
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
    let stale = || format!("{} is no longer in the page; inspect again", target.ref_id);
    let el = if let Some(drop_target) = drop_target {
        let matches = |element: &&ElementInfo| {
            !element.exiting
                && live_key_matches(&elements, element, target)
                && element.role == drop_target.role
        };
        let mut candidates = elements.iter().filter(matches);
        let element = if drop_target.anonymous.is_some() {
            candidates.find(|element| element.path == drop_target.path)
        } else {
            candidates.next().filter(|_| candidates.next().is_none())
        }
        .ok_or_else(stale)?;
        if let Some((commit, name)) = &drop_target.anonymous
            && *commit != rt.stats.commits
        {
            let name = name
                .as_deref()
                .filter(|name| !name.is_empty())
                .ok_or_else(stale)?;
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
                return Err(stale());
            }
        }
        element
    } else {
        find_live_element(&elements, target).ok_or_else(stale)?
    };
    let (vw, vh) = rt.viewport();

    if el.opacity <= 0.0 || el.layer_opacity <= 0.0 {
        return Err(format!("{} is not visible", target.ref_id));
    }
    if el.inert {
        return Err(format!(
            "{} is covered or inert; close any open dialog or overlay first, then inspect again",
            target.ref_id
        ));
    }
    if el.rect[2] <= 0.0 || el.rect[3] <= 0.0 {
        return Err(format!("{} has no visible box to {verb}", target.ref_id));
    }

    let visible_rect = el.visible;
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

    check_hit(rt, &elements, target, el, cx, cy)?;
    Ok((cx, cy))
}

fn check_hit<S: 'static>(
    rt: &Runtime<S>,
    elements: &[ElementInfo],
    target: &LiveTarget,
    el: &ElementInfo,
    cx: f32,
    cy: f32,
) -> Result<(), String> {
    let tree = std::cell::LazyCell::new(|| rt.accessibility_json());
    if let Some(name) = &target.slot_name
        && !native_name_matches(&tree, el, &target.role, name)
    {
        return Err(format!(
            "{} is no longer in the page; inspect again",
            target.ref_id
        ));
    }
    let interactive_hit = rt.element_at_with(cx, cy, Pick::new().interactive(true));
    if let Some(hit) = interactive_hit.as_ref()
        && !paths_related(hit.path(), &el.path)
    {
        let blocker = describe_picked(hit, elements);
        return Err(format!(
            "{} is covered by {blocker}; close or move it first, then inspect again",
            target.ref_id
        ));
    }

    // Also catch opaque non-interactive overlays painted above the target (e.g. a filled cover
    // card or modal surface without a press handler), while ignoring transparent layout wrappers.
    if let Some(visual_hit) = rt.element_at(cx, cy)
        && !paths_related(visual_hit.path(), &el.path)
        && let Some(vis_el) = elements.iter().find(|e| e.path == visual_hit.path())
        && is_opaque_cover(vis_el)
    {
        let blocker = describe_element(vis_el);
        return Err(format!(
            "{} is covered by {blocker}; close or move it first, then inspect again",
            target.ref_id
        ));
    }

    // If an active modal sits elsewhere in the tree and blocked `interactive_hit` from reaching
    // our target, refuse instead of clicking behind a modal dialog/listbox.
    if interactive_hit.is_none() && !target.in_modal && tree_has_modal(&tree) {
        return Err(format!(
            "{} is covered by an active modal; close or move it first, then inspect again",
            target.ref_id
        ));
    }

    Ok(())
}

fn tree_has_modal(node: &Value) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("modal")))
        || node["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(tree_has_modal))
}

// Use Rune's computed name, not the element's text (which may be an editable value).
fn native_name_matches(node: &Value, el: &ElementInfo, role: &str, name: &str) -> bool {
    if node["role"].as_str().map(canonical_role) == Some(role)
        && node["key"].as_str() == el.key.as_deref()
        && let Some(bounds) = node["bounds"].as_array()
        && bounds.len() == 4
        && bounds.iter().zip(el.rect).all(|(a, b)| {
            a.as_f64()
                .is_some_and(|a| (a as f32 - b).abs() <= RECT_TOLERANCE)
        })
    {
        // Match snapshot::clean_text without copying or clipping the name.
        let live = &node["name"];
        if let Some(n) = live.as_f64().filter(|n| n.is_finite()) {
            return n.to_string() == name;
        }
        return live
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .eq(name.split_whitespace());
    }
    node["children"].as_array().is_some_and(|children| {
        children
            .iter()
            .any(|child| native_name_matches(child, el, role, name))
    })
}

fn is_opaque_cover(el: &ElementInfo) -> bool {
    el.fill.a > 0.05 || el.text.is_some() || el.border_color.is_some_and(|c| c.a > 0.05)
}

fn paths_related(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn find_live_element<'a>(
    elements: &'a [ElementInfo],
    target: &LiveTarget,
) -> Option<&'a ElementInfo> {
    // Only a unique key survives reflow.
    let mut candidates = elements
        .iter()
        .filter(|el| !el.exiting && live_key_matches(elements, el, target));
    if target.slot_name.is_none() {
        target.key.as_ref()?;
        let el = candidates.next()?;
        return (candidates.next().is_none() && role_matches(el, &target.role)).then_some(el);
    }
    let bounds = target.bounds?;
    let mut matches = candidates.filter(|el| {
        role_matches(el, &target.role)
            && el
                .rect
                .iter()
                .zip(bounds)
                .all(|(a, b)| (a - b).abs() <= RECT_TOLERANCE)
    });
    matches.next().filter(|_| matches.next().is_none())
}

fn role_matches(el: &ElementInfo, role: &str) -> bool {
    if el.role == role {
        return true;
    }
    // Rune's implicit roles also depend on the element's content.
    let live = match el.role {
        "" if el.edit_range.is_some() => "textbox",
        "" | "time" if el.text.is_some() => "text",
        "separator" => "splitter",
        other => canonical_role(other),
    };
    live == role
}

/// Common role for inspected AccessKit nodes and their live Rune elements.
pub fn canonical_role(raw: &str) -> &str {
    match raw {
        "label" => "text",
        "default-button" => "button",
        "text-input" | "multiline-text-input" | "password-input" => "textbox",
        "search-input" => "searchbox",
        "check-box" => "checkbox",
        "radio-button" => "radio",
        "list-box" => "listbox",
        "list-box-option" | "menu-list-option" => "option",
        "combo-box" | "editable-combo-box" => "combobox",
        "spin-button" => "spinbutton",
        "progress-indicator" => "progressbar",
        "tab-list" => "tablist",
        "tab-panel" => "tabpanel",
        "menu-item" => "menuitem",
        "menu-item-check-box" => "menuitemcheckbox",
        "menu-item-radio" => "menuitemradio",
        "tree-item" => "treeitem",
        "list-item" => "listitem",
        "grid-cell" => "gridcell",
        "column-header" => "columnheader",
        "row-header" => "rowheader",
        "alert-dialog" => "alertdialog",
        "radio-group" => "radiogroup",
        "row-group" => "rowgroup",
        "tree-grid" => "treegrid",
        "menu-bar" => "menubar",
        "content-info" => "contentinfo",
        "generic-container" => "generic",
        "scroll-view" => "group",
        "img" => "image",
        other => other,
    }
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
