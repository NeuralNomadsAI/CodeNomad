//! Card renderers for every `WorkflowNodeKind` inside `rune_kit::NodeGraph`.
use super::{
    super::{REPEAT, WORKFLOW, status_badge, status_icon},
    IdAction, WORKFLOW_METRICS, WorkflowLoopRow, WorkflowNode, WorkflowNodeKind,
};
use crate::{
    Space, TextRole,
    button::Button,
    chip::{Chip, ChipTone},
    layout::{Layout, dark},
    primitives::{TxAction, enter_or_space_action},
    tokens,
};
use rune::{El, Tx, col, icon, row, text};
use rune_kit::ControlSize;
use std::rc::Rc;

/// Callbacks invoked by interactive controls rendered inside workflow cards.
pub(super) struct CardActions<S> {
    pub on_step_activate: Option<IdAction<S>>,
    pub on_sub_mission_expand: Option<IdAction<S>>,
    pub on_sub_mission_collapse: Option<IdAction<S>>,
    pub on_sub_mission_open: Option<IdAction<S>>,
}

impl<S> Clone for CardActions<S> {
    fn clone(&self) -> Self {
        Self {
            on_step_activate: self.on_step_activate.clone(),
            on_sub_mission_expand: self.on_sub_mission_expand.clone(),
            on_sub_mission_collapse: self.on_sub_mission_collapse.clone(),
            on_sub_mission_open: self.on_sub_mission_open.clone(),
        }
    }
}

pub(super) fn render_card<S: 'static>(
    node: &WorkflowNode,
    size: [f32; 2],
    selected: bool,
    actions: &CardActions<S>,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let border_color = t.color(if selected {
        "accent-primary"
    } else {
        "border-base"
    });
    let border_width = if selected { 1.5 } else { 1.0 };

    let card = match &node.kind {
        WorkflowNodeKind::Root {
            status_label,
            status_tone,
            playbook_label,
            revision_label,
        } => {
            let mut meta_parts = Vec::new();
            if let Some(playbook) = playbook_label.as_deref().filter(|s| !s.is_empty()) {
                meta_parts.push(playbook);
            }
            if let Some(rev) = revision_label.as_deref().filter(|s| !s.is_empty()) {
                meta_parts.push(rev);
            }
            let header = row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(
                    icon(&WORKFLOW, 14.0)
                        .color(t.color("accent-primary"))
                        .a11y_hidden(),
                )
                .child(
                    text(&node.title)
                        .font(t.text_tight(TextRole::Small))
                        .color(t.color("text-primary"))
                        .truncate()
                        .remaining()
                        .min_w(0.0),
                )
                .child(status_badge(status_label, *status_tone).shrink());
            let mut body = col()
                .size(size[0], size[1])
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .justify_center()
                .separate(Space::Xxs)
                .fill(t.color("surface-secondary"))
                .border(border_width, border_color)
                .border_layout()
                .radius(t.number("radius-md").px())
                .child(header);
            if !meta_parts.is_empty() {
                body = body.child(
                    text(meta_parts.join(" · "))
                        .font(t.text_tight(TextRole::Caption))
                        .color(t.color("text-muted"))
                        .truncate(),
                );
            }
            body
        }
        WorkflowNodeKind::Task {
            glyph,
            status_label,
            status_tone,
            verdict_label,
            verdict_tone,
            role_model,
            retired,
            changed_badge,
        } => {
            let ink = t.color(if *retired {
                "text-muted"
            } else {
                "text-primary"
            });
            let title_el = if *retired {
                rune::rich(&node.title, Vec::new()).strikes([(0, node.title.len(), Some(ink))])
            } else {
                text(&node.title)
            };
            let top = row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(status_icon(glyph, *status_tone))
                .child(
                    title_el
                        .font(t.text_tight(TextRole::Small))
                        .color(ink)
                        .max_lines(2)
                        .remaining()
                        .min_w(0.0),
                );
            let mut badges = row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Xxs).px())
                .child(status_badge(status_label, *status_tone).shrink());
            if let Some(verdict) = verdict_label.as_deref().filter(|s| !s.is_empty()) {
                badges = badges
                    .child(status_badge(verdict, verdict_tone.unwrap_or(*status_tone)).shrink());
            }
            if let Some(changed) = changed_badge.as_deref().filter(|s| !s.is_empty()) {
                badges = badges.child(
                    Chip::new(changed)
                        .tone(ChipTone::Neutral)
                        .truncate()
                        .build_for(is_dark)
                        .shrink(),
                );
            }
            let mut body = col()
                .size(size[0], size[1])
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .justify_between()
                .fill(t.color("surface-secondary"))
                .border(border_width, border_color)
                .border_layout()
                .radius(t.number("radius-md").px())
                .child(top)
                .child(badges);
            if !role_model.is_empty() {
                body = body.child(
                    text(role_model)
                        .font(t.text_tight(TextRole::Caption))
                        .color(t.color("text-muted"))
                        .truncate(),
                );
            }
            body
        }
        WorkflowNodeKind::CollapsedLoop {
            subtitle,
            status_tone,
            rows,
        } => {
            let header = col()
                .full_width()
                .h(WORKFLOW_METRICS.loop_header_height)
                .px(t.space(Space::Sm).px())
                .justify_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .child(
                    row()
                        .full_width()
                        .min_w(0.0)
                        .center_y()
                        .gap(t.space(Space::Xs).px())
                        .child(status_icon(&REPEAT, *status_tone))
                        .child(
                            text(&node.title)
                                .font(t.text_tight(TextRole::Small))
                                .color(t.color("text-primary"))
                                .truncate()
                                .remaining()
                                .min_w(0.0),
                        ),
                )
                .child(
                    text(subtitle)
                        .font(t.text_tight(TextRole::Caption))
                        .color(t.color("text-muted"))
                        .truncate(),
                );
            let mut body = col()
                .size(size[0], size[1])
                .pb(WORKFLOW_METRICS.loop_footer_padding)
                .fill(t.color("surface-secondary"))
                .border(border_width, border_color)
                .border_layout()
                .radius(t.number("radius-md").px())
                .child(header);
            for item in rows {
                body = body.child(loop_row(item, actions.on_step_activate.clone(), is_dark));
            }
            body
        }
        WorkflowNodeKind::SubMissionCard {
            glyph,
            status_label,
            status_tone,
            summary,
            expand_label,
            open_label,
        } => {
            let header = row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(status_icon(glyph, *status_tone))
                .child(
                    text(&node.title)
                        .font(t.text_tight(TextRole::Small))
                        .color(t.color("text-primary"))
                        .truncate()
                        .remaining()
                        .min_w(0.0),
                )
                .child(status_badge(status_label, *status_tone).shrink());
            let mut card = col()
                .size(size[0], size[1])
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .justify_between()
                .fill(t.color("surface-secondary"))
                .border(border_width, border_color)
                .border_layout()
                .radius(t.number("radius-md").px())
                .child(header)
                .child(
                    text(summary)
                        .font(t.text_tight(TextRole::Caption))
                        .color(t.color("text-muted"))
                        .truncate(),
                );
            if actions.on_sub_mission_expand.is_some() || actions.on_sub_mission_open.is_some() {
                let mut footer = row()
                    .full_width()
                    .min_w(0.0)
                    .center_y()
                    .gap(t.space(Space::Xs).px());
                if let Some(expand_cb) = actions.on_sub_mission_expand.clone()
                    && !expand_label.is_empty()
                {
                    let id = node.id.clone();
                    footer = footer.child(
                        Button::secondary(expand_label)
                            .key(format!("workflow-sub-expand-{}", node.id))
                            .control_size(ControlSize::Small)
                            .on_press_tx(move |s: &mut S, tx| expand_cb(s, id.clone(), tx))
                            .build_for(is_dark)
                            .shrink(),
                    );
                }
                if let Some(open_cb) = actions.on_sub_mission_open.clone() {
                    let id = node.id.clone();
                    footer = footer.child(
                        Button::ghost(open_label)
                            .key(format!("workflow-sub-open-{}", node.id))
                            .control_size(ControlSize::Small)
                            .on_press_tx(move |s: &mut S, tx| open_cb(s, id.clone(), tx))
                            .build_for(is_dark)
                            .shrink(),
                    );
                }
                card = card.child(footer);
            }
            card
        }
        WorkflowNodeKind::SubMissionGroup {
            glyph,
            status_label,
            status_tone,
            collapse_label,
            open_label,
        } => {
            let mut header = row()
                .full_width()
                .h(WORKFLOW_METRICS.group_padding[0] - 8.0)
                .px(t.space(Space::Sm).px())
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(status_icon(glyph, *status_tone))
                .child(
                    text(&node.title)
                        .font(t.text_tight(TextRole::Small))
                        .color(t.color("text-primary"))
                        .truncate()
                        .remaining()
                        .min_w(0.0),
                )
                .child(status_badge(status_label, *status_tone).shrink());
            if let Some(collapse_cb) = actions.on_sub_mission_collapse.clone() {
                let id = node.id.clone();
                header = header.child(
                    Button::ghost(collapse_label)
                        .key(format!("workflow-sub-collapse-{}", node.id))
                        .control_size(ControlSize::Small)
                        .on_press_tx(move |s: &mut S, tx| collapse_cb(s, id.clone(), tx))
                        .build_for(is_dark)
                        .shrink(),
                );
            }
            if let Some(open_cb) = actions.on_sub_mission_open.clone() {
                let id = node.id.clone();
                header = header.child(
                    Button::ghost(open_label)
                        .key(format!("workflow-sub-open-{}", node.id))
                        .control_size(ControlSize::Small)
                        .on_press_tx(move |s: &mut S, tx| open_cb(s, id.clone(), tx))
                        .build_for(is_dark)
                        .shrink(),
                );
            }
            col()
                .size(size[0], size[1])
                .fill(t.color("surface-secondary").alpha(0.5))
                .border(border_width, border_color)
                .border_layout()
                .radius(t.number("radius-lg").px())
                .child(header)
        }
    };

    match node.help.as_deref().filter(|s| !s.is_empty()) {
        Some(help) => card.help(help),
        None => card,
    }
}

fn loop_row<S: 'static>(
    item: &WorkflowLoopRow,
    on_step_activate: Option<IdAction<S>>,
    is_dark: bool,
) -> El {
    let t = tokens(is_dark);
    let ink = t.color(if item.retired {
        "text-muted"
    } else {
        "text-primary"
    });
    let label_el = if item.retired {
        rune::rich(&item.title, Vec::new()).strikes([(0, item.title.len(), Some(ink))])
    } else {
        text(&item.title)
    };
    let mut line = row()
        .key(format!("workflow-loop-step-{}", item.step_id))
        .full_width()
        .h(WORKFLOW_METRICS.loop_row_height)
        .px(t.space(Space::Sm).px())
        .center_y()
        .gap(t.space(Space::Xxs).px())
        .fill(t.color(if item.selected {
            "surface-inset"
        } else {
            "surface-secondary"
        }))
        .child(
            text(&item.round_label)
                .font(t.text_tight(TextRole::Caption))
                .color(t.color("text-muted"))
                .shrink(),
        )
        .child(status_icon(item.glyph, item.status_tone))
        .child(
            label_el
                .font(t.text_tight(TextRole::Caption))
                .color(ink)
                .truncate()
                .remaining()
                .min_w(0.0),
        )
        .child(status_badge(&item.status_label, item.status_tone).shrink());
    if let Some(verdict) = item.verdict_label.as_deref().filter(|s| !s.is_empty()) {
        line = line
            .child(status_badge(verdict, item.verdict_tone.unwrap_or(item.status_tone)).shrink());
    }
    if let Some(cb) = on_step_activate {
        let mut a11y_label = format!(
            "{} {} · {}",
            item.round_label, item.title, item.status_label
        );
        if let Some(verdict) = item.verdict_label.as_deref().filter(|s| !s.is_empty()) {
            a11y_label.push_str(" · ");
            a11y_label.push_str(verdict);
        }
        let step_id = item.step_id.clone();
        let press: TxAction<S> = Rc::new(move |s, tx| cb(s, step_id.clone(), tx));
        let on_key = enter_or_space_action(press.clone());
        line = line
            .role("button")
            .label(a11y_label)
            .focusable(true)
            .cursor(rune::Cursor::Pointer)
            .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
            .hover_fill(t.color("surface-inset"))
            .on_press(move |s: &mut S, tx: &mut Tx| press(s, tx))
            .on_key(on_key);
    }
    line
}
