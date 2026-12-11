use super::{AutomationBadgeTone, TRASH_2, compact_ghost_danger_button};
use crate::{
    Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    tokens,
};
use rune::{El, Icon, Tx, row, text};

/// The goal summary hint opens below its row (`overlays::passive_summary` places it).
pub(super) const SUMMARY_KEY: &str = "status-goal-summary";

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
    goal_line_with_prefix("status-goal", line, toggle, clear_label, clear)
}

pub fn goal_line_with_prefix<S: 'static>(
    prefix: &str,
    line: GoalLine<'_>,
    toggle: Option<(&'static Icon, &str, impl Fn(&mut S, &mut Tx) + 'static)>,
    clear_label: &str,
    clear: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    goal_line_inner(prefix, line, toggle, clear_label, clear, true)
}

/// Goal row rendered inside the collapsible Goal Status section (outer padding and divider are owned by `status_section_item`).
pub fn goal_section_row<S: 'static>(
    line: GoalLine<'_>,
    toggle: Option<(&'static Icon, &str, impl Fn(&mut S, &mut Tx) + 'static)>,
    clear_label: &str,
    clear: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    goal_line_inner("status-goal", line, toggle, clear_label, clear, false)
}

/// Compact pill + rounds summary for the collapsed Goal section header.
pub fn goal_collapsed_summary(status: &str, tone: AutomationBadgeTone, rounds: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("status-goal-collapsed-summary")
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(super::status_badge_pill(status, tone))
        .child(
            text(rounds)
                .text_role(TextRole::Small)
                .color(t.color("text-muted")),
        )
}

fn goal_line_inner<S: 'static>(
    prefix: &str,
    line: GoalLine<'_>,
    toggle: Option<(&'static Icon, &str, impl Fn(&mut S, &mut Tx) + 'static)>,
    clear_label: &str,
    clear: impl Fn(&mut S, &mut Tx) + 'static,
    standalone_chrome: bool,
) -> El {
    let t = tokens(layout::dark());
    let (bg, fg) = line.tone.colors();
    let mut badge_text = t.text(TextRole::Small);
    badge_text.weight = t.number("font-weight-medium").px();
    let badge = crate::chip::Chip::new(line.status)
        .tone(crate::chip::ChipTone::Custom {
            bg: t.color(bg),
            fg: t.color(fg),
            border: None,
        })
        .padding(6.0, 2.0)
        .font(badge_text)
        .build();
    let summary_key = if prefix == "status-goal" {
        SUMMARY_KEY.to_owned()
    } else {
        format!("{prefix}-summary")
    };
    let single_line = single_line_summary(line.objective);
    let summary_label = if single_line.is_empty() {
        line.status.to_owned()
    } else {
        format!("{}: {}", line.status, single_line)
    };
    let summary = row()
        .key(summary_key.clone())
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("group")
        .label(summary_label)
        .focusable(true)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
        .child(badge)
        .child(
            text(single_line)
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        );
    let summary =
        super::overlays::passive_summary::<S>(&summary_key, summary, line.objective, line.reason);
    let mut container = row()
        .key(format!("{prefix}-line"))
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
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
            goal_button(glyph, label, line.disabled, action).key(format!("{prefix}-toggle"))
        }))
        .child(
            compact_ghost_danger_button(&TRASH_2, clear_label, line.disabled, clear)
                .key(format!("{prefix}-clear")),
        );
    if standalone_chrome {
        container = container
            .pl(t.space(Space::Md).px())
            .pr(t.space(Space::Sm).px())
            .fill(t.color("surface-secondary"))
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    container
}

fn single_line_summary(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(256));
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn goal_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    action: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(glyph, label)
        .profile(IconButtonProfile::Compact)
        .disabled(disabled)
        .focusable_when_disabled(true)
        .on_press_tx(action)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn multiline_goal_objective_stays_one_compact_row() {
        let objective = (1..=25)
            .map(|i| format!("Line {i}: keep status goal on a single compact row"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut rt = Runtime::new(
            objective,
            |obj: &String, _| {
                rune::col()
                    .w_full()
                    .h_full()
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(goal_line(
                        GoalLine {
                            label: "Goal",
                            status: "Active",
                            tone: AutomationBadgeTone::Active,
                            objective: obj,
                            reason: "",
                            rounds: "0/50",
                            rounds_label: "0 of 50 rounds",
                            disabled: false,
                            busy: false,
                        },
                        Some((
                            &super::super::PAUSE,
                            "Pause",
                            |_: &mut String, _: &mut Tx| {},
                        )),
                        "Clear",
                        |_: &mut String, _: &mut Tx| {},
                    ))
            },
            (360.0, 600.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.02);
        let row_rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("status-goal-line"))
            .expect("status-goal-line element")
            .rect;
        assert!(
            row_rect[3] <= 44.0,
            "multiline goal must render as one compact row, got height {}",
            row_rect[3]
        );
    }

    #[test]
    fn disabled_goal_toggle_remains_focusable_and_inert() {
        let mut rt = Runtime::new(
            0usize,
            |_, cx| {
                layout::render(cx, |_| {
                    goal_line(
                        GoalLine {
                            label: "Goal",
                            status: "Active",
                            tone: AutomationBadgeTone::Active,
                            objective: "Finish verification",
                            reason: "",
                            rounds: "1/5",
                            rounds_label: "1 of 5 rounds",
                            disabled: true,
                            busy: false,
                        },
                        Some((
                            &super::super::PAUSE,
                            "Pause",
                            |hits: &mut usize, _: &mut Tx| *hits += 1,
                        )),
                        "Clear",
                        |_: &mut usize, _: &mut Tx| {},
                    )
                })
            },
            (360.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("status-goal-toggle", true));
        rt.frame(0.01);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-goal-toggle") && el.focused),
            "disabled goal toggle must accept keyboard focus"
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state, 0, "disabled goal toggle must stay inert on Enter");
    }
}
