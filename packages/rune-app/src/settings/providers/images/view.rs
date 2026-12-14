use super::Images;
use crate::strings::t;
use codenomad_client::settings::images::{self, GenerationSelection, Mutation};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger, layout::Layout, select::SelectOption, settings as chrome,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

fn generation_options(
    generation: &images::GenerationSettings,
) -> Vec<(GenerationSelection, String, String)> {
    let mut options = vec![
        (
            GenerationSelection::Off,
            t("settings.images.generation.off").to_owned(),
            "off".to_owned(),
        ),
        (
            GenerationSelection::Auto,
            t("settings.images.generation.auto").to_owned(),
            "auto".to_owned(),
        ),
    ];
    if let Some(list) = generation.models.as_deref() {
        let mut counts = HashMap::new();
        for model in list {
            *counts.entry(&model.name).or_insert(0) += 1;
        }
        for model in list {
            let label = if counts[&model.name] > 1 {
                format!("{} ({})", model.name, model.model_ref)
            } else {
                model.name.clone()
            };
            options.push((
                GenerationSelection::Model(model.model_ref.clone()),
                label,
                format!("model-{}", model.model_ref),
            ));
        }
    }
    if let GenerationSelection::Model(saved) = &generation.global
        && !generation
            .models
            .as_deref()
            .is_some_and(|list| list.iter().any(|m| m.model_ref == *saved))
    {
        options.push((
            GenerationSelection::Model(saved.clone()),
            saved.clone(),
            format!("model-{saved}"),
        ));
    }
    options
}

pub(in crate::settings::providers) fn view<S: 'static>(
    state_rc: &Rc<RefCell<Images>>,
    available: bool,
    layers: &mut Vec<El>,
) -> El {
    let state = state_rc.borrow();
    let expanded = state.expanded;
    let busy = state.busy();
    let mut body = col().full_width().separate(Space::Sm);

    if expanded {
        if !available {
            body = body.child(
                rune_theme_codenomad::feedback::empty_box(t("settings.providers.empty.noInstance"))
                    .role("status"),
            );
        } else {
            if state.error {
                let refresh_rc = state_rc.clone();
                body = body.child(rune_theme_codenomad::feedback::retry_row(
                    t("settings.images.error"),
                    chrome::secondary_action(
                        t("settings.providers.refresh"),
                        busy,
                        move |_: &mut S| {
                            refresh_rc.borrow_mut().request_refresh();
                        },
                    )
                    .key("images-refresh"),
                ));
            }
            if state.snapshot.is_none() && !state.unsupported && busy {
                body = body.child(
                    rune_theme_codenomad::loading::card(t("settings.providers.loading"))
                        .key("images-loading"),
                );
            }
            if state.unsupported {
                body = body.child(
                    rune_theme_codenomad::feedback::empty_box(t("settings.images.unsupported"))
                        .role("status"),
                );
            }
            if let Some(snapshot) = &state.snapshot {
                let blocked = snapshot.blocked_by.is_some();
                let disabled = state.mutations_disabled() || blocked;
                if snapshot.generation.is_none() && snapshot.media_storage.is_none() {
                    body = body.child(
                        rune_theme_codenomad::feedback::empty_box(t("settings.images.unsupported"))
                            .role("status"),
                    );
                }
                if let Some(blocked_by) = &snapshot.blocked_by {
                    let mut note = text(t("settings.images.blocked"))
                        .wrap()
                        .text_role(TextRole::Small);
                    if let Some(path) = &blocked_by.path {
                        note = note.help(path).description(path);
                    }
                    body = body.child(note);
                }
                if let Some(generation) = &snapshot.generation {
                    body = body.child(generation_section::<S>(
                        &state, generation, state_rc, disabled, layers,
                    ));
                }
                if let Some(storage) = &snapshot.media_storage {
                    body = body.child(media_storage_section::<S>(
                        &state, storage, state_rc, disabled,
                    ));
                }
            }
        }
    }
    drop(state);

    let toggle_rc = state_rc.clone();
    chrome::card(chrome::disclosure(
        t("settings.images.title"),
        expanded,
        body,
        move |_: &mut S| toggle_rc.borrow_mut().toggle(),
    ))
}

fn generation_section<S: 'static>(
    state: &Images,
    generation: &images::GenerationSettings,
    state_rc: &Rc<RefCell<Images>>,
    disabled: bool,
    layers: &mut Vec<El>,
) -> El {
    let options = generation_options(generation);
    let selected_index = options
        .iter()
        .position(|(choice, _, _)| *choice == generation.global);
    let current = selected_index.map(|index| options[index].1.clone());
    let effective = generation.overridden.as_ref().map(|overridden| {
        let label = match &generation.effective {
            GenerationSelection::Off => t("settings.images.generation.off"),
            GenerationSelection::Auto => t("settings.images.generation.auto"),
            GenerationSelection::Model(saved) => options
                .iter()
                .find(|(choice, _, _)| *choice == generation.effective)
                .map(|(_, label, _)| label.as_str())
                .unwrap_or(saved),
        };
        (overridden, label.to_owned())
    });
    let select_options: Vec<SelectOption> = options
        .iter()
        .map(|(_, label, suffix)| {
            SelectOption::new(suffix, label).key(format!("images-generation-{suffix}"))
        })
        .collect();
    let choices: Vec<GenerationSelection> =
        options.into_iter().map(|(choice, _, _)| choice).collect();
    let current_choice = generation.global.clone();

    let info_rc = state_rc.clone();
    let info = info_trigger::tip(
        t("settings.images.generation.title"),
        t("settings.images.generation.info"),
        state.generation_info_open,
        move |_: &mut S| {
            let mut img = info_rc.borrow_mut();
            img.generation_info_open = !img.generation_info_open;
        },
    )
    .key("images-generation-info");

    let toggle_rc = state_rc.clone();
    let close_rc = state_rc.clone();
    let save_rc = state_rc.clone();
    let trigger = chrome::build_stacked_picker(
        chrome::wide_options_picker(
            "images-generation",
            t("settings.images.generation.title"),
            select_options,
        )
        .trigger_key("images-generation-picker")
        .selected_index(selected_index)
        .current_label(current)
        .open(state.generation_picker_open)
        .disabled(disabled)
        .on_toggle(move |_: &mut S| {
            let mut img = toggle_rc.borrow_mut();
            img.generation_picker_open = !img.generation_picker_open;
        })
        .on_close(move |_: &mut S| {
            close_rc.borrow_mut().generation_picker_open = false;
        })
        .on_choose_index(move |_: &mut S, index, _, _| {
            if let Some(choice) = choices.get(index) {
                let mut img = save_rc.borrow_mut();
                if *choice == current_choice {
                    img.generation_picker_open = false;
                } else {
                    img.save(Mutation::Generation(choice.clone()));
                }
            }
        }),
        layers,
    );

    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(chrome::setting_row_with_info(
            t("settings.images.generation.title"),
            Some(info),
            trigger,
        ));

    if let Some((overridden, effective)) = effective {
        let mut note =
            text(t("settings.images.generation.override").replace("{value}", &effective))
                .wrap()
                .text_role(TextRole::Small);
        if let Some(path) = &overridden.path {
            note = note.help(path).description(path);
        }
        section = section.child(note);
    }
    if generation.models.is_none() {
        section = section.child(
            text(t("settings.images.generation.modelsUnavailable"))
                .wrap()
                .text_role(TextRole::Small),
        );
    } else if generation.effective != GenerationSelection::Off
        && generation.models.as_ref().is_some_and(Vec::is_empty)
    {
        section = section.child(
            text(t("settings.images.generation.noModels"))
                .wrap()
                .text_role(TextRole::Small),
        );
    }
    section
}

fn media_storage_section<S: 'static>(
    state: &Images,
    storage: &images::MediaStorageSettings,
    state_rc: &Rc<RefCell<Images>>,
    disabled: bool,
) -> El {
    let checked = if storage.project_path.is_some() {
        storage.effective
    } else {
        storage.global
    };
    let next = !checked;
    let info_rc = state_rc.clone();
    let info = info_trigger::tip(
        t("settings.images.storage.title"),
        t("settings.images.storage.info"),
        state.storage_info_open,
        move |_: &mut S| {
            let mut img = info_rc.borrow_mut();
            img.storage_info_open = !img.storage_info_open;
        },
    )
    .key("images-storage-info");

    let save_rc = state_rc.clone();
    let switch = rune_theme_codenomad::selection_controls::Switch::new(
        t("settings.images.storage.title"),
        checked,
    )
    .disabled(disabled)
    .on_toggle(move |_: &mut S| {
        save_rc.borrow_mut().save(Mutation::MediaStorage(next));
    })
    .build()
    .key("images-storage-switch");

    let mut section = col()
        .full_width()
        .separate(Space::Xs)
        .child(chrome::setting_row_with_info(
            t("settings.images.storage.title"),
            Some(info),
            switch,
        ));

    if let Some(overridden) = &storage.overridden {
        let key = if storage.effective {
            "settings.images.storage.override.on"
        } else {
            "settings.images.storage.override.off"
        };
        let mut note = text(t(key)).wrap().text_role(TextRole::Small);
        if let Some(path) = &overridden.path {
            note = note.help(path).description(path);
        }
        section = section.child(note);
    }
    section
}
