use super::{
    super::{
        detail::Snapshot,
        directory::{Panel, title},
        graph::classify_row_state,
        task_rows::{OpenTask, role_label, task_conversation_with_actors},
        view::{mission_status_and_tone, template_label},
    },
    ReaderTarget,
    overview_view::overview_body,
    playbook_view::render_playbook,
    task_view::task_body,
};
use crate::{
    components::window_close_button,
    strings::{locale, t},
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout, dark},
    missions::{self as mtheme, StatusTone},
};

type PanelOwner<S> = fn(&mut S) -> Option<&mut Panel>;

const READER_INFO: &str = "mission-reader-info";

pub(super) struct Scoped<S> {
    owner: PanelOwner<S>,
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
    pub(super) fn new(owner: PanelOwner<S>, scope: std::rc::Rc<()>) -> Self {
        Self { owner, scope }
    }

    pub(super) fn get<'a>(&self, state: &'a mut S) -> Option<&'a mut Panel> {
        (self.owner)(state).filter(|panel| std::rc::Rc::ptr_eq(&panel.scope, &self.scope))
    }
}

#[cfg(test)]
pub(crate) fn view<S: 'static>(
    panel: &Panel,
    owner: PanelOwner<S>,
    on_close: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    view_with_open(panel, owner, None, on_close)
}

pub(crate) fn view_with_open<S: 'static>(
    panel: &Panel,
    owner: PanelOwner<S>,
    open_conversation: Option<OpenTask<S>>,
    on_close: impl Fn(&mut S, &mut Tx) + Clone + 'static,
) -> El {
    let Some(target) = panel.reader.target() else {
        return rune::el();
    };
    let scoped = Scoped::new(owner, panel.scope.clone());
    let snapshot = target.mission_id().and_then(|mid| {
        panel
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == mid)
    });
    let (heading, status, info_help, subtitle) = header_meta(panel, target, snapshot);
    let header_action = match (target, snapshot, open_conversation) {
        (
            ReaderTarget::Task {
                task_id, task_key, ..
            },
            Some(snap),
            Some(open),
        ) => snap
            .tasks
            .find_by_id_or_key(task_id, task_key)
            .and_then(|task| {
                let actors = panel.observation.current_actors();
                task_conversation_with_actors(
                    snap.header.root.coordinator_session_id(),
                    &actors,
                    task,
                )
            })
            .map(|session_id| {
                mtheme::reader_open_conversation_button(
                    t("missionsPanel.action.openConversation"),
                    move |s: &mut S, tx| {
                        open(s, session_id.clone(), tx);
                        tx.instant();
                    },
                )
                .key("mission-reader-open-conversation")
            }),
        _ => None,
    };
    let close_owner = scoped.clone();
    let close_btn = window_close_button::scoped_close_button(
        &panel.reader.close,
        "mission-reader-close",
        dark(),
        Some(t("missions.control.reader.close")),
        move |s: &mut S| close_owner.get(s).map(|p| &mut p.reader.close),
        move |s: &mut S, tx| on_close(s, tx),
    );
    let header = mtheme::reader_header(
        &heading,
        status.as_ref().map(|(label, tone)| (label.as_str(), *tone)),
        subtitle.as_deref(),
        header_action,
        close_btn,
    );

    let mut content = col().full_width().separate(Space::Lg);
    if let Some(tip) = info_help.as_deref() {
        let info_owner = scoped.clone();
        content = content.child(mtheme::reader_info_row(
            tip,
            panel.reader.is_disclosure_open(READER_INFO),
            move |s: &mut S| {
                if let Some(panel) = info_owner.get(s) {
                    panel.reader.toggle_disclosure(READER_INFO);
                }
            },
        ));
    }
    if let ReaderTarget::Playbook {
        template,
        task_mode,
    } = target
    {
        content = content.child(render_playbook(panel, &scoped, *template, *task_mode));
    } else if let Some(snapshot) = snapshot {
        let project_id = snapshot.header.root.project_id();
        match target {
            ReaderTarget::Overview { mission_id } => {
                content = overview_body(content, panel, snapshot, project_id, mission_id, &scoped);
            }
            ReaderTarget::Task {
                mission_id,
                task_id,
                task_key,
            } => {
                if let Some(task) = snapshot.tasks.find_by_id_or_key(task_id, task_key) {
                    content = task_body(
                        content, panel, snapshot, project_id, mission_id, task, &scoped,
                    );
                } else if panel.reader.lookup_failed().is_some() {
                    let retry_owner = scoped.clone();
                    content = content
                        .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
                        .child(
                            layout::action_row().child(
                                theme::button(
                                    t("missionsPanel.reader.retry"),
                                    Flat,
                                    false,
                                    move |s: &mut S, tx| {
                                        if let Some(p) = retry_owner.get(s) {
                                            p.reader.clear_lookup_error();
                                            p.wake();
                                            tx.instant();
                                        }
                                    },
                                )
                                .key("mission-reader-detail-retry"),
                            ),
                        );
                } else if panel.detail.busy()
                    || (!panel.detail.failed
                        && snapshot.tasks.len() < snapshot.header.tasks.page.total
                        && !panel.detail.lookup_settled(task_id, task_key))
                {
                    content = content.child(theme::note(t("missions.control.loading"), "status"));
                } else if panel.detail.failed {
                    let retry_owner = scoped.clone();
                    content = content
                        .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
                        .child(
                            layout::action_row().child(
                                theme::button(
                                    t("missionsPanel.reader.retry"),
                                    Flat,
                                    false,
                                    move |s: &mut S, tx| {
                                        if let Some(p) = retry_owner.get(s) {
                                            p.detail.retry();
                                            p.wake();
                                            tx.instant();
                                        }
                                    },
                                )
                                .key("mission-reader-detail-retry"),
                            ),
                        );
                } else {
                    content =
                        content.child(theme::note(t("missions.control.reader.missing"), "status"));
                }
            }
            ReaderTarget::Playbook { .. } => {}
        }
        let target_missing_lookup_failed = matches!(
            target,
            ReaderTarget::Task { task_id, task_key, .. }
            if snapshot.tasks.find_by_id_or_key(task_id, task_key).is_none()
        ) && panel.reader.lookup_failed().is_some();
        if panel.reader.pending_lookup().is_some() {
            content = content.child(theme::note(t("missions.control.loading"), "status"));
        } else if panel.reader.lookup_failed().is_some() && !target_missing_lookup_failed {
            content = content.child(theme::note(t("missionsPanel.pages.failed"), "alert"));
        } else if panel.reader.lookup_missing().is_some() {
            content = content.child(theme::note(t("missions.control.reader.missing"), "status"));
        }
    } else if panel.detail.failed {
        let retry_owner = scoped.clone();
        content = content
            .child(theme::note(t("missionsPanel.pages.failed"), "alert"))
            .child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s: &mut S, tx| {
                            if let Some(p) = retry_owner.get(s) {
                                p.detail.retry();
                                p.wake();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-reader-detail-retry"),
                ),
            );
    } else {
        content = content.child(theme::note(t("missions.control.loading"), "status"));
    }

    col()
        .full_width()
        .full_height()
        .reading_surface()
        .key("mission-reader")
        .role("region")
        .label(heading)
        .child(header)
        .child(
            theme::scroll()
                .remaining()
                .child(mtheme::reader_column(content)),
        )
}

fn header_meta(
    panel: &Panel,
    target: &ReaderTarget,
    snapshot: Option<&Snapshot>,
) -> (
    String,
    Option<(String, StatusTone)>,
    Option<String>,
    Option<String>,
) {
    match target {
        ReaderTarget::Overview { mission_id } => {
            if let Some(snap) = snapshot {
                let root = &snap.header.root;
                let has_summary = root.body("summary").is_some_and(|b| b.characters > 0);
                let has_briefing =
                    !has_summary && root.body("briefing").is_some_and(|b| b.characters > 0);
                let heading = t(if has_briefing {
                    "missions.briefing.title"
                } else {
                    "missions.control.overview"
                })
                .to_owned();
                let name = root.title.as_deref().filter(|s| !s.is_empty()).or_else(|| {
                    panel
                        .summaries
                        .iter()
                        .find(|row| row.id == root.id)
                        .map(title)
                });
                let (state_text, _) =
                    mission_status_and_tone(panel, &root.id, root.status, root.run_state);
                let info = name.map(|mission_name| format!("{mission_name} · {state_text}"));
                (heading, None, info, None)
            } else {
                let info = panel
                    .summaries
                    .iter()
                    .find(|row| row.id == *mission_id)
                    .map(|row| title(row).to_owned());
                (t("missions.control.overview").to_owned(), None, info, None)
            }
        }
        ReaderTarget::Task {
            task_id, task_key, ..
        } => {
            if let Some(snap) = snapshot
                && let Some(task) = snap.tasks.find_by_id_or_key(task_id, task_key)
            {
                let heading = if task.title.is_empty() {
                    task.key.clone()
                } else {
                    task.title.clone()
                };
                let coordinator = snap.header.root.coordinator_session_id();
                let actors = panel.observation.actor_states();
                let meta = classify_row_state(task, coordinator, Some(&actors), false).meta();
                let role = role_label(task.role());
                let info = if role.is_empty() {
                    format!("{} · {}", task.key, meta.label)
                } else {
                    format!("{} · {role} · {}", task.key, meta.label)
                };
                // Matches Solid `MissionReader` — title only in header (no status pill,
                // no `key · role` subtitle); metadata sits behind the body's `i` info icon.
                (heading, None, Some(info), None)
            } else {
                (task_key.clone(), None, None, None)
            }
        }
        ReaderTarget::Playbook {
            template,
            task_mode,
        } => {
            let name = template_label(*template);
            let title_text =
                catalogue::format(locale(), "missions.playbook.title", &[("name", name)]);
            let mode_label = t(match task_mode {
                codenomad_client::missions::TaskMode::Native => "missions.taskMode.native",
                codenomad_client::missions::TaskMode::Independent => {
                    "missions.taskMode.independent"
                }
            });
            (
                title_text,
                Some((mode_label.to_owned(), StatusTone::Neutral)),
                None,
                None,
            )
        }
    }
}
