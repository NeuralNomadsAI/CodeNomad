//! The floating list itself: favorites toggle, sections, rows with stars, keys and footer.
use super::{
    Entry, Host,
    groups::{PickerFilter, flat_choices, is_favorite, visible_groups},
    ref_pair,
};
use crate::strings::t;
use rune::{El, Key, KeyEvent, Tx, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space,
    composer::model_picker::{self, ModelPickerFrame},
    layout::Layout,
};
use std::collections::HashSet;
use std::rc::Rc;

/// What one frame of an open list shows.
pub(crate) struct Listing<'a> {
    pub entries: Rc<Vec<Entry>>,
    pub search: &'a TextEdit,
    /// The chosen model reference, `None` for the "no model" row.
    pub current: Option<&'a serde_json::Value>,
    pub active: (Option<usize>, Option<&'a (String, String)>),
    /// Keep a hidden model listed while it is the current one.
    pub keep_current: bool,
    pub disabled: bool,
    pub frame: &'static ModelPickerFrame,
    pub anchor: &'a str,
    pub label: &'a str,
    pub viewport_width: Option<f32>,
}

pub(crate) fn picker_step(key: &Key, index: usize, len: usize, in_search: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        Key::Down => Some((index + 1) % len),
        Key::Up => Some((index + len - 1) % len),
        Key::Home if !in_search => Some(0),
        Key::End if !in_search => Some(len - 1),
        _ => None,
    }
}

fn highlight_model<H: Host>(host: &H, s: &mut H::State, index: usize, model: Option<&Entry>) {
    if let Some((active, id)) = host.highlight(s) {
        *active = Some(index);
        *id = model.map(|m| (m.provider_id.clone(), m.model_id.clone()));
    }
}

fn highlighted_model(
    active: Option<usize>,
    id: Option<&(String, String)>,
    all: &[Entry],
    flat: &[usize],
    default: usize,
) -> usize {
    let Some(index) = active else {
        return default;
    };
    id.and_then(|(provider, id)| {
        flat.iter()
            .position(|&i| all[i].provider_id == *provider && all[i].model_id == *id)
    })
    .unwrap_or(index.min(flat.len().saturating_sub(1)))
}

fn searching<H: Host>(host: &H, s: &mut H::State) -> bool {
    !host.search(s).text.trim().is_empty()
}

pub(crate) fn overlay<H: Host>(host: H, listing: Listing<'_>, layer: &mut Vec<El>) {
    let host = Rc::new(host);
    let all = listing.entries;
    let frame = listing.frame;
    let disabled = listing.disabled;
    let current = listing.current;
    let current_pair = current.and_then(ref_pair);
    let is_current = |item: &Entry| {
        if item.default {
            return current.is_none();
        }
        current_pair == Some((item.provider_id.as_str(), item.model_id.as_str()))
            || (current_pair.is_none() && Some(&item.reference) == current)
    };
    let query = listing.search.text.trim().to_lowercase();
    let preferences = host.preferences();
    let favorites_vec = preferences.favorites();
    let favorites: HashSet<(&str, &str)> = favorites_vec
        .iter()
        .map(|(p, m)| (p.as_str(), m.as_str()))
        .collect();
    let hidden = preferences.hidden();
    let favorites_only = preferences.favorites_only();
    let mut visible_indices = Vec::with_capacity(all.len());
    let mut has_favorites = false;
    for (idx, model) in all.iter().enumerate() {
        let visible = model.unavailable
            || model.default
            || hidden.is_empty()
            || !hidden
                .get(&model.provider_id)
                .is_some_and(|ids| ids.contains(&model.model_id))
            || (listing.keep_current && is_current(model));
        if visible {
            if !model.unavailable && is_favorite(&favorites, &model.provider_id, &model.model_id) {
                has_favorites = true;
            }
            visible_indices.push(idx);
        }
    }
    let filter_favorites = favorites_only && has_favorites;
    let recents_vec = if query.is_empty() && !filter_favorites {
        preferences.recents()
    } else {
        Vec::new()
    };
    let groups = visible_groups(
        &all,
        &visible_indices,
        &PickerFilter {
            query: &query,
            favorites: &favorites,
            recents: &recents_vec,
            filter_favorites,
            current_pair,
        },
    );
    let flat = flat_choices(&all, &groups);
    let active_default = flat
        .iter()
        .position(|&model_idx| is_current(&all[model_idx]))
        .unwrap_or(0);
    let highlighted = highlighted_model(
        listing.active.0,
        listing.active.1,
        &all,
        &flat,
        active_default,
    );
    let highlighted_model_idx = flat.get(highlighted).copied();
    let active_descendant = highlighted_model_idx.map(|idx| all[idx].row_key.clone());

    let toggle_host = host.clone();
    let search_active = !query.is_empty();
    let toggle_disabled = (!has_favorites && !favorites_only) || search_active;
    let toggle_label = if favorites_only {
        t("modelSelector.favoritesOnly.showAll")
    } else {
        t("modelSelector.favoritesOnly.toggle.ariaLabel")
    };
    let favorites_toggle = model_picker::favorites_toggle_button(
        toggle_label,
        favorites_only,
        toggle_disabled,
        move |s: &mut H::State, tx| {
            if !toggle_host.live(s) || searching(&*toggle_host, s) {
                return;
            }
            let next = !toggle_host.preferences().favorites_only();
            toggle_host.preferences().set_favorites_only(next);
            highlight_model(&*toggle_host, s, 0, None);
            tx.live_only();
        },
    );

    let mut list = col().key("model-items").full_width().separate(Space::Xxs);
    let mut flat_index = 0usize;

    for (group_idx, (heading, items)) in groups.iter().enumerate() {
        if !heading.is_empty() {
            list = list.child(model_picker::provider_section_heading(
                format!("model-group-{group_idx}"),
                heading,
            ));
        }
        for &model_idx in items {
            let item = &all[model_idx];
            let selected = is_current(item);
            let is_highlighted = !item.unavailable && highlighted == flat_index;
            let favorite = is_favorite(&favorites, &item.provider_id, &item.model_id);
            let trailing = (!item.unavailable
                && !item.provider_id.is_empty()
                && !item.model_id.is_empty())
            .then(|| {
                let fav_host = host.clone();
                let fav_models = Rc::clone(&all);
                let fav_label = if favorite {
                    t("modelSelector.favorite.remove")
                } else {
                    t("modelSelector.favorite.add")
                };
                model_picker::model_favorite_button(
                    item.fav_key.clone(),
                    fav_label,
                    favorite,
                    move |s: &mut H::State, tx| {
                        if !fav_host.live(s) {
                            return;
                        }
                        let target = &fav_models[model_idx];
                        if let Some((active, id)) = fav_host.highlight(s)
                            && active.is_some()
                            && id.is_none()
                            && let Some(idx) = highlighted_model_idx
                        {
                            let current = &fav_models[idx];
                            *id = Some((current.provider_id.clone(), current.model_id.clone()));
                        }
                        let was_favorites_only = fav_host.preferences().favorites_only();
                        fav_host
                            .preferences()
                            .toggle_favorite(&target.provider_id, &target.model_id);
                        if was_favorites_only
                            && tx.focused().is_some_and(|k| k.starts_with("model-fav-"))
                        {
                            tx.focus(frame.search, tx.focus_visible());
                        } else {
                            tx.live_only();
                        }
                    },
                )
            });
            let press_models = Rc::clone(&all);
            let hover_models = Rc::clone(&all);
            let press_host = host.clone();
            let hover_host = host.clone();
            let idx = flat_index;
            list = list.child(model_picker::model_picker_row_with_trailing(
                item.row_key.clone(),
                &item.name,
                item.subtitle.as_deref(),
                selected,
                is_highlighted,
                disabled || item.unavailable,
                trailing,
                move |s: &mut H::State, tx| {
                    if !press_host.live(s) {
                        return;
                    }
                    press_host.choose(s, &press_models[model_idx], false, tx);
                },
                move |s: &mut H::State, inside, tx| {
                    let model = &hover_models[model_idx];
                    if inside && !model.unavailable && hover_host.live(s) {
                        highlight_model(&*hover_host, s, idx, Some(model));
                        tx.live_only();
                    }
                },
            ));
            if !item.unavailable {
                flat_index += 1;
            }
        }
    }

    if groups.is_empty() {
        list = list.child(model_picker::model_picker_empty(t("unifiedPicker.empty")));
    }

    let list = host.decorate_list(list);

    let footer = host.manages_providers().then(|| {
        let footer_host = host.clone();
        model_picker::manage_providers_footer(
            t("modelSelector.manageProviders"),
            move |s: &mut H::State, tx| {
                if !footer_host.live(s) {
                    return;
                }
                footer_host.close(s, false, false, tx);
                footer_host.open_providers(s, tx);
            },
        )
    });

    let key_host = host.clone();
    let key_models = Rc::clone(&all);
    let key_choices = flat;
    let search_clear = format!("{}-clear", frame.search);
    let on_key_preview = move |s: &mut H::State, event: &KeyEvent, tx: &mut Tx| {
        if !key_host.live(s) {
            return false;
        }
        let in_search_input = tx.focus_within(frame.search) && !tx.focus_within(&search_clear);
        let text_mods = !(event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo);
        if matches!(event.key, Key::Text(_) | Key::Backspace | Key::Delete)
            && text_mods
            && in_search_input
        {
            highlight_model(&*key_host, s, 0, None);
            return false;
        }
        if event.mods != rune::Mods::default() {
            return false;
        }
        let current = match key_host.highlight(s) {
            Some((active, id)) => highlighted_model(
                *active,
                id.as_ref(),
                &key_models,
                &key_choices,
                active_default,
            ),
            None => active_default,
        };
        if let Some(next) = picker_step(&event.key, current, key_choices.len(), in_search_input) {
            let model = &key_models[key_choices[next]];
            highlight_model(&*key_host, s, next, Some(model));
            tx.scroll_into_view_in(frame.list, &model.row_key);
            return true;
        }
        match event.key {
            Key::Escape => {
                if !tx.key_repeat() {
                    key_host.close(s, true, true, tx);
                }
                true
            }
            Key::Enter if in_search_input => {
                if !tx.key_repeat()
                    && let Some(&model_idx) = key_choices.get(current)
                {
                    key_host.choose(s, &key_models[model_idx], true, tx);
                }
                true
            }
            _ => false,
        }
    };

    let edit_host = host.clone();
    let clear_host = host.clone();
    let dismiss_host = host;
    model_picker::model_picker_popover(
        frame,
        listing.anchor,
        listing.label,
        listing.search,
        t("modelSelector.placeholder.search"),
        t("sessionList.status.clear"),
        active_descendant,
        move |s: &mut H::State| edit_host.search(s),
        move |s: &mut H::State, tx| {
            if clear_host.live(s) {
                *clear_host.search(s) = TextEdit::new("");
                if let Some((active, id)) = clear_host.highlight(s) {
                    *active = None;
                    *id = None;
                }
                tx.focus(frame.search, tx.focus_visible());
            }
        },
        on_key_preview,
        move |s: &mut H::State, tx| {
            if dismiss_host.live(s) {
                dismiss_host.close(s, false, false, tx);
            }
        },
        Some(favorites_toggle),
        list,
        footer,
        listing.viewport_width,
        layer,
    );
}
