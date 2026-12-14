use super::{choices::PICKER_WIDTH, *};
use crate::layout::{self, Layout};
use rune::{Cx, El, col, el, text};
use serde_json::Value;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

#[test]
fn collapsed_disclosure_announces_count_with_label() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                disclosure_with_meta(
                    "Variables",
                    Some("(2 variables)"),
                    None,
                    None,
                    false,
                    el(),
                    |_: &mut ()| {},
                )
            })
        },
        (320.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let trigger = node(&tree, "trigger").unwrap();
    assert_eq!(trigger["name"], "Variables (2 variables)");
}

#[test]
fn stepping_picker_steps_while_closed_and_opens_with_alt_down() {
    #[derive(Default)]
    struct State {
        open: bool,
        selected: usize,
    }
    const OPTIONS: [&str; 3] = ["One", "Two", "Three"];
    fn view(s: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let trigger = build_picker(
                stepping_picker("step", "Choice", &OPTIONS)
                    .current(Some(OPTIONS[s.selected]))
                    .open(s.open)
                    .on_toggle(|s: &mut State| s.open = !s.open)
                    .on_close(|s: &mut State| s.open = false)
                    .on_choose(|s: &mut State, value, _| {
                        s.open = false;
                        if let Some(index) = OPTIONS.iter().position(|&v| v == value) {
                            s.selected = index;
                        }
                    }),
                &mut layers,
            );
            col().w_full().h_full().child(trigger).children(layers)
        })
    }
    let mut rt = rune::Runtime::new(
        State::default(),
        view,
        (320.0, 240.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("step-trigger", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Down,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 1);

    rt.key(rune::KeyEvent {
        key: rune::Key::Up,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 0);

    rt.key(rune::KeyEvent {
        key: rune::Key::Down,
        mods: rune::Mods {
            alt: true,
            ..Default::default()
        },
    });
    rt.frame(0.02);
    assert!(rt.state.open);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("option0")));
}

#[test]
fn binary_row_item_exposes_path_to_accessibility_for_duplicate_labels() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        layout::render(cx, |_| {
            binary_list([
                binary_row_item(
                    "opencode",
                    Some("/usr/local/bin/opencode"),
                    None,
                    true,
                    false,
                    "bin-1".into(),
                    |_: &mut ()| {},
                    None::<(String, &str, fn(&mut ()))>,
                ),
                binary_row_item(
                    "opencode",
                    Some("/opt/alt/bin/opencode"),
                    None,
                    false,
                    false,
                    "bin-2".into(),
                    |_: &mut ()| {},
                    None::<(String, &str, fn(&mut ()))>,
                ),
            ])
        })
    }

    let mut rt = rune::Runtime::new((), view, (480.0, 240.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(
        a11y.contains("/usr/local/bin/opencode") && a11y.contains("/opt/alt/bin/opencode"),
        "binary paths must remain visible in accessibility output: {a11y}"
    );
}

#[test]
fn secondary_action_responds_once_to_click_enter_and_space_and_is_inert_when_disabled() {
    #[derive(Default)]
    struct State {
        enabled_hits: usize,
        disabled_hits: usize,
    }

    fn view(_: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(
                    secondary_action("Refresh", false, |s: &mut State| s.enabled_hits += 1)
                        .key("sec-enabled"),
                )
                .child(
                    secondary_action("Reset", true, |s: &mut State| s.disabled_hits += 1)
                        .key("sec-disabled"),
                )
        })
    }

    let mut rt = rune::Runtime::new(
        State::default(),
        view,
        (320.0, 200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let (x, y) = rt.find("sec-enabled").expect("enabled button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 1);

    rt.update(|_, tx| tx.focus("sec-enabled", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 2);

    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 3);

    let (dx, dy) = rt.find("sec-disabled").expect("disabled button");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn picker_row_stacks_full_width_while_language_row_stays_horizontal() {
    const OPTIONS: [&str; 2] = ["English", "Français"];

    fn render(stacked: bool, width: f32) -> rune::Runtime<(bool, f32)> {
        let mut rt = rune::Runtime::new(
            (stacked, width),
            |&(stacked, width), cx| {
                layout::render(cx, |_| {
                    with_stacked(stacked, || {
                        let mut layers = Vec::new();
                        let lang = build_picker(
                            language_picker("lang", "Language", &OPTIONS).current(Some("Français")),
                            &mut layers,
                        );
                        let perm = build_stacked_picker(
                            stepping_picker("perm", "Permissions", &OPTIONS)
                                .current(Some("English")),
                            &mut layers,
                        );
                        let inline = build_picker(
                            picker("inline", "Inline", &OPTIONS).current(Some("English")),
                            &mut layers,
                        );
                        col()
                            .w(width)
                            .child(language_row("Language", lang))
                            .child(picker_row("Permissions", None, perm))
                            .child(setting_row("Inline", inline))
                    })
                })
            },
            (width, 280.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    fn bounds(tree: &Value, key: &str) -> [f64; 4] {
        let arr = node(tree, key).expect("node")["bounds"].as_array().unwrap();
        [
            arr[0].as_f64().unwrap(),
            arr[1].as_f64().unwrap(),
            arr[2].as_f64().unwrap(),
            arr[3].as_f64().unwrap(),
        ]
    }

    let stacked_rt = render(true, 380.0);
    let stacked_tree = stacked_rt.accessibility_json();
    let perm_stacked = bounds(&stacked_tree, "perm-trigger");
    let lang_stacked = bounds(&stacked_tree, "lang-trigger");
    let inline_stacked = bounds(&stacked_tree, "inline-trigger");
    assert!(
        perm_stacked[2] >= 370.0,
        "stacked picker must expand to full row width: {perm_stacked:?}"
    );
    assert!(
        (inline_stacked[2] - PICKER_WIDTH as f64).abs() <= 1.0,
        "non-stacked inline picker must stay fixed width under with_stacked(true): {inline_stacked:?}"
    );
    assert!(
        (lang_stacked[2] - LANGUAGE_PICKER_WIDTH as f64).abs() <= 1.0,
        "language picker stays horizontal with its fixed width: {lang_stacked:?}"
    );
    assert!(
        perm_stacked[1] > lang_stacked[1] + lang_stacked[3],
        "stacked picker must sit below the language row and its own label: perm={perm_stacked:?} lang={lang_stacked:?}"
    );

    let wide_rt = render(false, 680.0);
    let wide_tree = wide_rt.accessibility_json();
    let perm_wide = bounds(&wide_tree, "perm-trigger");
    assert!(
        (perm_wide[2] - PICKER_WIDTH as f64).abs() <= 1.0,
        "desktop picker keeps its fixed width: {perm_wide:?}"
    );

    // Long disclosure and leading-checkbox labels wrap inside a 380pt mobile container without clipping.
    #[derive(Default)]
    struct WrapState {
        toggled: usize,
        disabled_toggled: usize,
    }
    let mut wrap_rt = rune::Runtime::new(
        WrapState::default(),
        |s, cx| {
            layout::render(cx, |_| {
                col()
                    .w(380.0)
                    .child(
                        disclosure(
                            "Agents et modèles · Coordinateur: build / openai/gpt-6.2-astra / high · Tâches: general / openai/gpt-6.2-sol / high",
                            false,
                            el(),
                            |_: &mut WrapState| {},
                        )
                        .key("long-disc"),
                    )
                    .child(
                        crate::selection_controls::Checkbox::setting_row(
                            "Supprimer une mission supprime aussi les conversations de ses tâches",
                            s.toggled % 2 == 0,
                        )
                        .on_toggle(|s: &mut WrapState| s.toggled += 1)
                        .build()
                        .key("long-check"),
                    )
                    .child(
                        crate::selection_controls::Checkbox::setting_row(
                            "Disabled wrapping checkbox",
                            false,
                        )
                        .disabled(true)
                        .on_toggle(|s: &mut WrapState| s.disabled_toggled += 1)
                        .build()
                        .key("disabled-check"),
                    )
            })
        },
        (380.0, 280.0),
        rune::Env::new(true, 1.0),
    );
    wrap_rt.frame(0.0);
    let wrap_tree = wrap_rt.accessibility_json();
    let disc_bounds = bounds(&wrap_tree, "trigger");
    let check_bounds = bounds(&wrap_tree, "long-check");
    assert!(
        disc_bounds[0] + disc_bounds[2] <= 380.5 && disc_bounds[3] > 28.0,
        "long disclosure trigger must wrap onto multiple lines inside 380pt: {disc_bounds:?}"
    );
    assert!(
        check_bounds[0] + check_bounds[2] <= 380.5 && check_bounds[3] > 28.0,
        "long Checkbox::setting_row must wrap onto multiple lines inside 380pt: {check_bounds:?}"
    );
    assert!(
        wrap_tree.to_string().contains("\"checked\""),
        "checked leading checkbox must expose checked a11y state: {wrap_tree}"
    );
    let (cx_pt, cy_pt) = wrap_rt.find("long-check").expect("long-check");
    wrap_rt.pointer_down(cx_pt, cy_pt);
    wrap_rt.pointer_up(cx_pt, cy_pt);
    wrap_rt.frame(0.02);
    assert_eq!(wrap_rt.state.toggled, 1);

    wrap_rt.update(|_, tx| tx.focus("long-check", true));
    wrap_rt.frame(0.02);
    wrap_rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    wrap_rt.frame(0.02);
    assert_eq!(wrap_rt.state.toggled, 2);

    wrap_rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    wrap_rt.frame(0.02);
    assert_eq!(wrap_rt.state.toggled, 3);

    let (dx_pt, dy_pt) = wrap_rt.find("disabled-check").expect("disabled-check");
    wrap_rt.pointer_down(dx_pt, dy_pt);
    wrap_rt.pointer_up(dx_pt, dy_pt);
    wrap_rt.frame(0.02);
    assert_eq!(wrap_rt.state.disabled_toggled, 0);
}

#[test]
fn ba78_stats_period_fits_narrow_stacked_width() {
    const OPTIONS: [&str; 2] = ["7 days", "30 days"];
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                with_stacked(true, || {
                    let mut layers = Vec::new();
                    let picker = build_stacked_picker(
                        stepping_picker("stats-period", "Period", &OPTIONS).current(Some("7 days")),
                        &mut layers,
                    );
                    let refresh = stats::refresh("Refresh", false, |_: &mut (), _| {});
                    col()
                        .w(280.0)
                        .child(stats::period("Period", picker, refresh))
                })
            })
        },
        (280.0, 200.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let trigger = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("stats-period-trigger"))
        .expect("stats-period-trigger");
    let refresh = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("stats-refresh"))
        .expect("stats-refresh");
    assert!(
        trigger.rect[0] + trigger.rect[2] <= 280.5 && trigger.rect[2] >= 120.0,
        "BA78: stacked stats period picker must fit inside 280px without overflow: {trigger:?}"
    );
    assert!(
        refresh.rect[0] + refresh.rect[2] <= 280.5,
        "BA78: stats refresh button must stay inside 280px: {refresh:?}"
    );
}

#[test]
fn remote_access_helpers_keep_horizontal_desktop_alignment_and_intrinsic_button_widths() {
    const ORIGINS: [&str; 2] = ["https://192.168.1.48:9898", "https://10.0.0.5:9898"];

    fn render(stacked: bool, expanded: bool, width: f32) -> rune::Runtime<(bool, bool, f32)> {
        let mut rt = rune::Runtime::new(
            (stacked, expanded, width),
            |&(stacked, expanded, width), cx| {
                layout::render_with_dark(cx, true, |_| {
                    with_stacked(stacked, || {
                        let mut layers = Vec::new();
                        let picker = build_stacked_picker(
                            wide_stepping_picker("remote-origin", "HTTPS address", &ORIGINS)
                                .current(Some(ORIGINS[0])),
                            &mut layers,
                        );
                        let pairing = remote_direct_pairing_row(
                            "Direct HTTPS pairing",
                            picker,
                            secondary_action_icon(
                                "Create HTTPS pairing link",
                                ActionIcon::Link,
                                false,
                                |_: &mut (bool, bool, f32)| {},
                            )
                            .key("pairing-btn"),
                        );
                        let device = remote_device_card(
                            "Android · Firefox",
                            "Remote Control",
                            None,
                            "Last seen 12/4/2026",
                            false,
                            secondary_action("Revoke", false, |_: &mut (bool, bool, f32)| {})
                                .key("revoke-btn"),
                        );
                        let summary = remote_summary_row(
                            [text("Username: codenomad")
                                .text_role(crate::TextRole::Small)
                                .wrap()
                                .key("username-line")],
                            Some(
                                secondary_action(
                                    "Change password",
                                    false,
                                    |_: &mut (bool, bool, f32)| {},
                                )
                                .key("password-btn"),
                            ),
                        );
                        let address = remote_address_card(
                            "addr-card".into(),
                            "http://127.0.0.1:9899",
                            "Loopback",
                            [
                                secondary_action_icon_tx(
                                    "Open",
                                    ActionIcon::ExternalLink,
                                    false,
                                    |_: &mut (bool, bool, f32), _| {},
                                )
                                .key("open-btn"),
                                secondary_action(
                                    "Copy link",
                                    false,
                                    |_: &mut (bool, bool, f32)| {},
                                )
                                .key("copy-btn"),
                            ],
                            None,
                            None,
                        );
                        let disclosure = remote_address_disclosure_toggle(
                            "other-addrs",
                            "Other addresses (3)",
                            expanded,
                            |s: &mut (bool, bool, f32)| {
                                s.1 = !s.1;
                            },
                        );
                        col()
                            .w(width)
                            .separate(crate::Space::Sm)
                            .child(pairing)
                            .child(device)
                            .child(summary)
                            .child(address)
                            .child(disclosure)
                    })
                })
            },
            (width, 640.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    let mut wide = render(false, false, 720.0);
    let find = |rt: &rune::Runtime<(bool, bool, f32)>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };

    // Direct HTTPS pairing sits on a single horizontal row on desktop.
    let trigger = find(&wide, "remote-origin-trigger");
    let pairing_btn = find(&wide, "pairing-btn");
    assert!(
        (trigger[1] - pairing_btn[1]).abs() < 6.0 && pairing_btn[0] >= trigger[0] + trigger[2],
        "desktop direct pairing picker and action must share one row: trigger={trigger:?} btn={pairing_btn:?}"
    );

    // Paired device card keeps Revoke intrinsic width on the right.
    let revoke_btn = find(&wide, "revoke-btn");
    assert!(
        revoke_btn[2] < 160.0 && revoke_btn[0] > 400.0,
        "Revoke button must stay intrinsic width on the right of device card: {revoke_btn:?}"
    );

    // Server password summary keeps intrinsic width for Change password on the right.
    let username = find(&wide, "username-line");
    let password_btn = find(&wide, "password-btn");
    assert!(
        password_btn[2] < 240.0 && password_btn[0] > username[0] + username[2],
        "Change password button must stay intrinsic width to the right of Username: user={username:?} btn={password_btn:?}"
    );

    // Reachable address card aligns Open and Copy link on the right of the URL.
    let open_btn = find(&wide, "open-btn");
    let copy_btn = find(&wide, "copy-btn");
    assert!(
        (open_btn[1] - copy_btn[1]).abs() < 4.0 && copy_btn[0] > open_btn[0] + open_btn[2],
        "address actions must sit horizontally side by side: open={open_btn:?} copy={copy_btn:?}"
    );

    // Other addresses disclosure bar toggles via click and keyboard.
    assert!(!wide.state.1);
    wide.click("other-addrs");
    wide.frame(0.0);
    assert!(wide.state.1);
    wide.update(|_, tx| tx.focus("other-addrs", true));
    wide.frame(0.0);
    wide.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    wide.frame(0.0);
    assert!(!wide.state.1);

    // Stacked mobile mode stacks Direct HTTPS pairing cleanly inside 360px.
    let narrow = render(true, false, 360.0);
    let narrow_trigger = find(&narrow, "remote-origin-trigger");
    let narrow_btn = find(&narrow, "pairing-btn");
    assert!(
        narrow_btn[1] >= narrow_trigger[1] + narrow_trigger[3] && narrow_trigger[2] >= 300.0,
        "stacked direct pairing must expand picker and place action below: trigger={narrow_trigger:?} btn={narrow_btn:?}"
    );
}

#[test]
fn icon_label_action_maps_stop_to_stop_square_not_info() {
    assert_eq!(
        actions::icon_label_glyph("stop").name,
        icons::STOP_SQUARE.name
    );
    assert_ne!(actions::icon_label_glyph("stop").name, icons::INFO.name);
}

#[test]
fn checkbox_table_stacks_columns_below_category_within_narrow_viewport() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                with_stacked(true, || {
                    let table = col()
                        .w(312.0)
                        .child(checkbox_table_header_with_info(
                            "Category",
                            [
                                ("Screen", el().size(20.0, 20.0)),
                                ("History", el().size(20.0, 20.0)),
                                ("System", el().size(20.0, 20.0)),
                            ],
                        ))
                        .child(checkbox_table_row(
                            "Long notification category label",
                            [
                                el().size(20.0, 20.0).key("cell-0"),
                                el().size(20.0, 20.0).key("cell-1"),
                                el().size(20.0, 20.0).key("cell-2"),
                            ],
                        ));
                    col().child(table)
                })
            })
        },
        (360.0, 240.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let els = rt.elements();
    let rowheader = els
        .iter()
        .find(|n| n.role == "rowheader")
        .expect("category rowheader");
    assert!(
        rowheader.rect[0] + rowheader.rect[2] <= 312.5,
        "category rowheader must fit within 312px: {rowheader:?}"
    );
    for key in ["cell-0", "cell-1", "cell-2"] {
        let cell = els
            .iter()
            .find(|n| n.key.as_deref() == Some(key))
            .expect(key);
        assert!(
            cell.rect[1] >= rowheader.rect[1] + rowheader.rect[3] - 0.5,
            "{key} must sit below category rowheader in stacked mode: header={:?} cell={:?}",
            rowheader.rect,
            cell.rect
        );
        assert!(
            cell.rect[0] + cell.rect[2] <= 312.5,
            "{key} must fit within 312px: {:?}",
            cell.rect
        );
    }
}

#[test]
fn shortcut_row_uses_inset_surface_and_info_row_stacks_on_narrow() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render_with_dark(cx, true, |_| {
                with_stacked(true, || {
                    col()
                        .w(320.0)
                        .child(shortcut_row(
                            "sc-row".into(),
                            "Open settings",
                            "Ctrl+,",
                            "Not set",
                            "Clear",
                            false,
                            |_: &mut ()| {},
                            Vec::new(),
                            Vec::new(),
                            None,
                            None,
                        ))
                        .child(
                            info_row("Install path", "/very/long/path/to/opencode/binary", false)
                                .key("info-stacked"),
                        )
                })
            })
        },
        (360.0, 300.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let t = crate::tokens(true);
    let els = rt.elements();
    assert!(
        els.iter()
            .any(|n| n.fill == t.color("surface-inset") && n.rect[2] >= 128.0),
        "read-only shortcut box must use surface-inset"
    );
    assert!(
        !els.iter()
            .any(|n| n.fill == t.color("surface-field") && (n.rect[2] - 184.0).abs() < 1.0),
        "read-only shortcut box must not use surface-field"
    );
    let label = els
        .iter()
        .find(|n| n.text.as_deref() == Some("Install path"))
        .expect("info label");
    let value = els
        .iter()
        .find(|n| n.text.as_deref() == Some("/very/long/path/to/opencode/binary"))
        .expect("info value");
    assert!(
        value.rect[1] >= label.rect[1] + label.rect[3] - 0.5,
        "stacked info_row must place value below label: label={:?} value={:?}",
        label.rect,
        value.rect
    );
}

#[test]
fn auth_modal_and_settings_modal_and_palette_editor_clamp_to_viewport() {
    #[derive(Default)]
    struct Dismissed(bool);
    let mut auth_rt = rune::Runtime::new(
        Dismissed::default(),
        |_, cx| {
            layout::render(cx, |_| {
                authentication_dialog_with_dismiss(
                    "Sign in",
                    Some("https://home.example.test"),
                    [el().h(420.0).w_full()],
                    None,
                    [primary_action("Sign in", false, |_: &mut Dismissed| {})],
                    Some(|s: &mut Dismissed| s.0 = true),
                )
            })
        },
        (360.0, 420.0),
        rune::Env::new(false, 1.0),
    );
    auth_rt.frame(0.0);
    let auth_els = auth_rt.elements();
    let auth_dialog = auth_els
        .iter()
        .find(|n| n.key.as_deref() == Some("direct-recovery-dialog"))
        .expect("direct-recovery-dialog");
    assert!(
        auth_dialog.border_color.is_some(),
        "auth dialog must keep its frame border"
    );
    assert!(
        auth_dialog.rect[2] <= 336.5,
        "auth dialog width must clamp to 360px viewport: {:?}",
        auth_dialog.rect
    );
    assert!(
        auth_dialog.rect[3] <= 420.0,
        "auth dialog height must fit inside 420px viewport via scrolling: {:?}",
        auth_dialog.rect
    );
    assert!(
        auth_els.iter().any(|n| n.scroll_axes[1]),
        "auth dialog body must be vertically scrollable"
    );
    let (cx_btn, cy_btn) = auth_rt
        .find("direct-recovery-close")
        .expect("direct-recovery-close header button");
    auth_rt.pointer_down(cx_btn, cy_btn);
    auth_rt.pointer_up(cx_btn, cy_btn);
    auth_rt.frame(0.02);
    assert!(
        auth_rt.state.0,
        "header close button must invoke on_dismiss"
    );

    let mut modal_rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                modal_dialog::<()>(
                    "tall-modal",
                    "Tall modal",
                    el().size(24.0, 24.0),
                    el().h(900.0).w_full(),
                    None,
                    |_, _| {},
                )
            })
        },
        WINDOW_MIN,
        rune::Env::new(false, 1.0),
    );
    modal_rt.frame(0.0);
    let modal_el = modal_rt
        .elements()
        .into_iter()
        .find(|n| n.key.as_deref() == Some("tall-modal"))
        .expect("tall-modal");
    assert!(
        modal_el.rect[3] <= WINDOW_MIN.1,
        "settings::modal_dialog must fit inside WINDOW_MIN height ({}): {:?}",
        WINDOW_MIN.1,
        modal_el.rect
    );

    let mut pal_rt = rune::Runtime::new(
        rune::TextEdit::new("#112233"),
        |edit, cx| {
            layout::render(cx, |_| {
                palette::color_editor(
                    "Accent",
                    "#112233",
                    [0x11, 0x22, 0x33],
                    edit,
                    "Close",
                    |s: &mut rune::TextEdit| s,
                    |_: &mut rune::TextEdit| {},
                    |_: &mut rune::TextEdit, _, _| {},
                    |_: &mut rune::TextEdit| {},
                )
            })
        },
        (260.0, 400.0),
        rune::Env::new(false, 1.0),
    );
    pal_rt.frame(0.0);
    let pal_el = pal_rt
        .elements()
        .into_iter()
        .find(|n| n.key.as_deref() == Some("palette-color-editor"))
        .expect("palette-color-editor");
    assert!(
        pal_el.rect[2] <= 236.5,
        "palette-color-editor must clamp below 280px on narrow viewports: {:?}",
        pal_el.rect
    );
}
