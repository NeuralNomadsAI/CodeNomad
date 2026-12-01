use super::{AutomationBadgeTone, TRASH_2, compact_ghost_button};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, Icon, Tx, row, text};

pub struct GoalLine<'a> {
    pub label: &'a str,
    pub status: &'a str,
    pub tone: AutomationBadgeTone,
    pub objective: &'a str,
    pub reason: &'a str,
    pub rounds: &'a str,
    pub rounds_label: &'a str,
    pub disabled: bool,
    pub busy: bool,
}

pub fn goal_line<S: 'static>(
    line: GoalLine<'_>,
    toggle: Option<(&'static Icon, &str, impl Fn(&mut S, &mut Tx) + 'static)>,
    clear_label: &str,
    clear: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (bg, fg) = line.tone.colors();
    let mut badge_text = t.text(TextRole::Small);
    badge_text.weight = t.number("font-weight-medium").px();
    let badge = row()
        .center()
        .px(6.0)
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color(bg))
        .child(text(line.status).font(badge_text).color(t.color(fg)));
    let summary_key = "status-goal-summary";
    let summary = row()
        .key(summary_key)
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("group")
        .label(format!("{}: {}", line.status, line.objective))
        .focusable(true)
        .child(badge)
        .child(
            text(line.objective)
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        );
    let summary =
        super::overlays::passive_summary::<S>(summary_key, summary, line.objective, line.reason);
    row()
        .key("status-goal-line")
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .role("group")
        .label(line.label)
        .description(line.reason)
        .busy(line.busy)
        .child(summary)
        .child(
            text(line.rounds)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .label(line.rounds_label)
                .help(line.rounds_label),
        )
        .children(toggle.map(|(glyph, label, action)| {
            goal_button(glyph, label, line.disabled, action).key("status-goal-toggle")
        }))
        .child(goal_button(&TRASH_2, clear_label, line.disabled, clear).key("status-goal-clear"))
}

fn goal_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    action: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    compact_ghost_button(glyph, label, disabled, action)
        .disabled(false)
        .aria_disabled(disabled)
        .focusable(true)
}
