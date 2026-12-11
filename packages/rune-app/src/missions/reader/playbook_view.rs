//! Playbook reader view matching `packages/ui/src/components/mission-playbook-reader.tsx`.
//! Displays the playbook description, steps, roles, and folded English instructions read from
//! `GET /api/missions/playbooks?taskMode=...`.
use super::{sections::local_plain_section_body, view::Scoped};
use crate::{
    missions::{directory::Panel, task_rows::role_label},
    strings::{locale, t},
};
use codenomad_client::missions::{TaskMode, Template};
use rune::{El, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout},
    missions::{self as mtheme, CalloutTone},
};

pub(super) fn render_playbook<S: 'static>(
    panel: &Panel,
    scoped: &Scoped<S>,
    template: Template,
    task_mode: TaskMode,
) -> El {
    let mut content = mtheme::column()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .key("mission-playbook-reader")
        .child(
            text(t(template_description_key(template)))
                .text_role(TextRole::Body)
                .wrap_anywhere(),
        );

    let details = panel.reader.playbook_details(task_mode);
    let failed = panel.reader.playbook_failed(task_mode);

    if details.is_none() && !failed {
        return content.child(theme::note(t("missions.playbook.loading"), "status"));
    }
    if failed && details.is_none() {
        let retry_owner = scoped.clone();
        return content
            .child(mtheme::callout(
                t("missions.playbook.unavailable"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s: &mut S, tx| {
                            if let Some(p) = retry_owner.get(s) {
                                p.reader.retry_playbook();
                                p.wake();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-playbook-retry"),
                ),
            );
    }

    let Some(entry) = details.and_then(|d| d.find(template)) else {
        return content.child(mtheme::callout(
            t("missions.playbook.unavailable"),
            CalloutTone::Danger,
            "alert",
        ));
    };

    content = content.child(
        text(t("missions.playbook.english"))
            .text_role(TextRole::Small)
            .wrap_anywhere(),
    );

    if !entry.sequence.is_empty() {
        let mut steps = mtheme::playbook_section(t("missions.playbook.steps"));
        for (idx, step) in entry.sequence.iter().enumerate() {
            steps = steps.child(
                text(format!("{}. {step}", idx + 1))
                    .text_role(TextRole::Body)
                    .wrap_anywhere(),
            );
        }
        content = content.child(steps);
    }

    let mut roles =
        mtheme::playbook_section(t("missions.playbook.roles")).child(mtheme::playbook_role_row(
            t("missions.control.profiles.role.coordinator"),
            t("missions.playbook.coordinator"),
        ));
    for role in &entry.roles {
        let localized = role_label(&role.id);
        let title = if localized.is_empty() || localized == role.id {
            role.title.as_str()
        } else {
            &localized
        };
        roles = roles.child(mtheme::playbook_role_row(title, &role.purpose));
    }
    content = content.child(roles);

    let inst_disc = format!("playbook-instructions-{template:?}-{task_mode:?}");
    let inst_open = panel.reader.is_disclosure_open(&inst_disc);
    let inst_owner = scoped.clone();
    let inst_key = inst_disc.clone();
    let mut inst_block = mtheme::column().separate(Space::Xs).child(
        layout::button(
            t("missions.playbook.instructions"),
            false,
            move |s: &mut S| {
                if let Some(p) = inst_owner.get(s) {
                    p.reader.toggle_disclosure(&inst_key);
                    p.wake();
                }
            },
        )
        .expanded(inst_open)
        .key("mission-playbook-instructions-toggle"),
    );

    if inst_open {
        let mode_label = t(match task_mode {
            TaskMode::Native => "missions.taskMode.native",
            TaskMode::Independent => "missions.taskMode.independent",
        });
        let note = catalogue::format(
            locale(),
            "missions.playbook.instructionsNote",
            &[("mode", mode_label)],
        );
        inst_block = inst_block
            .child(text(note).text_role(TextRole::Small).wrap_anywhere())
            .child(folded_prompt(
                panel,
                scoped,
                &format!("playbook-once-{template:?}"),
                t("missions.playbook.coordinatorOnce"),
                &entry.prompts.coordinator.once,
            ))
            .child(folded_prompt(
                panel,
                scoped,
                &format!("playbook-daily-{template:?}"),
                t("missions.playbook.coordinatorDaily"),
                &entry.prompts.coordinator.daily,
            ));

        for role in &entry.roles {
            if let Some(received) = entry.prompts.roles.get(&role.id) {
                let localized = role_label(&role.id);
                let title = if localized.is_empty() || localized == role.id {
                    role.title.as_str()
                } else {
                    &localized
                };
                let body_text = match &received.session {
                    Some(session) if !session.is_empty() => format!(
                        "{}\n\n{}\n\n{}\n\n{}",
                        t("missions.playbook.assignment"),
                        received.assignment,
                        t("missions.playbook.session"),
                        session,
                    ),
                    _ => received.assignment.clone(),
                };
                inst_block = inst_block.child(folded_prompt(
                    panel,
                    scoped,
                    &format!("playbook-role-{template:?}-{}", role.id),
                    title,
                    &body_text,
                ));
            }
        }
    }

    content.child(inst_block)
}

fn folded_prompt<S: 'static>(
    panel: &Panel,
    scoped: &Scoped<S>,
    disc_id: &str,
    title: &str,
    body_text: &str,
) -> El {
    let open = panel.reader.is_disclosure_open(disc_id);
    let toggle_owner = scoped.clone();
    let toggle_id = disc_id.to_owned();
    let mut block = mtheme::column().separate(Space::Xs).child(
        layout::button(title, false, move |s: &mut S| {
            if let Some(p) = toggle_owner.get(s) {
                p.reader.toggle_disclosure(&toggle_id);
                p.wake();
            }
        })
        .expanded(open)
        .key(format!("mission-playbook-toggle-{disc_id}")),
    );
    if open {
        block = block.child(local_plain_section_body(
            panel, scoped, disc_id, body_text, true,
        ));
    }
    block
}

fn template_description_key(template: Template) -> &'static str {
    match template {
        Template::Custom => "missions.control.template.custom.description",
        Template::Debug => "missions.control.template.debug.description",
        Template::Wayfinder => "missions.control.template.wayfinder.description",
        Template::Delivery => "missions.control.template.delivery.description",
        Template::Compare => "missions.control.template.compare.description",
    }
}
