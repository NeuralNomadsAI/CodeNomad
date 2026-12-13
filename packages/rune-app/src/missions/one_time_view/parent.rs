use crate::{
    missions::{
        directory::Panel,
        one_time::{CreateDraft, CreatePicker, EditDraft},
        view::{Scoped, display_row_title},
    },
    strings::t,
};
use rune::El;
use rune_theme_codenomad::settings as chrome;
use std::collections::{HashMap, HashSet};

pub(super) fn picker<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    edit: Option<&EditDraft>,
    locked: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let mut excluded = HashSet::new();
    if let Some(edit) = edit {
        let mut children = HashMap::<&str, Vec<&str>>::new();
        for row in &ui.summaries {
            if let Some(parent) = row.parent_id.as_deref() {
                children.entry(parent).or_default().push(&row.id);
            }
        }
        let mut stack = vec![edit.mission_id.as_str()];
        while let Some(id) = stack.pop() {
            if excluded.insert(id)
                && let Some(rows) = children.remove(id)
            {
                stack.extend(rows);
            }
        }
    }
    let mut labels = vec![t("missions.create.parentNone").to_owned()];
    let mut ids = vec![None];
    let mut used = HashSet::from([labels[0].clone()]);
    for row in &ui.summaries {
        if excluded.contains(row.id.as_str()) {
            continue;
        }
        let title = display_row_title(row);
        let mut label = title.to_string();
        while !used.insert(label.clone()) {
            label = format!("{label} ({})", row.id);
        }
        labels.push(label);
        ids.push(Some(row.id.clone()));
    }
    let current = ids
        .iter()
        .position(|id| id == &draft.parent_id)
        .map(|index| labels[index].as_str())
        .or(draft.parent_id.as_deref());
    let refs = labels.iter().map(String::as_str).collect::<Vec<_>>();
    let locked = locked || edit.is_some_and(|e| e.initial.is_none());
    let open = !locked && draft.open_picker == Some(CreatePicker::Parent);
    let toggle = owner.clone();
    let close = owner.clone();
    let picker = chrome::full_picker(
        "mission-one-time-parent",
        t("missions.create.parent"),
        &refs,
    )
    .current(current)
    .disabled(locked)
    .open(open)
    .on_toggle(move |s: &mut S| {
        if let Some(d) = toggle.get(s).0.and_then(|p| p.one_time.form_mut()) {
            d.set_open_picker((!open).then_some(CreatePicker::Parent));
        }
    })
    .on_close(move |s: &mut S| {
        if let Some(d) = close.get(s).0.and_then(|p| p.one_time.form_mut()) {
            d.set_open_picker(None);
        }
    })
    .on_choose(move |s: &mut S, value, _| {
        if let Some(d) = owner.get(s).0.and_then(|p| p.one_time.form_mut())
            && let Some(index) = labels.iter().position(|item| item == value)
        {
            d.parent_id = ids[index].clone();
            d.validation_error = None;
            d.set_open_picker(None);
        }
    });
    chrome::build_picker(picker, layers)
}
