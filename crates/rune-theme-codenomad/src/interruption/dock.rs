use super::bounds::{finite_positive, input_minimum, measured};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{Cx, El};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockKind {
    Question,
    Permission,
}

pub enum DockHeading<'a> {
    Own {
        title: &'a str,
        session_title: Option<&'a str>,
    },
    Project {
        title: &'a str,
    },
    Origin {
        kind_label: &'a str,
        source_title: &'a str,
    },
}

pub struct DockCollapsedPill<'a, S: 'static> {
    pub label: &'a str,
    pub on_open: std::rc::Rc<dyn Fn(&mut S)>,
}

pub struct DockOriginActions<'a, S: 'static> {
    pub parent_label: Option<&'a str>,
    pub view_conversation: Option<(&'a str, std::rc::Rc<dyn Fn(&mut S, &mut rune::Tx)>)>,
}

pub struct DockExternalPreview<'a, S: 'static> {
    pub aria_label: &'a str,
    pub origin_label: &'a str,
    pub count: usize,
    pub on_open: std::rc::Rc<dyn Fn(&mut S)>,
}

pub struct DockHeader<'a, S: 'static> {
    pub kind: DockKind,
    pub heading: DockHeading<'a>,
    pub collapsed: bool,
    pub toggle_label: &'a str,
    pub toggle_tooltip: &'a str,
    pub on_toggle: std::rc::Rc<dyn Fn(&mut S)>,
    pub collapsed_pill: Option<DockCollapsedPill<'a, S>>,
    pub navigation: Option<El>,
    pub origin_actions: Option<DockOriginActions<'a, S>>,
    pub external_preview: Option<DockExternalPreview<'a, S>>,
}

pub fn dock_header<S: 'static>(spec: DockHeader<'_, S>) -> El {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    let accent = t.color("accent-primary");
    let bg = crate::palettes::mix_srgb_color(accent, 0.09, t.color("surface-chrome"));
    let border = crate::palettes::mix_srgb_color(accent, 0.38, t.color("border-base"));
    let kind_icon = match spec.kind {
        DockKind::Question => &crate::shell::icons::MESSAGE_CIRCLE_QUESTION,
        DockKind::Permission => &crate::shell::icons::SHIELD_CHECK,
    };
    let heading_size = t.number("font-size-sm").px();
    let heading_style = rune::TextStyle::new(heading_size, t.number("font-weight-semibold").px())
        .lh(heading_size * t.number("line-height-tight").px());
    let origin_title_size = t.number("font-size-lg").px();
    let origin_title_style =
        rune::TextStyle::new(origin_title_size, t.number("font-weight-semibold").px())
            .lh(origin_title_size * t.number("line-height-tight").px());
    // Rune drops the texts inside a labelled button, so the toggle's name carries the heading.
    let (heading_name, heading_source) = match &spec.heading {
        DockHeading::Own {
            title,
            session_title,
        } => (*title, session_title.unwrap_or_default().trim()),
        DockHeading::Project { title } => (*title, ""),
        DockHeading::Origin {
            kind_label,
            source_title,
        } => (*kind_label, source_title.trim()),
    };
    let toggle_name = [heading_name, heading_source, spec.toggle_label]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let title_col = match spec.heading {
        DockHeading::Own {
            title,
            session_title,
        } => {
            let mut col = rune::col().shrink().min_w(0.0).gap(2.0).child(
                rune::text(title)
                    .key("pending-heading")
                    .font(heading_style)
                    .color(t.color("text-primary"))
                    .truncate(),
            );
            if let Some(session_title) = session_title.map(str::trim).filter(|s| !s.is_empty()) {
                col = col.child(
                    rune::text(session_title)
                        .key("pending-session-title")
                        .text_role(TextRole::Small)
                        .color(t.color("text-secondary"))
                        .truncate(),
                );
            }
            col
        }
        DockHeading::Project { title } => rune::col().shrink().min_w(0.0).gap(2.0).child(
            rune::text(title)
                .key("pending-heading")
                .font(heading_style)
                .color(t.color("text-primary"))
                .truncate(),
        ),
        DockHeading::Origin {
            kind_label,
            source_title,
        } => {
            if spec.collapsed {
                let single_line = format!("{kind_label} · {source_title}");
                rune::col().shrink().min_w(0.0).gap(2.0).child(
                    rune::text(single_line)
                        .key("pending-heading")
                        .font(heading_style)
                        .color(t.color("text-primary"))
                        .truncate(),
                )
            } else {
                rune::col()
                    .key("pending-heading")
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        rune::text(format!("{kind_label} · "))
                            .key("pending-origin-kind")
                            .font(heading_style)
                            .color(t.color("text-primary"))
                            .truncate(),
                    )
                    .child(
                        rune::text(source_title)
                            .key("pending-origin-title")
                            .font(origin_title_style)
                            .color(t.color("text-primary"))
                            .wrap_anywhere(),
                    )
            }
        }
    };
    let on_toggle = spec.on_toggle;
    let toggle = crate::disclosure::DisclosureHeader::new(!spec.collapsed)
        .key("pending-toggle")
        .label(toggle_name)
        .help(spec.toggle_tooltip)
        .grow_trigger(true)
        .gap(gap)
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .hover(crate::disclosure::HoverFill::Surface)
        .chevron(
            crate::disclosure::selector_chevron(spec.collapsed, 14.0)
                .color(t.color("text-secondary")),
        )
        .child(rune::icon(kind_icon, 18.0).color(accent).a11y_hidden())
        .child(title_col)
        .on_toggle(move |s: &mut S| on_toggle(s))
        .build();
    let mut top = rune::row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(gap)
        .child(toggle);
    if spec.collapsed_pill.is_some() || spec.navigation.is_some() {
        let mut actions = rune::row().center_y().gap(gap);
        if let Some(pill) = spec.collapsed_pill {
            let open = pill.on_open;
            let on_open: crate::shell::notices::sidebar::ClearAction<S> =
                std::rc::Rc::new(move |s, _| open(s));
            actions = actions.child(
                crate::shell::notices::sidebar::session_status_pill(
                    "pending-collapsed-pill",
                    crate::shell::notices::sidebar::SessionBadgeKind::Permission,
                    pill.label,
                    None,
                    Some(pill.label),
                    Some(on_open),
                )
                .expanded(false),
            );
        }
        if let Some(nav) = spec.navigation {
            actions = actions.child(nav);
        }
        top = top.child(actions);
    }
    let mut header = rune::col()
        .key("pending-header")
        .w_full()
        .gap(gap)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(bg)
        .border_sides(
            if spec.collapsed {
                [1.0, 0.0, 0.0, 0.0]
            } else {
                [1.0, 0.0, 1.0, 0.0]
            },
            border,
        )
        .border_layout()
        .child(top);
    if !spec.collapsed
        && let Some(origin_actions) = spec.origin_actions
        && (origin_actions.parent_label.is_some() || origin_actions.view_conversation.is_some())
    {
        let mut row = rune::row()
            .key("pending-origin-actions")
            .w_full()
            .center_y()
            .justify_between()
            .gap(gap);
        if let Some(parent_label) = origin_actions.parent_label {
            row = row.child(
                rune::text(parent_label)
                    .key("pending-origin-parent")
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
        } else {
            row = row.child(rune::el().grow(1.0));
        }
        if let Some((view_label, on_view)) = origin_actions.view_conversation {
            row = row.child(
                layout::button_tx(view_label, false, move |s, tx| on_view(s, tx))
                    .key("pending-view-conversation"),
            );
        }
        header = header.child(row);
    }
    if let Some(preview) = spec.external_preview {
        let on_open = preview.on_open;
        let min_h = t.metric("button", "minHeight").px();
        let trigger = rune::row()
            .w_full()
            .min_w(0.0)
            .min_h(min_h)
            .center_y()
            .gap(gap)
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .fill(t.color("surface-control"))
            .hover(t.color("surface-interactive-hover"))
            .border(1.0, t.color("border-base"))
            .border_layout()
            .child(
                rune::icon(&crate::shell::icons::CHEVRON_UP, 16.0)
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            )
            .child(
                rune::text(preview.origin_label)
                    .key("pending-external-preview-label")
                    .font(heading_style)
                    .color(t.color("text-primary"))
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                rune::text(preview.count.to_string())
                    .key("pending-external-preview-count")
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary")),
            );
        let banner = crate::disclosure::Disclosure::<S>::new(false)
            .key("pending-external-preview")
            .label(format!("{} · {}", preview.aria_label, preview.count))
            .hover(crate::disclosure::HoverFill::None)
            .trigger(trigger)
            .on_toggle(move |s: &mut S| on_open(s))
            .build_trigger();
        header = header.child(banner);
    }
    header
}

pub fn dock_body() -> El {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    rune::col()
        .key("pending-body")
        .focus_return("pending-toggle")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(gap)
        .padding(gap)
}

/// Builds the dock panel alongside the maximum height available to `pending-content-*` at the cap.
pub fn panel<S>(
    cx: &Cx<S>,
    picker: bool,
    pending: bool,
    has_error: bool,
    collapsed: bool,
) -> (El, f32) {
    let t = tokens(layout::dark());
    let gap = t.space(Space::Sm).px();
    let control = t.metric("button", "minHeight").px();
    let mut root = rune::col()
        .key("agent-panel")
        .focus_return("composer")
        .w_full()
        .fill(t.color("surface-overlay"));
    if pending {
        root = root
            .border_sides([0.0, 0.0, 0.0, 3.0], t.color("accent-primary"))
            .border_layout();
    } else {
        root = root.gap(gap).padding(gap);
    }
    if !picker && !pending {
        return (root, input_minimum());
    }
    let error = if has_error {
        measured(cx, "agent-error-row", control)
    } else {
        0.0
    };
    if pending && collapsed && !picker {
        let header = measured(cx, "pending-header", control + gap);
        let desired = header + if has_error { error + gap * 2.0 } else { 0.0 };
        return (root.h(desired), input_minimum());
    }
    let header = if pending {
        measured(cx, "pending-header", control + gap)
    } else {
        0.0
    };
    let footer = if pending {
        measured(cx, "pending-actions", control)
    } else {
        0.0
    };
    let search = if picker {
        measured(cx, "model-search", input_minimum())
    } else {
        0.0
    };
    let regions = usize::from(picker) + usize::from(pending);
    let sections = usize::from(has_error) + usize::from(pending) * 2 + usize::from(picker) * 2;
    let chrome = header + error + footer + search + gap * (sections + 1) as f32;
    let minimum = chrome + input_minimum() * regions as f32;
    let session = measured(cx, "session-stack", minimum);
    let shell = measured(cx, "application-shell", session);
    let window = finite_positive(cx.window_size().1).map_or(shell, |height| height.max(shell));
    // .interruption-dock max-height:min(60%,45vh), with the measured minimum winning.
    let bound = dock_bound(session, window, minimum);
    let natural_fields = if pending {
        measured(cx, "pending-fields", input_minimum())
    } else {
        0.0
    };
    let natural_models = if picker {
        measured(cx, "model-items", input_minimum())
    } else {
        0.0
    };
    let desired =
        minimum + (natural_fields + natural_models - input_minimum() * regions as f32).max(0.0);
    let content_cap = (bound - chrome).floor().max(input_minimum());
    (root.h(desired.min(bound)), content_cap)
}

/// Full-width host wrapping an active interruption/picker panel so both mount and layout hooks run.
pub fn panel_host(panel: El) -> El {
    rune::el().key("agent-panel-host").w_full().child(panel)
}

fn dock_bound(session: f32, window: f32, minimum: f32) -> f32 {
    (session * 0.60).min(window * 0.45).max(minimum)
}
