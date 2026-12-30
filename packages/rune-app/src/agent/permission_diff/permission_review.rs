use super::{PagedFrameSpec, PagedSlot, ReviewLoadTarget, render_paged_frame};
use crate::{
    agent::Ui,
    agent_api::{
        ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview,
        AutomationTrigger, Permission, PermissionReviewDetail,
    },
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    card::Card,
    catalogue,
    chip::{Chip, ChipTone},
    form_controls,
    layout::{self, Layout},
    loading, tool_card,
};
use std::rc::Rc;

const INLINE_TOOLS_LIMIT: usize = 8;

fn labeled_value(key: &str, label: &str, value: &str, role: TextRole) -> El {
    col()
        .full_width()
        .separate(Space::Xxs)
        .child(form_controls::field_heading(label, false))
        .child(
            text(value)
                .text_role(role)
                .wrap_anywhere()
                .selectable(true)
                .key(key),
        )
}

fn format_trigger(trigger: &AutomationTrigger) -> String {
    let render_locale = locale();
    let (key, value, tz) = match trigger {
        AutomationTrigger::At { at, tz } => (
            "instanceShell.automations.trigger.at",
            at.as_str(),
            tz.as_deref(),
        ),
        AutomationTrigger::Every { every, tz } => (
            "instanceShell.automations.trigger.every",
            every.as_str(),
            tz.as_deref(),
        ),
        AutomationTrigger::Cron { cron, tz } => (
            "instanceShell.automations.trigger.cron",
            cron.as_str(),
            tz.as_deref(),
        ),
    };
    let mut formatted = catalogue::format(render_locale, key, &[("value", value)]);
    if let Some(zone) = tz.filter(|zone| !zone.is_empty()) {
        formatted.push_str(&format!(" ({zone})"));
    }
    formatted
}

fn visibility_presentation(visibility: ArtifactVisibility) -> (&'static str, ChipTone) {
    match visibility {
        ArtifactVisibility::Local => (
            t("permissionApproval.review.visibility.local"),
            ChipTone::InsetBordered,
        ),
        ArtifactVisibility::Private => (
            t("permissionApproval.review.visibility.private"),
            ChipTone::Warning,
        ),
        ArtifactVisibility::Public => (
            t("permissionApproval.review.visibility.public"),
            ChipTone::Danger,
        ),
    }
}

fn save_scope_card(save: &[String]) -> Option<El> {
    if save.is_empty() {
        return None;
    }
    let mut card = Card::inset()
        .key("permission-save-scope")
        .separate(Space::Xs)
        .child(form_controls::field_heading(
            t("permissionApproval.review.saveScope"),
            false,
        ));
    for pattern in save {
        card = card.child(
            text(pattern)
                .text_role(TextRole::Mono)
                .wrap_anywhere()
                .selectable(true),
        );
    }
    Some(card.build())
}

fn render_tools(tools: &[String], pane_max_h: f32) -> El {
    let label = t("permissionApproval.review.tools");
    let mut section = col()
        .full_width()
        .separate(Space::Xxs)
        .child(form_controls::field_heading(label, false));
    if tools.is_empty() {
        return section.child(
            form_controls::field_description(t("permissionApproval.review.noTools"))
                .key("permission-review-tools-empty"),
        );
    }
    let joined = tools.join("\n");
    if tools.len() > INLINE_TOOLS_LIMIT {
        let content = tool_card::search_code(&joined, "", false, true, None);
        section = section.child(
            tool_card::readable_tool_pane(content, false, label, pane_max_h)
                .key("permission-review-tools")
                .hover_scrollbar(),
        );
    } else {
        section = section.child(
            text(joined)
                .text_role(TextRole::Mono)
                .wrap_anywhere()
                .selectable(true)
                .key("permission-review-tools"),
        );
    }
    section
}

fn render_automation(
    agent: &Ui,
    scope: &Rc<()>,
    permission: &Permission,
    review: &AutomationReview,
    pane_max_h: f32,
) -> El {
    let mut card = Card::inset()
        .key("permission-review-automation")
        .separate(Space::Xs)
        .child(
            Chip::new(t("permissionApproval.review.unattended"))
                .tone(ChipTone::Warning)
                .key("permission-review-unattended")
                .build(),
        )
        .child(labeled_value(
            "permission-review-automation-name",
            t("permissionApproval.review.automationName"),
            &review.name,
            TextRole::UiSmall,
        ))
        .child(labeled_value(
            "permission-review-schedule",
            t("instanceShell.automations.detail.trigger"),
            &format_trigger(&review.trigger),
            TextRole::Mono,
        ));

    if let AutomationPayload::Code { tools, .. } = &review.payload {
        card = card.child(render_tools(tools, pane_max_h));
    }

    let mut section = col().full_width().separate(Space::Sm).child(card.build());
    let Some(paged) = agent
        .permission_reviews
        .get(&permission.id)
        .and_then(|entry| entry.payload.as_ref())
    else {
        return section.child(form_controls::field_error(
            "permission-review-unavailable",
            t("permissionApproval.review.unavailable"),
        ));
    };

    let (heading, copy_label, source) = match &review.payload {
        AutomationPayload::Command(command) => (
            t("instanceShell.automations.detail.action.shell"),
            t("permissionApproval.review.copyCommand"),
            command.as_ref(),
        ),
        AutomationPayload::Code { code, .. } => (
            t("instanceShell.automations.detail.action.code"),
            t("permissionApproval.review.copyCode"),
            code.as_ref(),
        ),
    };
    section = section.child(render_paged_frame(
        scope,
        &permission.id,
        permission.target_session(agent.session_id()),
        paged,
        source,
        pane_max_h,
        PagedFrameSpec {
            slot: PagedSlot::Payload,
            heading,
            title: heading,
            copy_label,
            previous_label: t("permissionApproval.review.previousPage"),
            next_label: t("permissionApproval.review.nextPage"),
            copy_key: "permission-review-copy",
            previous_key: "permission-review-previous",
            next_key: "permission-review-next",
            source_key_prefix: "permission-review-source-",
        },
    ));
    section
}

fn render_artifact_publish(review: &ArtifactPublishReview) -> El {
    let (visibility_label, visibility_tone) = visibility_presentation(review.visibility);
    let visibility = col()
        .full_width()
        .separate(Space::Xxs)
        .child(form_controls::field_heading(
            t("permissionApproval.review.visibility"),
            false,
        ))
        .child(
            Chip::new(visibility_label)
                .tone(visibility_tone)
                .key("permission-review-visibility")
                .build(),
        );
    Card::inset()
        .key("permission-review-artifact")
        .separate(Space::Xs)
        .child(visibility)
        .child(labeled_value(
            "permission-review-artifact-title",
            t("permissionApproval.review.title"),
            &review.title,
            TextRole::UiSmall,
        ))
        .child(labeled_value(
            "permission-review-artifact-provider",
            t("permissionApproval.review.provider"),
            &review.provider,
            TextRole::Mono,
        ))
        .child(labeled_value(
            "permission-review-artifact-destination",
            t("permissionApproval.review.destination"),
            &review.destination,
            TextRole::Mono,
        ))
        .build()
}

fn load_button(
    scope: &Rc<()>,
    target: ReviewLoadTarget,
    label: &str,
    disabled: bool,
    key: &'static str,
) -> El {
    let focus_anchor = if target.summary.action.is_empty() {
        "pending-toggle"
    } else {
        form_controls::FORM_FOCUS_ANCHOR
    };
    layout::button_tx(
        label,
        disabled,
        crate::screen::action_tx(scope, move |s, tx| {
            if let Some(agent) = &mut s.agent
                && agent.request_permission_review_detail(&target)
                && tx.focus_within(key)
            {
                tx.focus(focus_anchor, tx.focus_visible() || tx.by_keys());
            }
        }),
    )
    .key(key)
}

pub(in crate::agent) fn view(
    agent: &Ui,
    scope: &Rc<()>,
    permission: &Permission,
    pane_max_h: f32,
) -> Option<El> {
    let save = save_scope_card(&permission.save);
    let Some(detail) = permission.detail.as_ref() else {
        return save.filter(|_| permission.can_save);
    };
    let mut section = col().full_width().separate(Space::Sm);
    if let Some(save) = save {
        section = section.child(save);
    }

    let load_target = || ReviewLoadTarget {
        id: permission.id.clone(),
        generation: agent.permissions_lane.generation,
        target_session: permission.target_session(agent.session_id()).to_owned(),
        is_own: agent.is_own_permission(permission),
        summary: permission.review(),
    };
    let live_authority = agent.online
        && agent.permissions_lane.known
        && !agent.scope_missing
        && !agent.dock_collapsed;
    let body = if !permission.review_v2 || *detail == PermissionReviewDetail::Unavailable {
        form_controls::field_error(
            "permission-review-unavailable",
            t("permissionApproval.review.unavailable"),
        )
    } else if !live_authority {
        load_button(
            scope,
            load_target(),
            t("permissionApproval.review.loadDetails"),
            true,
            "permission-review-load",
        )
    } else {
        match detail {
            PermissionReviewDetail::Deferred => {
                if agent.is_loading_permission_review(&permission.id) {
                    loading::status(t("rune.loading")).key("permission-review-loading")
                } else if agent.permission_detail_failed.as_deref() == Some(permission.id.as_str())
                {
                    col()
                        .full_width()
                        .separate(Space::Xs)
                        .child(form_controls::field_error(
                            "permission-review-error",
                            t("permissionApproval.review.loadFailed"),
                        ))
                        .child(load_button(
                            scope,
                            load_target(),
                            t("permissionReceipts.retry"),
                            agent.permissions_locked(),
                            "permission-review-retry",
                        ))
                } else {
                    load_button(
                        scope,
                        load_target(),
                        t("permissionApproval.review.loadDetails"),
                        agent.permissions_locked(),
                        "permission-review-load",
                    )
                }
            }
            PermissionReviewDetail::Automation(review) => {
                render_automation(agent, scope, permission, review, pane_max_h)
            }
            PermissionReviewDetail::ArtifactPublish(review) => render_artifact_publish(review),
            PermissionReviewDetail::Unavailable => form_controls::field_error(
                "permission-review-unavailable",
                t("permissionApproval.review.unavailable"),
            ),
        }
    };
    Some(section.child(body))
}
