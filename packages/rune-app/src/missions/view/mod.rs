mod detail;
mod toolbar;
pub(super) use self::detail::{
    display_row_title, mission_status_and_tone, short_objective_title, template_label,
};
use self::{
    detail::{collapsed_detail, detail, mission_row_state, row_description},
    toolbar::build_selection_toolbar,
};
use super::{
    directory::{Kind, Panel},
    questions::OpenQuestion,
    task_rows::OpenTask,
};
use crate::strings::{locale, t};
#[cfg(test)]
use codenomad_client::missions::{Status, Summary};
use rune::{El, Tx, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout},
    missions::{self as mtheme, ActionTone, CalloutTone},
    search_field::{FieldSize, SearchField},
    shell::{
        self,
        notices::sidebar::{self, SessionBadgeKind},
    },
};
use std::{any::Any, rc::Rc};

type Owner<S> = fn(&mut S) -> (Option<&mut Panel>, &mut TextEdit);

pub(super) struct Scoped<S> {
    owner: Owner<S>,
    scope: std::rc::Rc<()>,
}

impl<S> Clone for Scoped<S> {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner,
            scope: self.scope.clone(),
        }
    }
}

impl<S> Scoped<S> {
    pub(super) fn get<'a>(&self, state: &'a mut S) -> (Option<&'a mut Panel>, &'a mut TextEdit) {
        let (panel, fallback) = (self.owner)(state);
        (
            panel.filter(|panel| std::rc::Rc::ptr_eq(&panel.scope, &self.scope)),
            fallback,
        )
    }
}

/// Panel content only. The Shell owns its occurrence, visibility and mounting.
#[cfg(test)]
pub(crate) fn panel<S: 'static>(ui: &Panel, owner: Owner<S>) -> El {
    panel_body(ui, owner, None, None, None, false, |_, _| {})
}

#[cfg(test)]
pub(crate) fn panel_body<S: 'static>(
    ui: &Panel,
    owner: Owner<S>,
    actions: Option<El>,
    open_task: Option<OpenTask<S>>,
    open_question: Option<OpenQuestion<S>>,
    touch: bool,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    panel_body_with_model_prefs(
        ui,
        owner,
        actions,
        open_task,
        open_question,
        touch,
        on_reader_open,
        (None, None),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn panel_body_with_model_prefs<S: 'static>(
    ui: &Panel,
    owner: Owner<S>,
    mut actions: Option<El>,
    open_task: Option<OpenTask<S>>,
    open_question: Option<OpenQuestion<S>>,
    touch: bool,
    on_reader_open: fn(&mut S, &mut Tx),
    model_prefs: (Option<&serde_json::Value>, Option<&serde_json::Value>),
) -> El {
    let staged = ui.toolbar_staging.take();
    let heading = t("missions.control.mapLabel");
    let search = t("missionsPanel.picker.search");
    let partial = ui.has_more(Kind::Summaries);
    let scoped = Scoped {
        owner,
        scope: ui.scope.clone(),
    };
    let mut editor_layers = Vec::new();
    let mut list = mtheme::column()
        .key("missions-list")
        .role("tree")
        .label(heading);
    let filter_active = !ui.filter.text.trim().is_empty();
    let mut shown = false;
    let mut selected_in_tree = false;
    let mut selected_mounted = false;
    for node in ui.visible_mission_tree() {
        let item = node.summary;
        shown = true;
        let id = item.id.clone();
        let expand_id = item.id.clone();
        let name = display_row_title(item);
        let name = name.as_ref();
        let selected = ui.selected.as_deref() == Some(&id);
        let row_highlighted = selected
            && ui
                .selected_task
                .as_ref()
                .is_none_or(|st| st.mission_id != id);
        let (_mark, row_status, row_tone, row_flag, programming) = mission_row_state(ui, item);
        let leaf = item.task_count == Some(0) && programming.is_none() && !node.has_children;
        let expanded = ui.is_mission_expanded(&id) || (filter_active && node.has_children);
        let scoped_row = scoped.clone();
        let open_row_question = open_question.clone();
        let scoped_expand = scoped.clone();
        let chevron = (!leaf).then(|| {
            let chevron_label = t(if expanded {
                "missionsPanel.row.collapse"
            } else {
                "missionsPanel.row.expand"
            });
            let activity = ui.child_activity(item);
            let aria = catalogue::format(
                locale(),
                "missionsPanel.row.expanderAriaLabel",
                &[("action", chevron_label), ("title", name)],
            );
            let activity_label = match activity {
                Some(SessionBadgeKind::Permission) => {
                    Some(t("missionsPanel.row.childActivity.input"))
                }
                Some(SessionBadgeKind::Working) => {
                    Some(t("missionsPanel.row.childActivity.working"))
                }
                Some(SessionBadgeKind::Idle) => Some(t("missionsPanel.row.childActivity.unread")),
                _ => None,
            };
            let aria = if let Some(activity) = activity_label {
                catalogue::format(
                    locale(),
                    "sessionList.expand.withChildActivity",
                    &[("action", &aria), ("activity", activity)],
                )
            } else {
                aria
            };
            let key = format!("mission-row-expand-{}", item.id);
            let on_mark = ui.unseen_children_through(item).map(|through| {
                let scoped = scoped.clone();
                let id = item.id.clone();
                Rc::new(move |state: &mut S, tx: &mut Tx| {
                    if let Some(panel) = scoped.get(state).0 {
                        panel.mark_children_read(&id, through);
                        tx.instant();
                    }
                }) as Rc<dyn Fn(&mut S, &mut Tx)>
            });
            sidebar::row_expander(
                &key,
                expanded,
                activity,
                &aria,
                chevron_label,
                Some(sidebar::MarkTreeRead {
                    label: t("sessionList.expand.markRead"),
                    action: on_mark,
                }),
                move |state, _tx| {
                    if let Some(panel) = scoped_expand.get(state).0 {
                        panel.toggle_mission_expanded(&expand_id);
                    }
                },
            )
        });
        let desc = row_description(row_status, item, programming);
        list = list.child(mtheme::mission_row_indented(
            format!("mission-row-container-{}", item.id),
            format!("mission-row-{}", item.id),
            node.depth,
            row_highlighted,
            chevron,
            row_flag,
            name,
            &desc,
            Some(name),
            row_tone,
            None,
            move |state, tx| {
                if let Some(panel) = scoped_row.get(state).0 {
                    panel.select(&id);
                    if panel.selected.as_deref() == Some(id.as_str()) {
                        if panel.follow_conversation {
                            panel.follow_selected_conversation();
                        } else if let (Some(open), Some(question)) =
                            (&open_row_question, panel.selected_question())
                        {
                            open(state, question, tx);
                        }
                    }
                    tx.instant();
                }
            },
        ));
        if selected {
            selected_in_tree = true;
            if expanded || leaf {
                selected_mounted = true;
                list = list.child(mtheme::selected_detail_shell().child(detail(
                    ui,
                    scoped.clone(),
                    actions.take(),
                    open_question.clone(),
                    on_reader_open,
                    &mut editor_layers,
                )));
            } else if let Some(collapsed) =
                collapsed_detail(ui, scoped.clone(), actions.take(), &mut editor_layers)
            {
                selected_mounted = true;
                list = list.child(mtheme::selected_detail_shell().child(collapsed));
            }
        }
    }
    let mut body = mtheme::panel_scroll();
    if let Some(brief) = super::briefs_view::view(ui, scoped.clone()) {
        body = body.child(brief);
    }
    if let Some(editor_el) = super::one_time_view::view(
        ui,
        scoped.clone(),
        on_reader_open,
        model_prefs,
        &mut editor_layers,
    ) {
        body = body.child(editor_el);
    }
    body = body.child(list);
    if ui.covered(Kind::Summaries) && !shown {
        let empty = if ui.summaries.is_empty() {
            mtheme::empty_state(
                t("missions.control.empty.title"),
                Some(t("missions.control.empty.detail")),
            )
        } else {
            mtheme::empty_state(t("missionsPanel.picker.noMatch"), None)
        };
        body = body.child(empty);
    }
    body = body.child(page_footer(ui, scoped.clone(), Kind::Summaries));
    // Selected mission pinned off-page still shows its detail below the loaded page;
    // a selected descendant hidden under a collapsed ancestor keeps live callouts and any open editor visible.
    let selected_on_page = ui
        .selected
        .as_deref()
        .is_some_and(|sel| ui.summaries.iter().any(|row| row.id == sel));
    if !selected_mounted && ui.selected.is_some() {
        if !selected_on_page {
            body = body.child(mtheme::selected_detail_shell().child(detail(
                ui,
                scoped.clone(),
                actions.take(),
                open_question,
                on_reader_open,
                &mut editor_layers,
            )));
        } else if !selected_in_tree
            && let Some(collapsed) =
                collapsed_detail(ui, scoped.clone(), actions.take(), &mut editor_layers)
        {
            body = body.child(mtheme::selected_detail_shell().child(collapsed));
        }
    }
    // Mirrors MissionControl.tsx (`cleanupPending`): only pending cleanups belong in the
    // right panel; settled cleanup history stays in the overview reader.
    let pending_cleanups: Vec<_> = ui
        .cleanups
        .iter()
        .filter(|cleanup| cleanup.pending > 0 || cleanup.document_pending == Some(true))
        .collect();
    if !pending_cleanups.is_empty() {
        let mut cleanups = mtheme::section_band()
            .role("region")
            .label(t("missions.progress.cleanupHistory"))
            .child(shell::panel_title(t("missions.progress.cleanupHistory")).role("heading"));
        for cleanup in &pending_cleanups {
            let counts = catalogue::format(
                locale(),
                "missions.cleanup.counts",
                &[
                    ("removed", &cleanup.removed.to_string()),
                    ("retained", &cleanup.retained.to_string()),
                    ("pending", &cleanup.pending.to_string()),
                ],
            );
            let mut row = mtheme::inset_box()
                .key(format!(
                    "mission-cleanup-{}-{}",
                    cleanup.mission_id, cleanup.deletion_id
                ))
                .child(
                    text(&cleanup.objective)
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                )
                .child(text(&counts).text_role(TextRole::Small).wrap_anywhere());
            if cleanup.document_pending == Some(true) {
                row = row.child(mtheme::callout(
                    t("missions.cleanup.documentPending"),
                    CalloutTone::Info,
                    "status",
                ));
            }
            let retry_owner = scoped.clone();
            let retry_item = (**cleanup).clone();
            row = row.child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        ui.one_time.busy,
                        move |state, tx| {
                            if let Some(panel) = retry_owner.get(state).0 {
                                panel.retry_cleanup(&retry_item);
                                tx.instant();
                            }
                        },
                    )
                    .key(format!(
                        "mission-cleanup-retry-{}-{}",
                        cleanup.mission_id, cleanup.deletion_id
                    )),
                ),
            );
            cleanups = cleanups.child(row);
        }
        body = body.child(cleanups);
    }
    if !pending_cleanups.is_empty()
        || ui.failed(Kind::Cleanups)
        || (ui.busy(Kind::Cleanups) && !ui.busy(Kind::Summaries))
    {
        body = body.child(page_footer(ui, scoped.clone(), Kind::Cleanups));
    }
    if ui.calendars.failed {
        let retry_cal = scoped.clone();
        body = body.child(
            mtheme::column()
                .child(
                    mtheme::callout(
                        t("missions.control.reader.unavailable"),
                        CalloutTone::Warning,
                        "alert",
                    )
                    .key("mission-calendars-error"),
                )
                .child(
                    layout::action_row().pad(Space::Sm).child(
                        theme::button(
                            t("missionsPanel.reader.retry"),
                            Flat,
                            ui.calendars.busy_read(),
                            move |s, tx| {
                                if let Some(panel) = retry_cal.get(s).0 {
                                    panel.refresh_calendars();
                                    tx.instant();
                                }
                            },
                        )
                        .key("mission-calendars-retry"),
                    ),
                ),
        );
    }
    let refresh = scoped.clone();
    let toolbar_scoped = scoped.clone();
    let mut field = layout::hinted_field(&ui.filter, search)
        .label(search)
        .input_mode(rune::InputMode::Search)
        .autofill(rune::Autofill::Off);
    if partial {
        field = field.description(t("missionsPanel.pages.searchLoaded"));
    }
    let search_scoped = scoped.clone();
    let clear_scoped = scoped.clone();
    let mut search_field = SearchField::boxed(
        field.on_edit(move |s: &mut S| {
            let (panel, fallback) = search_scoped.get(s);
            panel.map_or(fallback, |panel| &mut panel.filter)
        }),
        "missions-search",
    )
    .field_size(FieldSize::Compact)
    .touch(touch)
    .clear_button(
        !ui.filter.text.is_empty(),
        t("sessionList.status.clear"),
        move |s: &mut S, tx| {
            if let Some(panel) = clear_scoped.get(s).0 {
                panel.filter = TextEdit::new("");
                tx.focus("missions-search", tx.focus_visible());
            }
        },
    );
    if partial {
        search_field = search_field.input_help(t("missionsPanel.pages.searchLoaded"));
    }
    let field = search_field.build();
    let create_scoped = scoped.clone();
    let create_btn = mtheme::toolbar_icon_button(
        &mtheme::PLUS,
        t("missions.control.create"),
        ActionTone::Neutral,
        ui.one_time.busy || ui.inline_form_open(),
        false,
        None,
        move |s, tx| {
            if let Some(panel) = create_scoped.get(s).0 {
                panel.open_create_mission();
                tx.instant();
            }
        },
    )
    .key("missions-create");
    let prefs_btn = mtheme::toolbar_icon_button(
        &mtheme::SETTINGS,
        t("missions.preferences.title"),
        ActionTone::Neutral,
        false,
        false,
        None,
        move |s: &mut S, tx| {
            if let Some(app_state) = (s as &mut dyn Any).downcast_mut::<crate::State>() {
                crate::settings::open_preferences(app_state);
                tx.instant();
            }
        },
    )
    .key("missions-preferences");
    let refresh_btn = mtheme::toolbar_icon_button(
        &mtheme::REFRESH_CW,
        t("missions.control.refresh"),
        ActionTone::Neutral,
        false,
        false,
        None,
        move |s, tx| {
            if let Some(panel) = refresh.get(s).0 {
                panel.refresh();
                tx.instant();
            }
        },
    )
    .key("missions-refresh");
    let (selection_toolbar, overflow_overlay) = build_selection_toolbar(
        ui,
        toolbar_scoped,
        staged,
        open_task.clone(),
        on_reader_open,
    );
    let search_field = (!ui.summaries.is_empty()).then_some(field);
    let panel = mtheme::panel()
        .key("missions-panel")
        .role("region")
        .label(heading)
        .child(mtheme::header_band(
            t("missionsPanel.picker.actions"),
            create_btn,
            prefs_btn,
            refresh_btn,
            selection_toolbar,
            search_field,
        ))
        .child(body);
    let mut overlays =
        Vec::with_capacity(editor_layers.len() + usize::from(overflow_overlay.is_some()));
    if let Some(overlay) = overflow_overlay {
        overlays.push(overlay);
    }
    overlays.extend(editor_layers);
    mtheme::panel_with_overlays(panel, overlays)
}

fn page_footer<S: 'static>(ui: &Panel, owner: Scoped<S>, kind: Kind) -> El {
    let mut footer = mtheme::column();
    if ui.busy(kind) && !(kind == Kind::Cleanups && ui.busy(Kind::Summaries)) {
        footer = footer.child(theme::note(t("missions.control.loading"), "status"));
    } else if ui.failed(kind) {
        footer = footer
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(layout::action_row().pad(Space::Sm).child(theme::button(
                t("missionsPanel.reader.retry"),
                Flat,
                false,
                move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.more(kind);
                        tx.instant();
                    }
                },
            )));
    } else if ui.has_more(kind) {
        footer = footer.child(layout::action_row().pad(Space::Sm).child(theme::button(
            t("missionsPanel.pages.more"),
            Flat,
            false,
            move |s, tx| {
                if let Some(panel) = owner.get(s).0 {
                    panel.more(kind);
                    tx.instant();
                }
            },
        )));
    }
    footer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_objective_title_keeps_first_sentence_without_concatenating_body() {
        assert_eq!(
            short_objective_title(
                "Fiche 26 — Favoris et priorités dans la liste des sessions. Livrer et conserver pour essai deux implémentations."
            ),
            "Fiche 26 — Favoris et priorités dans la liste des sessions"
        );
        assert_eq!(
            short_objective_title("First line title\nSecond line details"),
            "First line title"
        );
        assert_eq!(
            short_objective_title("v1.2.3 release prep. Next step"),
            "v1.2.3 release prep"
        );
    }

    #[test]
    fn row_description_formats_updated_at_with_relative_time_and_medium_date() {
        let now_ms = crate::launcher::recent::now_epoch_ms();
        let make_summary = |updated_at: f64| Summary {
            id: "mis_1".into(),
            parent_id: None,
            root_id: None,
            title: None,
            objective: "Check".into(),
            status: Status::Completed,
            run_state: None,
            coordinator_session_id: "ses_1".into(),
            actor_count: 1,
            updated_at,
            revision: 1,
            finish_sequence: None,
            task_count: Some(0),
        };
        let two_hours_ago = make_summary((now_ms.saturating_sub(2 * 3_600_000 + 10_000)) as f64);
        let en_recent = crate::strings::with_locale("en", || {
            row_description("Completed", &two_hours_ago, None)
        });
        assert_eq!(en_recent, "Completed · 2 hours ago");

        let two_days_ago = make_summary((now_ms.saturating_sub(2 * 86_400_000 + 10_000)) as f64);
        let fr_two_days =
            crate::strings::with_locale("fr", || row_description("Terminée", &two_days_ago, None));
        assert_eq!(fr_two_days, "Terminée · avant-hier");

        // 2020-01-15T12:00:00Z is always >= 7 days from now and must render medium date without time.
        let older = make_summary(1_579_089_600_000.0);
        let en_old =
            crate::strings::with_locale("en", || row_description("Completed", &older, None));
        assert!(
            en_old.starts_with("Completed · Jan ")
                && en_old.ends_with(", 2020")
                && !en_old.contains(':'),
            "expected medium date-only without time, got {en_old:?}"
        );

        let out_of_range = make_summary(1.0e20);
        assert_eq!(
            crate::strings::with_locale("en", || row_description("Completed", &out_of_range, None)),
            "Completed"
        );
    }
}
