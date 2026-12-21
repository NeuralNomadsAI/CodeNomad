use super::super::{El, Layout, chrome, col, layout, t};
use super::{Action, Edit, Review, TidyState, scope_slot};
use crate::settings::providers::Target;
use codenomad_client::settings::memory::{self, Scope};
use rune::text;
use rune_theme_codenomad::{Space, TextRole, info_trigger};

impl Review {
    pub fn cleanup_confirmation<S: 'static>(
        &self,
        apply: impl Fn(&mut S, Action) -> bool + 'static,
    ) -> Option<El> {
        let intent = self.tidy.clone()?;
        let scope = t(if intent.scope == Scope::Global {
            "settings.memory.global"
        } else {
            "settings.memory.project"
        });
        Some(layout::confirmation(
            &t("settings.memory.tidyConfirm").replace("{scope}", scope),
            t("settings.memory.cancel"),
            t("settings.memory.tidy"),
            move |s, accept, _| {
                apply(s, Action::ConfirmTidy(intent.clone(), accept));
            },
        ))
    }

    pub fn view<S: 'static>(
        &self,
        project: Option<&Target>,
        setting_busy: bool,
        layers: &mut Vec<El>,
        open: impl Fn(&mut S, Edit) + Clone + 'static,
        act: impl Fn(&mut S, Action) + Clone + 'static,
    ) -> El {
        let scope = self.scope(project);
        let global_label = t("settings.memory.global");
        let project_label = t("settings.memory.project");
        let current_scope_label = match scope {
            Scope::Global => global_label,
            Scope::Project => project_label,
        };
        let options: Vec<&str> = if project.is_some() || scope == Scope::Project {
            vec![global_label, project_label]
        } else {
            vec![global_label]
        };
        let toggle_scope = act.clone();
        let close_scope = act.clone();
        let choose_scope = act.clone();
        let scope_picker = chrome::build_picker(
            chrome::picker("memory-scope", t("settings.memory.scope"), &options)
                .current(Some(current_scope_label))
                .disabled(self.writing())
                .open(self.scope_open && !self.writing())
                .on_toggle(move |s: &mut S| toggle_scope(s, Action::ToggleScopePicker))
                .on_close(move |s: &mut S| close_scope(s, Action::CloseScopePicker))
                .on_choose(move |s: &mut S, value, _| {
                    let chosen = if value == project_label {
                        Scope::Project
                    } else {
                        Scope::Global
                    };
                    choose_scope(s, Action::Scope(chosen));
                }),
            layers,
        );
        let tidy = act.clone();
        let toggle_tidy_help = act.clone();
        let tidy_label = t("settings.memory.tidy");
        let tidy_info = t("settings.memory.tidyInfo");
        let mut panel = col()
            .key("memory-review")
            .full_width()
            .separate(Space::Sm)
            .child(chrome::memory_toolbar(
                scope_picker,
                chrome::memory_tidy_group(
                    chrome::secondary_action(
                        tidy_label,
                        setting_busy || !self.can_tidy(project),
                        move |s| tidy(s, Action::Tidy),
                    )
                    .key("memory-tidy-button"),
                    info_trigger::tip(tidy_label, tidy_info, self.tidy_help_open, move |s| {
                        toggle_tidy_help(s, Action::ToggleTidyHelp)
                    })
                    .key("memory-tidy-info"),
                ),
            ))
            .children(
                (self.tidy_state[scope_slot(scope)] == TidyState::Failed).then(|| {
                    rune_theme_codenomad::feedback::inline_error(t("settings.memory.tidyFailed"))
                }),
            );
        if scope == Scope::Project {
            match project {
                None => {
                    return panel.child(
                        text(t("settings.memory.noProject"))
                            .text_role(TextRole::Small)
                            .role("status"),
                    );
                }
                Some(target) if !target.online() => {
                    return panel.child(
                        text(t("settings.memory.error.unavailable"))
                            .text_role(TextRole::Small)
                            .role("status"),
                    );
                }
                _ => {}
            }
        }
        if let Some(error) = self.failed {
            let retry = act.clone();
            panel = panel.child(
                layout::action_row()
                    .key("memory-review-error-actions")
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(layout::button(
                        t("settings.memory.retry"),
                        self.flight.is_some(),
                        move |s| retry(s, Action::Retry),
                    )),
            );
        }
        let Some(list) = &self.snapshot else {
            return panel.children(self.flight.is_some().then(|| {
                text(t("settings.memory.loading"))
                    .text_role(TextRole::Small)
                    .role("status")
            }));
        };
        if list.entries.is_empty() {
            return panel.children(self.failed.is_none().then(|| {
                text(t("settings.memory.empty"))
                    .text_role(TextRole::Small)
                    .role("status")
            }));
        }
        let count = t("settings.memory.count")
            .replace("{count}", &list.entries.len().to_string())
            .replace("{limit}", &scope.limit().to_string());
        let mut a11y_label = format!("{} {count}", t("settings.memory.entries"));
        let mut badges: Vec<(&'static str, bool)> = Vec::new();
        let baseline = self
            .key
            .as_ref()
            .and_then(|key| self.seen.baseline(key.owner.seen_key(), &list.scope_key));
        if self.key.is_some() {
            let (mut has_new, mut has_modified, mut has_flagged) = (false, false, false);
            for (index, entry) in list.entries.iter().enumerate() {
                if !has_flagged && entry.flagged {
                    has_flagged = true;
                }
                if !has_new || !has_modified {
                    let (created, updated) =
                        self.entry_times.get(index).copied().unwrap_or((None, None));
                    match super::super::seen::Seen::badge_for_times(baseline, created, updated) {
                        Some("settings.memory.new") => has_new = true,
                        Some("settings.memory.modified") => has_modified = true,
                        _ => {}
                    }
                }
                if has_new && has_modified && has_flagged {
                    break;
                }
            }
            for (present, badge_key, warning) in [
                (has_new, "settings.memory.new", false),
                (has_modified, "settings.memory.modified", false),
                (has_flagged, "settings.memory.flagged", true),
            ] {
                if present {
                    let badge_text = t(badge_key);
                    badges.push((badge_text, warning));
                    a11y_label.push(' ');
                    a11y_label.push_str(badge_text);
                }
            }
        }
        let mut rows = col().full_width().separate(Space::Xs);
        if self.expanded {
            for (index, entry) in list.entries.iter().enumerate() {
                let Some(key) = &self.key else { break };
                let edit = Edit {
                    entry: entry.clone(),
                    key: key.clone(),
                    namespace: list.scope_key.clone(),
                };
                let read = open.clone();
                let kind = t(match entry.kind {
                    memory::Kind::Fact => "settings.memory.type.fact",
                    memory::Kind::Preference => "settings.memory.type.preference",
                    memory::Kind::Reference => "settings.memory.type.reference",
                });
                let (created, updated) =
                    self.entry_times.get(index).copied().unwrap_or((None, None));
                rows = rows.child(
                    layout::action_row()
                        .key(&entry.id)
                        .child(
                            layout::button(&entry.title, self.writing(), move |s| {
                                read(s, edit.clone())
                            })
                            .content_direction(),
                        )
                        .child(text(kind).text_role(TextRole::Small))
                        .children(
                            super::super::seen::Seen::badge_for_times(baseline, created, updated)
                                .map(|badge| chrome::memory_badge(t(badge), false)),
                        )
                        .children(
                            entry
                                .flagged
                                .then(|| chrome::memory_badge(t("settings.memory.flagged"), true)),
                        ),
                );
            }
        }
        panel.child(
            chrome::disclosure_with_badges(
                &a11y_label,
                &count,
                &badges,
                self.expanded,
                rows,
                move |s| act(s, Action::Fold),
            )
            .key("memory-entries-disclosure"),
        )
    }
}
