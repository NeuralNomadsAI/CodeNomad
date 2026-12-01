//! Right-panel Status: Background Shells row primitives and Shell Output Dialog (`ST2`),
//! aligned with Solid `background-shell-row.tsx`, `status-shells.css`, `shell-output-dialog.tsx`,
//! and `output-window.tsx`.

use crate::{
    Space, TextRole, ansi, kit,
    layout::{self, Layout, enter_action},
    status_panel, tokens,
};
use rune::{Cursor, El, Icon, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant};
use std::rc::Rc;

const ROW_HEIGHT: f32 = 28.0;
const COMPACT_ICON_BTN: f32 = 24.0;

static CHECK: Icon = Icon {
    name: "lucide-shell-check",
    view: 24.0,
    body: r#"<path d="M20 6 9 17l-5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MINUS: Icon = Icon {
    name: "lucide-shell-minus",
    view: 24.0,
    body: r#"<path d="M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static X_MARK: Icon = Icon {
    name: "lucide-shell-x",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></g>"#,
};

static REFRESH_CW: Icon = Icon {
    name: "lucide-shell-refresh-cw",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></g>"#,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellRowState {
    Running,
    Exited,
    Failed,
    Timeout,
    Killed,
}

/// Compact refresh toolbar row for the Background Shells Status section.
pub fn background_shells_toolbar<S: 'static>(
    refresh_label: &str,
    refreshing: bool,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let k = kit(layout::dark());
    let action = Rc::new(on_refresh);
    let click = action.clone();
    let btn = IconButton::new(&REFRESH_CW)
        .label(refresh_label)
        .help(refresh_label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(refreshing)
        .on_press_tx(move |s: &mut S, tx| click(s, tx))
        .build(&k)
        .on_key(enter_action(action))
        .w(COMPACT_ICON_BTN)
        .h(COMPACT_ICON_BTN)
        .key("background-shells-refresh");
    row().full_width().items_center().child(btn)
}

/// Collapse multi-line or padded commands into one visual line, matching HTML whitespace
/// collapsing inside Solid `.status-process-label` (`white-space: nowrap; truncate`) (`ST20`).
fn single_line_command(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    for part in command.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

/// One Background Shell row matching Solid `.status-process-card` (`background-shell-row.tsx`).
#[allow(clippy::too_many_arguments)]
pub fn background_shell_row<S: 'static>(
    id: &str,
    program: Option<&str>,
    args: Option<&str>,
    full_command: &str,
    status_label: &str,
    state: ShellRowState,
    tooltip: &str,
    remove_label: &str,
    removing: bool,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
    on_remove: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let k = kit(layout::dark());

    let indicator = match state {
        ShellRowState::Running => el()
            .w(6.0)
            .h(6.0)
            .radius(3.0)
            .fill(t.color("status-ready-fg"))
            .mx(2.0),
        ShellRowState::Killed => icon(&MINUS, 10.0).color(t.color("text-muted")),
        ShellRowState::Failed | ShellRowState::Timeout => {
            icon(&X_MARK, 10.0).color(t.color("status-error-fg"))
        }
        ShellRowState::Exited => icon(&CHECK, 10.0).color(t.color("text-muted")),
    };

    let font_size = t.number("font-size-xs").px();
    let regular = TextStyle::new(font_size, t.number("font-weight-regular").px());
    let semibold = TextStyle::new(font_size, t.number("font-weight-semibold").px());

    let mut label_row = row().grow(1.0).shrink().min_w(0.0).items_center().gap(4.0);
    if let Some(prog) = program {
        label_row = label_row.child(
            text(prog)
                .font(semibold)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
        if let Some(rest) = args.filter(|s| !s.is_empty()) {
            label_row = label_row.child(
                text(rest)
                    .font(regular)
                    .color(t.color("text-secondary"))
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
        }
    } else {
        label_row = label_row.child(
            text(single_line_command(full_command))
                .font(regular)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }

    let open_action = Rc::new(on_open);
    let open_click = open_action.clone();
    let accessible = format!("{full_command} — {status_label}");
    let command_key = format!("background-shell-open-{id}");
    let command_btn = row()
        .key(&command_key)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(ROW_HEIGHT)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-control"))
        .hover(t.color("surface-hover-overlay"))
        .border(1.0, t.color("border-base").alpha(0.5))
        .border_layout()
        .cursor(Cursor::Pointer)
        .focusable(true)
        .role("button")
        .label(accessible)
        .description(tooltip)
        .on_press_tx(move |s: &mut S, tx| open_click(s, tx))
        .child(indicator)
        .child(label_row);
    // The full command may itself contain line breaks.
    let metadata = tooltip
        .strip_prefix(full_command)
        .and_then(|details| details.strip_prefix('\n'))
        .unwrap_or(tooltip);
    let command_btn = status_panel::overlays::row_hint(
        &command_key,
        command_btn,
        full_command,
        metadata,
        open_action,
        status_panel::overlays::HintKind::Command,
    );

    let remove_action = Rc::new(on_remove);
    let remove_click = remove_action.clone();
    let remove_btn = IconButton::new(&status_panel::TRASH_2)
        .label(remove_label)
        .help(remove_label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(removing)
        .on_press_tx(move |s: &mut S, tx| remove_click(s, tx))
        .build(&k)
        .on_key(enter_action(remove_action))
        .w(COMPACT_ICON_BTN)
        .h(COMPACT_ICON_BTN)
        .key(format!("background-shell-remove-{id}"));

    row()
        .key(format!("background-shell-row-{id}"))
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .role("group")
        .label(full_command)
        .child(command_btn)
        .child(remove_btn)
}

/// Modal/floating output window matching Solid `ShellOutputDialog` + `OutputWindow` (`ST2`):
/// `--surface-overlay` window chrome, close button at upper right of `.window-header`,
/// command subtitle, Copy/Refresh/Stop actions, and scrollable `--surface-inset` ANSI output.
#[allow(clippy::too_many_arguments)]
pub fn shell_output_dialog<S: 'static>(
    title: &str,
    command: &str,
    close_label: &str,
    copy_label: &str,
    refresh_label: &str,
    stop_label: Option<&str>,
    loading_notice: Option<&str>,
    truncated_notice: Option<&str>,
    error_notice: Option<&str>,
    output_text: &str,
    loading: bool,
    stopping: bool,
    viewport: [f32; 2],
    on_copy: impl Fn(&mut S, &mut Tx) + 'static,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    on_stop: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    on_close: impl Fn(&mut S) + 'static,
    layer: &mut Vec<El>,
) {
    let t = tokens(layout::dark());
    let k = kit(layout::dark());
    let dialog_width = if viewport[0] > 0.0 {
        (viewport[0] - 32.0).clamp(280.0, 960.0)
    } else {
        760.0
    };
    let output_max_h = if viewport[1] > 0.0 {
        (viewport[1] * 0.80 - 170.0).clamp(160.0, 560.0)
    } else {
        420.0
    };

    let mut toolbar_actions = row()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .child(
            layout::button_tx(copy_label, output_text.is_empty(), on_copy).key("shell-output-copy"),
        )
        .child(layout::button_tx(refresh_label, loading, on_refresh).key("shell-output-refresh"));
    if let (Some(label), Some(handler)) = (stop_label, on_stop) {
        toolbar_actions = toolbar_actions.child(
            layout::button_tx(label, stopping, move |s: &mut S, tx| handler(s, tx))
                .key("shell-output-stop"),
        );
    }

    let toolbar = if dialog_width >= 560.0 {
        row()
            .full_width()
            .items_center()
            .gap(t.space(Space::Sm).px())
            .child(
                text(command)
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help(command)
                    .key("shell-output-subtitle"),
            )
            .child(toolbar_actions)
    } else {
        col()
            .full_width()
            .separate(Space::Xs)
            .child(
                text(command)
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .full_width()
                    .truncate()
                    .help(command)
                    .key("shell-output-subtitle"),
            )
            .child(toolbar_actions.full_width().wrap())
    };

    let mut body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(toolbar);

    if let Some(msg) = loading_notice {
        body = body.child(
            text(msg)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .role("status")
                .key("shell-output-loading"),
        );
    }
    if let Some(msg) = truncated_notice {
        body = body.child(
            text(msg)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .key("shell-output-truncated"),
        );
    }
    if let Some(err) = error_notice {
        body = body.child(
            text(err)
                .text_role(TextRole::Small)
                .color(t.color("status-error-fg"))
                .role("alert")
                .wrap()
                .key("shell-output-error"),
        );
    } else if loading_notice.is_none() {
        let code_body = ansi::code(output_text, true);
        body = body.child(
            col()
                .key("shell-output-content")
                .full_width()
                .min_h(120.0)
                .max_h(output_max_h)
                .inset_surface()
                .border(1.0, t.color("border-base"))
                .border_layout()
                .pad(Space::Md)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(code_body),
        );
    }

    let close_rc = Rc::new(on_close);
    layout::dialog("shell-output-dialog", title, close_label)
        .open(true)
        .fit()
        .width(dialog_width)
        .click_outside(true)
        .child(body)
        .on_close(move |s: &mut S| close_rc(s))
        .build(&k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn background_shell_row_and_output_dialog_expose_accessible_controls() {
        let mut rt = Runtime::new(
            false,
            |dialog_open, _| {
                layout::with_appearance(true, || {
                    let row_el = background_shell_row(
                        "sh_1",
                        Some("npm run dev"),
                        Some("--port 3000"),
                        "npm run dev --port 3000",
                        "Running",
                        ShellRowState::Running,
                        "npm run dev --port 3000\nRunning",
                        "Stop and remove",
                        false,
                        |_: &mut bool, _| {},
                        |_: &mut bool, _| {},
                    );
                    let mut overlays = Vec::new();
                    if *dialog_open {
                        shell_output_dialog(
                            "Background Output",
                            "npm run dev --port 3000",
                            "Close",
                            "Copy",
                            "Refresh",
                            Some("Stop and remove"),
                            None,
                            Some("Output truncated for display."),
                            None,
                            "\x1b[32mready\x1b[0m\n",
                            false,
                            false,
                            [1280.0, 800.0],
                            |_: &mut bool, _| {},
                            |_: &mut bool, _| {},
                            Some(Box::new(|_: &mut bool, _| {})),
                            |_: &mut bool| {},
                            &mut overlays,
                        );
                    }
                    layout::with_overlays(col().w_full().h_full().child(row_el), overlays)
                })
            },
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let row_a11y = rt.accessibility_json().to_string();
        assert!(
            row_a11y.contains("npm run dev --port 3000 — Running"),
            "{row_a11y}"
        );
        assert!(row_a11y.contains("Stop and remove"), "{row_a11y}");

        rt.update(|open, tx| {
            *open = true;
            tx.instant();
        });
        rt.frame(1.0);
        let dialog_a11y = rt.accessibility_json().to_string();
        assert!(dialog_a11y.contains("Background Output"), "{dialog_a11y}");
        assert!(
            dialog_a11y.contains("npm run dev --port 3000"),
            "{dialog_a11y}"
        );
        assert!(
            dialog_a11y.contains("Output truncated for display."),
            "{dialog_a11y}"
        );
        assert!(dialog_a11y.contains("ready"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Copy"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Refresh"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Stop and remove"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Close"), "{dialog_a11y}");
    }
}
