use super::{
    briefs::{Editor, Mode},
    directory::Panel,
    view::Scoped,
};
use crate::strings::{locale, t};
use rune::{El, Tx};
use rune_theme_codenomad::{
    button, catalogue, field_kit,
    git_panel::{
        self as theme,
        ButtonLook::{Neutral, Submit},
    },
    layout,
    missions::{self as mtheme, CalloutTone},
    window_control::{CloseKind, close_button_with_disabled},
};

pub(super) fn choose_button<S: 'static>(target: Editor, disabled: bool, owner: Scoped<S>) -> El {
    mtheme::action_bar().child(
        layout::button_tx(
            t("missions.models.none"),
            disabled,
            move |state: &mut S, tx| {
                if let Some(panel) = owner.get(state).0 {
                    panel.choose_brief(target.clone());
                    tx.focus("mission-brief-close", tx.focus_visible());
                    tx.instant();
                }
            },
        )
        .key("mission-brief-choose"),
    )
}

pub(super) fn save_button<S: 'static>(target: Editor, disabled: bool, owner: Scoped<S>) -> El {
    layout::button_tx(
        t("missions.create.brief.saveAs"),
        disabled,
        move |state: &mut S, tx| {
            if let Some(panel) = owner.get(state).0 {
                panel.save_editor_brief(&target);
                focus_name(tx);
                tx.instant();
            }
        },
    )
    .key("mission-brief-save-as")
}

pub(super) fn focus_name(tx: &mut Tx) {
    tx.focus("mission-brief-name", tx.focus_visible());
}

fn close_trigger(panel: &Panel) -> &'static str {
    if matches!(panel.briefs.mode, Some(Mode::Choose(_))) {
        "mission-brief-choose"
    } else if panel.one_time.is_open() || panel.calendars.editor.is_some() {
        "mission-brief-save-as"
    } else {
        "mission-toolbar-more"
    }
}

pub(super) fn view<S: 'static>(ui: &Panel, owner: Scoped<S>) -> Option<El> {
    let mode = ui.briefs.mode.as_ref()?;
    let title = match mode {
        Mode::Choose(_) => "missions.models.none",
        Mode::Save(_) => "missions.create.brief.saveAs",
    };
    let close_owner = owner.clone();
    let close = close_button_with_disabled(
        CloseKind::Window,
        t("missions.control.cancel"),
        ui.briefs.saving(),
        move |state: &mut S, tx| {
            if let Some(panel) = close_owner.get(state).0 {
                let trigger = close_trigger(panel);
                panel.briefs.close();
                tx.focus(trigger, tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-brief-close");
    let cancel_owner = owner.clone();
    let cancel_btn = theme::button(
        t("missions.control.cancel"),
        Neutral,
        ui.briefs.saving(),
        move |state: &mut S, tx| {
            if let Some(panel) = cancel_owner.get(state).0 {
                let trigger = close_trigger(panel);
                panel.briefs.close();
                tx.focus(trigger, tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-brief-cancel");
    let mut body = mtheme::editor_body();
    match mode {
        Mode::Choose(_) => {
            for model in &ui.briefs.models {
                let choose_owner = owner.clone();
                let id = model.id.clone();
                let label = if ui
                    .briefs
                    .models
                    .iter()
                    .filter(|row| row.name == model.name)
                    .count()
                    > 1
                {
                    format!("{} ({})", model.name, id)
                } else {
                    model.name.clone()
                };
                body = body.child(
                    theme::button(label, Neutral, false, move |state: &mut S, tx| {
                        if let Some(panel) = choose_owner.get(state).0 {
                            panel.apply_brief(&id);
                            tx.focus("mission-brief-choose", tx.focus_visible());
                            tx.instant();
                        }
                    })
                    .key(format!("mission-brief-pick-{}", model.id)),
                );
            }
            if ui.briefs.models.is_empty() && !ui.briefs.busy() && ui.briefs.error.is_none() {
                body = body.child(theme::note(t("missions.create.brief.none"), "status"));
            }
            body = body.child(button::modal_footer([cancel_btn]));
        }
        Mode::Save(save) => {
            let name_owner = owner.clone();
            let field = layout::hinted_field(&save.name, t("missions.models.name"))
                .label(t("missions.models.name"))
                .disabled(ui.briefs.saving())
                .on_edit(move |state: &mut S| {
                    let (panel, fallback) = name_owner.get(state);
                    if let Some(panel) = panel {
                        panel.briefs.clear_confirmation();
                        if let Some(Mode::Save(save)) = &mut panel.briefs.mode {
                            return &mut save.name;
                        }
                    }
                    fallback
                })
                .build(&field_kit(layout::dark()))
                .key("mission-brief-name");
            let confirming = ui.briefs.confirming();
            let save_label = if confirming.is_some() {
                "missions.models.replace"
            } else {
                "missions.models.save"
            };
            let save_owner = owner.clone();
            let submit_btn = theme::button(
                t(save_label),
                Submit,
                !ui.briefs.ready_to_save(),
                move |state: &mut S, tx| {
                    if let Some(panel) = save_owner.get(state).0 {
                        panel.briefs.submit(&panel.backend, &panel.wake);
                        tx.instant();
                    }
                },
            )
            .key("mission-brief-submit");
            body = body
                .child(field)
                .child(button::modal_footer([cancel_btn, submit_btn]));
            if let Some(name) = confirming {
                body = body.child(theme::note(
                    &catalogue::format(
                        locale(),
                        "missions.models.replaceConfirm",
                        &[("name", name)],
                    ),
                    "status",
                ));
            } else if !save.name.text.trim().is_empty()
                && let Err(key) = ui.briefs.save_state()
                && !ui.briefs.busy()
                && ui.briefs.error.is_none()
            {
                body = body.child(theme::note(t(key), "alert"));
            }
        }
    }
    if ui.briefs.busy() {
        let label = if ui.briefs.saving() {
            "missions.models.saving"
        } else {
            "missions.models.reloading"
        };
        body = body.child(theme::note(t(label), "status"));
    }
    if let Some(key) = ui.briefs.error {
        body = body.child(mtheme::callout(t(key), CalloutTone::Danger, "alert"));
    }
    if ui.briefs.needs_reload() {
        let reload_owner = owner.clone();
        body = body.child(
            theme::button(
                t("missions.models.reload"),
                Neutral,
                false,
                move |state: &mut S, tx| {
                    if let Some(panel) = reload_owner.get(state).0 {
                        panel.briefs.load(&panel.backend, &panel.wake);
                        tx.instant();
                    }
                },
            )
            .key("mission-brief-reload"),
        );
    }
    let escape_owner = owner;
    Some(
        mtheme::editor_card(t(title), close)
            .role("region")
            .label(t(title))
            .on_key_preview(move |state: &mut S, key, tx| {
                if key.key != rune::Key::Escape || key.mods != rune::Mods::default() {
                    return false;
                }
                if tx.key_repeat() {
                    return true;
                }
                let Some(panel) = escape_owner.get(state).0 else {
                    return false;
                };
                if panel.briefs.saving() || panel.briefs.is_composing() {
                    return false;
                }
                let trigger = close_trigger(panel);
                panel.briefs.close();
                tx.focus(trigger, tx.focus_visible());
                tx.instant();
                true
            })
            .child(body)
            .key("mission-brief-editor"),
    )
}
