//! Right-panel Status: Background Shells row primitives and output window,
//! aligned with Solid `background-shell-row.tsx`, `status-shells.css`, `shell-output-dialog.tsx`,
//! and `output-window.tsx`.

use crate::{
    Length, Space, TextRole, ansi, composer,
    icon_button::{IconButton, IconButtonProfile, IconButtonTemplate},
    icons::{CHECK, MINUS, REFRESH_CW, X_MARK},
    layout::{self, Layout},
    output_window, status_panel, tokens,
};
use rune::{Cursor, El, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const ROW_HEIGHT: f32 = 28.0;
const COMMAND_MAX_HEIGHT: f32 = 140.0;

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
    let btn = IconButton::action(&REFRESH_CW, refresh_label)
        .profile(IconButtonProfile::Compact)
        .disabled(refreshing)
        .activate_on_space(false)
        .key("background-shells-refresh")
        .on_press_tx(on_refresh)
        .build();
    row().full_width().items_center().child(btn)
}

/// Collapse multi-line or padded commands into one visual line, matching HTML whitespace
/// collapsing inside Solid `.status-process-label` (`white-space: nowrap; truncate`).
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
    remove_label: &str,
    removing: bool,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
    on_remove: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());

    let indicator = match state {
        ShellRowState::Running => {
            crate::status_dot::StatusDot::new(crate::status_dot::DotTone::Ready)
                .compact()
                .build()
                .mx(2.0)
        }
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
    let row_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        ROW_HEIGHT
    };
    let command_btn = crate::list_row::apply_focus_ring(
        row()
            .key(&command_key)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(row_h)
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
            .on_press(move |s: &mut S, tx: &mut rune::Tx| open_click(s, tx)),
        layout::dark(),
        crate::list_row::RowFocusRing::Default,
    )
    .child(indicator)
    .child(label_row);
    let command_btn = status_panel::overlays::row_hint(
        &command_key,
        command_btn,
        full_command,
        status_label,
        open_action,
        status_panel::overlays::HintKind::Command,
    );

    let remove_btn = IconButton::danger(&status_panel::TRASH_2, remove_label)
        .profile(IconButtonProfile::Compact)
        .disabled(removing)
        .activate_on_space(false)
        .key(format!("background-shell-remove-{id}"))
        .on_press_tx(on_remove)
        .build();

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

fn header_icon_button<S: 'static>(
    key: &'static str,
    glyph: &'static rune::Icon,
    label: &str,
    disabled: bool,
    template: IconButtonTemplate,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::with_template(glyph, label, template)
        .profile(IconButtonProfile::Window)
        .key(key)
        .help(label)
        .disabled(disabled)
        .on_press_tx(on_press)
        .build()
}

/// Background shell command pane, output pane, and icon actions inside the diagnostic window.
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
    position: &output_window::Position,
    return_focus: Option<&str>,
    on_copy: impl Fn(&mut S, &mut Tx) + 'static,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    on_stop: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    on_close: impl Fn(&mut S) + 'static,
    layer: &mut Vec<El>,
) {
    let t = tokens(layout::dark());
    let mut toolbar_actions = output_window::actions()
        .child(header_icon_button(
            "shell-output-copy",
            &composer::icons::COPY,
            copy_label,
            output_text.is_empty(),
            IconButtonTemplate::Action,
            on_copy,
        ))
        .child(header_icon_button(
            "shell-output-refresh",
            &REFRESH_CW,
            refresh_label,
            loading,
            IconButtonTemplate::Action,
            on_refresh,
        ));
    if let (Some(label), Some(handler)) = (stop_label, on_stop) {
        toolbar_actions = toolbar_actions.child(header_icon_button(
            "shell-output-stop",
            &status_panel::TRASH_2,
            label,
            stopping,
            IconButtonTemplate::Danger,
            move |s: &mut S, tx| handler(s, tx),
        ));
    }

    let mut body = col().full_width().separate(Space::Sm);

    if !command.is_empty() {
        body = body.child(
            crate::card::Card::inset()
                .key("shell-output-command")
                .max_height_px(COMMAND_MAX_HEIGHT)
                .scrollable(ScrollSpec {
                    stick_bottom: false,
                })
                .pad_style(crate::card::CardPadding::Compact)
                .no_gap()
                .child(
                    text(command)
                        .text_role(TextRole::MonoSmall)
                        .color(t.color("text-primary"))
                        .literal_direction()
                        .wrap(),
                )
                .build(),
        );
    }

    if let Some(msg) = loading_notice {
        body = body.child(
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Info, msg)
                .key("shell-output-loading")
                .build(),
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
    // A read error keeps the output read so far, and with it the reading position; the alert
    // follows the output so a window following its end shows it.
    if loading_notice.is_none() && (error_notice.is_none() || !output_text.is_empty()) {
        let code_body = ansi::code(output_text, true);
        body = body.child(
            crate::card::Card::inset()
                .key("shell-output-content")
                .min_height_px(120.0)
                .pad_style(crate::card::CardPadding::Regular)
                .no_gap()
                .child(code_body)
                .build(),
        );
    }
    if let Some(err) = error_notice {
        body = body.child(
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Error, err)
                .color(t.color("status-error-fg"))
                .key("shell-output-error")
                .build(),
        );
    }

    layer.push(output_window::view(
        "shell-output-dialog",
        title,
        None,
        close_label,
        return_focus,
        position,
        toolbar_actions,
        body,
        true,
        on_close,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn background_shell_row_and_output_dialog_expose_accessible_controls() {
        #[derive(Default)]
        struct State {
            dialog_open: bool,
            position: output_window::Position,
            copied: usize,
            refreshed: usize,
            stopped: usize,
        }
        const MULTILINE_CMD: &str =
            "echo line1\necho line2\necho line3\necho line4\necho line5\necho line6\necho line7";
        let mut rt = Runtime::new(
            State::default(),
            |s, _| {
                layout::with_appearance(true, || {
                    let row_el = background_shell_row(
                        "sh_1",
                        Some("npm run dev"),
                        Some("--port 3000"),
                        "npm run dev --port 3000",
                        "Running",
                        ShellRowState::Running,
                        "Stop and remove",
                        false,
                        |_: &mut State, _| {},
                        |_: &mut State, _| {},
                    );
                    let mut overlays = Vec::new();
                    if s.dialog_open {
                        shell_output_dialog(
                            "Background Output",
                            MULTILINE_CMD,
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
                            &s.position,
                            None,
                            |s: &mut State, _| s.copied += 1,
                            |s: &mut State, _| s.refreshed += 1,
                            Some(Box::new(|s: &mut State, _| s.stopped += 1)),
                            |s: &mut State| s.dialog_open = false,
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

        rt.update(|s, tx| {
            s.dialog_open = true;
            tx.instant();
        });
        for _ in 0..3 {
            rt.frame(0.02);
        }
        let dialog_a11y = rt.accessibility_json().to_string();
        assert!(dialog_a11y.contains("Background Output"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("echo line1"), "{dialog_a11y}");
        assert!(
            dialog_a11y.contains("Output truncated for display."),
            "{dialog_a11y}"
        );
        assert!(dialog_a11y.contains("ready"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Copy"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Refresh"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Stop and remove"), "{dialog_a11y}");
        assert!(dialog_a11y.contains("Close"), "{dialog_a11y}");

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|entry| entry.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .visible
        };
        let header = rect_of(&rt, "shell-output-dialog-drag");
        let cmd_box = rect_of(&rt, "shell-output-command");
        let out_box = rect_of(&rt, "shell-output-content");
        assert!(
            header[3] < 60.0,
            "header must stay a compact single-line drag bar: {header:?}"
        );
        assert!(
            cmd_box[1] >= header[1] + header[3] - 1.0,
            "command box must sit below the header: header={header:?} cmd={cmd_box:?}"
        );
        assert!(
            out_box[1] >= cmd_box[1] + cmd_box[3] - 1.0,
            "output box must sit below the command box: cmd={cmd_box:?} out={out_box:?}"
        );

        // Dragging the header bar moves the dialog and keeps icon buttons clickable.
        let drag_x = header[0] + 40.0;
        let drag_y = header[1] + header[3] * 0.5;
        rt.pointer_down(drag_x, drag_y);
        rt.pointer_move(drag_x + 50.0, drag_y + 35.0);
        rt.frame(0.02);
        rt.pointer_up(drag_x + 50.0, drag_y + 35.0);
        rt.frame(0.02);
        let moved = rect_of(&rt, "shell-output-dialog-drag");
        assert!(
            (moved[0] - (header[0] + 50.0)).abs() < 2.0
                && (moved[1] - (header[1] + 35.0)).abs() < 2.0,
            "header drag must move dialog: before={header:?} after={moved:?}"
        );

        for key in [
            "shell-output-copy",
            "shell-output-refresh",
            "shell-output-stop",
        ] {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        }
        assert_eq!(rt.state.copied, 1);
        assert_eq!(rt.state.refreshed, 1);
        assert_eq!(rt.state.stopped, 1);
    }

    #[test]
    fn background_shell_row_scales_for_touch_and_exposes_command_hint() {
        let mut rt = Runtime::new(
            status_panel::Hints::default(),
            |hints, cx| {
                layout::render(cx, |_| {
                    layout::with_touch_controls(true, || {
                        let (panel, overlays) = status_panel::collect_overlays(hints, || {
                            col().w_full().child(background_shell_row(
                                "sh_1",
                                Some("npm"),
                                Some("run dev --port 3000"),
                                "npm run dev --port 3000",
                                "Running",
                                ShellRowState::Running,
                                "Stop and remove",
                                false,
                                |_: &mut status_panel::Hints, _| {},
                                |_: &mut status_panel::Hints, _| {},
                            ))
                        });
                        layout::with_overlays(panel, overlays)
                    })
                })
            },
            (360.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let min_touch = tokens(true).length(Length::TouchTarget).px();
        let open_btn = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("background-shell-open-sh_1"))
            .expect("background-shell-open-sh_1");
        assert!(
            open_btn.rect[3] >= min_touch - 0.5,
            "touch background shell row must meet TouchTarget ({min_touch}), got {:?}",
            open_btn.rect
        );
        rt.update(|_, tx| tx.focus("background-shell-open-sh_1", true));
        rt.frame(0.1);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("background-shell-open-sh_1-content")),
            "focusing background shell row must open its command hint overlay"
        );
    }
}
