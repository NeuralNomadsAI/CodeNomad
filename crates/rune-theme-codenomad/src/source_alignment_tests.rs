use crate::{
    Space, TextRole, attachment, catalogue, document_reader, git_panel, kit, layout, markdown,
    settings, shell, tabs, timeline, tokens, transcript,
};
use rune::{
    Color, Env, Family, Runtime, col, el,
    render::{KIND_INSET, KIND_RECT, KIND_SHADOW},
};
use rune_kit::Select;

#[test]
fn typography_roles_match_solid_scale() {
    for dark in [false, true] {
        let t = tokens(dark);

        let body = t.text(TextRole::Body);
        assert_eq!(body.size, 13.0);
        assert!((body.line_px() - 19.5).abs() < 0.01);
        assert_eq!(body.weight, 400.0);
        assert_eq!(body.family, Family::Sans);

        let ui_small = t.text(TextRole::UiSmall);
        assert_eq!(ui_small.size, 12.0);
        assert!((ui_small.line_px() - 18.0).abs() < 0.01);
        assert_eq!(ui_small.weight, 400.0);
        assert_eq!(ui_small.family, Family::Sans);

        let mono_small = t.text(TextRole::MonoSmall);
        assert_eq!(mono_small.size, 12.0);
        assert!((mono_small.line_px() - 18.0).abs() < 0.01);
        assert_eq!(mono_small.weight, 400.0);
        assert_eq!(mono_small.family, Family::Mono);

        for role in [TextRole::Small, TextRole::Caption] {
            let style = t.text(role);
            assert_eq!(style.size, 11.0);
            assert!((style.line_px() - 16.5).abs() < 0.01);
            assert_eq!(style.weight, 400.0);
        }

        let heading = t.text(TextRole::Heading);
        assert_eq!(heading.size, 16.0);
        assert!((heading.line_px() - 20.0).abs() < 0.01);
        assert_eq!(heading.weight, 600.0);
    }
}

#[test]
fn unified_markdown_style_matches_solid_values() {
    for dark in [false, true] {
        let k = kit(dark);
        let t = tokens(dark);
        let style = markdown::codenomad_markdown_style(&k, dark, Color::TRANSPARENT, true);
        let debug = format!("{style:?}");

        assert!(
            debug.contains("code_block_radius: 0.0"),
            "markdown code blocks must stay square: {debug}"
        );
        assert!(
            debug.contains("strong_weight: 400.0"),
            "strong_weight must match Solid --font-weight-regular (400): {debug}"
        );
        assert!(
            debug.contains(&format!(
                "strong_color: Some({:?})",
                t.color("message-assistant-border")
            )),
            "strong_color must match Solid --message-assistant-border: {debug}"
        );
        assert!(
            debug.contains(&format!(
                "heading_color: Some({:?})",
                t.color("text-primary")
            )),
            "heading_color must match Solid --text-primary: {debug}"
        );
        let assistant_debug = format!("{:?}", markdown::prose_style(&k, dark, true));
        assert!(
            assistant_debug.contains("paragraph_margin: [0.0, 0.0]"),
            "BA55: assistant thread prose must have zero paragraph margin: {assistant_debug}"
        );
        assert!(
            assistant_debug.contains("list_indent: 24.0")
                && assistant_debug.contains("list_gap: 4.0"),
            "BA56: assistant thread prose list indent must match Solid 1.5rem (24px): {assistant_debug}"
        );
        assert!(
            assistant_debug.contains("table_outline: None")
                && assistant_debug.contains("table_frame: None"),
            "BA94: thread prose must clear rounded table frame/outline for square corners: {assistant_debug}"
        );
        assert!(
            debug.contains("table_frame: Some("),
            "BA63: document preview codenomad_markdown_style must preserve table_frame: {debug}"
        );
        let user_debug = markdown::with_prose_accent(markdown::ProseAccent::User, || {
            format!("{:?}", markdown::prose_style(&k, dark, true))
        });
        assert!(
            user_debug.contains("paragraph_margin: [0.0, 0.0]"),
            "BA55: user thread prose must have zero paragraph margin: {user_debug}"
        );
        assert!(
            user_debug.contains("list_indent: 24.0") && user_debug.contains("list_gap: 4.0"),
            "BA56: user thread prose list indent must match Solid 1.5rem (24px): {user_debug}"
        );
        assert!(
            user_debug.contains("strong_weight: 400.0")
                && user_debug.contains(&format!(
                    "strong_color: Some({:?})",
                    t.color("message-user-border")
                ))
                && user_debug.contains(&format!(
                    "heading_color: Some({:?})",
                    t.color("message-user-border")
                )),
            "user prose must use --message-user-border for strong_color and heading_color: {user_debug}"
        );
        assert!(
            debug.contains("paragraph_margin: [0.0, 16.0]"),
            "BA63: document preview codenomad_markdown_style must keep [0, 16]: {debug}"
        );
        assert!(
            debug.contains("code_margin: [10.0, 10.0]"),
            "code_margin must match Solid [10, 10]: {debug}"
        );
        assert!(
            debug.contains("block_margin: [[8.0, 8.0], [0.0, 16.0], [14.4, 14.4]]"),
            "list/quote/rule margins must match Solid: {debug}"
        );
        assert!(
            debug.contains("list_indent: 36.0") && debug.contains("list_gap: 4.0"),
            "BA56: list indent/gap must match Solid outside markers (36, 4): {debug}"
        );
        assert!(
            debug.contains(
                "heading_margin: [[14.4, 8.8], [13.95, 8.53], [13.5, 8.25], [13.05, 7.98]]"
            ),
            "heading margins must match Solid h1..h4: {debug}"
        );
        assert!(
            debug.contains(
                "body: TextStyle { size: 13.351, weight: 400.0, family: Sans, line_height: 20.0"
            ),
            "BA59: markdown body font must match Solid optical measure (~13.35px / 20px Sans w400): {debug}"
        );
        assert!(
            debug.contains(
                "code_block: TextStyle { size: 12.0, weight: 400.0, family: Mono, line_height: 19.0"
            ),
            "BA61: markdown code block font must be 12px / 19px Mono w400: {debug}"
        );
        assert!(
            debug.contains(
                "headings: [TextStyle { size: 16.0, weight: 600.0, family: Sans, line_height: 20.8"
            ) && debug.contains("size: 15.5, weight: 600.0, family: Sans, line_height: 20.15")
                && debug.contains("size: 15.0, weight: 600.0, family: Sans, line_height: 19.5")
                && debug.contains("size: 14.5, weight: 600.0, family: Sans, line_height: 18.85"),
            "markdown h1..h4 fonts must match Solid readerHeading1..4: {debug}"
        );

        let quote_fill = t.color("surface-muted");
        let primary_ink = t.color("text-primary");
        let user_ink = t.color("message-user-border");
        const HEADINGS_MD: &str = "# H1\n\n## H2\n\n### H3\n\n#### H4\n\n##### H5\n\n###### H6";
        let mut prose_rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    markdown::prose::<()>(
                        &format!("{HEADINGS_MD}\n\n> Quoted line\n\n```rust\nlet x = 1;\n```"),
                        false,
                        false,
                        true,
                        None,
                        |_, _, _| {},
                        |_, _, _, _| {},
                        |_| None,
                        |_, _| false,
                        |body, _| body,
                        |body, _| body,
                    )
                    .w(480.0)
                })
            },
            (520.0, 640.0),
            Env::new(dark, 1.0),
        );
        prose_rt.frame(0.0);
        let prose_els = prose_rt.elements();
        assert!(
            prose_els.iter().any(|n| n.fill == quote_fill),
            "prose blockquote must paint surface-muted fill"
        );
        let mut heading_heights = Vec::new();
        for (expected_level, heading) in (1u32..=6).zip(["H1", "H2", "H3", "H4", "H5", "H6"]) {
            let node = prose_els
                .iter()
                .find(|n| n.role == "heading" && n.text.as_deref() == Some(heading))
                .unwrap_or_else(|| panic!("missing assistant heading '{heading}'"));
            assert_eq!(
                node.text_color,
                Some(primary_ink),
                "assistant heading '{heading}' must use text-primary"
            );
            heading_heights.push((expected_level, node.rect[3]));
        }
        for pair in heading_heights.windows(2) {
            assert!(
                pair[0].1 > pair[1].1,
                "heading h{} height ({}) must exceed h{} height ({}) (dark={dark}): {heading_heights:?}",
                pair[0].0,
                pair[0].1,
                pair[1].0,
                pair[1].1
            );
        }

        let mut user_rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    markdown::with_prose_accent(markdown::ProseAccent::User, || {
                        markdown::prose::<()>(
                            &format!("{HEADINGS_MD}\n\nPlain **Lead**"),
                            false,
                            false,
                            true,
                            None,
                            |_, _, _| {},
                            |_, _, _, _| {},
                            |_| None,
                            |_, _| false,
                            |body, _| body,
                            |body, _| body,
                        )
                    })
                    .w(480.0)
                })
            },
            (520.0, 480.0),
            Env::new(dark, 1.0),
        );
        user_rt.frame(0.0);
        let user_els = user_rt.elements();
        for heading in ["H1", "H2", "H3", "H4", "H5", "H6"] {
            let node = user_els
                .iter()
                .find(|n| n.role == "heading" && n.text.as_deref() == Some(heading))
                .unwrap_or_else(|| panic!("missing user heading '{heading}'"));
            assert_eq!(
                node.text_color,
                Some(user_ink),
                "user heading '{heading}' must use message-user-border"
            );
        }

        let mut reader_rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let is_dark = layout::dark();
                    document_reader::markdown::<()>(
                        is_dark,
                        &format!("{HEADINGS_MD}\n\n> Reader quote\n\n```rust\nlet x = 1;\n```"),
                        "Diagram",
                        "Details",
                        document_reader::DetailsState::default(),
                        |_, _, _| {},
                        |_, _| false,
                        move |_, code| {
                            document_reader::code_header(
                                is_dark,
                                code.language.unwrap_or(""),
                                el().size(16.0, 16.0),
                                el().size(16.0, 16.0),
                            )
                        },
                        |_| None,
                    )
                    .w(480.0)
                })
            },
            (520.0, 640.0),
            Env::new(dark, 1.0),
        );
        reader_rt.frame(0.0);
        let reader_els = reader_rt.elements();
        assert!(
            reader_els.iter().any(|n| n.fill == quote_fill),
            "document_reader blockquote must paint surface-muted fill"
        );
        let inset_fill = t.color("surface-inset");
        assert!(
            reader_els.iter().any(|n| n.fill == inset_fill),
            "document_reader code block must paint surface-inset fill"
        );
        for heading in ["H1", "H2", "H3", "H4", "H5", "H6"] {
            let node = reader_els
                .iter()
                .find(|n| n.role == "heading" && n.text.as_deref() == Some(heading))
                .unwrap_or_else(|| panic!("missing document_reader heading '{heading}'"));
            assert_eq!(
                node.text_color,
                Some(primary_ink),
                "document_reader heading '{heading}' must use text-primary"
            );
        }
    }
}

#[test]
fn session_status_badge_and_sidebar_row_match_solid_tokens() {
    for dark in [false, true] {
        let t = tokens(dark);
        let expected = [
            (
                attachment::SessionStatusTone::Working,
                "Working",
                "session-status-working-bg",
                "session-status-working-fg",
            ),
            (
                attachment::SessionStatusTone::Permission,
                "Needs Permission",
                "session-status-permission-bg",
                "session-status-permission-fg",
            ),
            (
                attachment::SessionStatusTone::Retrying,
                "Retrying",
                "status-error-bg",
                "status-error",
            ),
            (
                attachment::SessionStatusTone::Compacting,
                "Compacting",
                "session-status-compacting-bg",
                "session-status-compacting-fg",
            ),
            (
                attachment::SessionStatusTone::Idle,
                "Idle",
                "session-status-idle-bg",
                "session-status-idle-fg",
            ),
            (
                attachment::SessionStatusTone::Neutral,
                "Custom",
                "badge-neutral-bg",
                "badge-neutral-text",
            ),
        ];

        for (tone, label, bg_token, fg_token) in expected {
            let mut rt = Runtime::new(
                (tone, label),
                |&(tone, label), cx| {
                    layout::render(cx, |_| {
                        attachment::session_status_badge(tone, label).key("status-badge")
                    })
                },
                (300.0, 80.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let badge = elements
                .iter()
                .find(|n| n.key.as_deref() == Some("status-badge"))
                .expect("status badge node");
            assert_eq!(badge.fill, t.color(bg_token), "badge fill for {label}");
            assert!(
                badge.rect[3] >= 22.0,
                "badge min height >= 22px for {label}, got {}",
                badge.rect[3]
            );
            let badge_prefix = format!("{}/", badge.path);
            assert!(
                elements.iter().any(|n| {
                    n.path.starts_with(&badge_prefix)
                        && n.fill == t.color(fg_token)
                        && (n.rect[2] - 8.0).abs() < 0.01
                        && (n.rect[3] - 8.0).abs() < 0.01
                }),
                "badge must render 8x8 status dot in {fg_token} for {label}"
            );
            let a11y: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
            assert!(
                a11y.iter().any(|item| {
                    (item["o"] == "status" || item["k"] == "status") && item["t"] == label
                }),
                "badge must preserve original accessible status name '{label}': {a11y:?}"
            );
        }

        // Verify sidebar::session_row infers tone across locales (e.g. French "En cours")
        // and falls back to Neutral for unrecognized status labels.
        let fr_working = catalogue::message("fr", "sessionList.status.working").unwrap();
        for (label, expected_bg) in [
            (fr_working, "session-status-working-bg"),
            ("Unrecognized status", "badge-neutral-bg"),
        ] {
            let mut row_rt = Runtime::new(
                label,
                |&label, cx| {
                    layout::render(cx, |_| {
                        shell::notices::sidebar::session_row_with_tone::<&str>(
                            "row-1",
                            "Session",
                            true,
                            false,
                            false,
                            true,
                            false,
                            false,
                            Some((
                                shell::notices::sidebar::infer_status_tone(label),
                                label,
                                "row-1-status".into(),
                            )),
                            Vec::new(),
                            None,
                            |_, _| {},
                        )
                        .w(260.0)
                    })
                },
                (300.0, 80.0),
                Env::new(dark, 1.0),
            );
            row_rt.frame(0.0);
            let row_badge = row_rt
                .elements()
                .into_iter()
                .find(|n| n.key.as_deref() == Some("row-1-status"))
                .expect("sidebar row status badge");
            assert_eq!(
                row_badge.fill,
                t.color(expected_bg),
                "sidebar row status fill for '{label}'"
            );
        }
    }
}

#[test]
fn colors_elevations_and_settings_nav_match_solid() {
    for dark in [false, true] {
        let t = tokens(dark);
        let k = kit(dark);

        assert!(
            !t.shadows("scroll-elevation-shadow").is_empty(),
            "scroll-elevation-shadow must resolve to at least one shadow"
        );
        assert!(
            !k.elevation.overlay.is_empty(),
            "kit elevation.overlay must resolve panel-shadow-strong"
        );

        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let t = tokens(layout::dark());
                    col()
                        .w(600.0)
                        .h(500.0)
                        .gap(t.space(Space::Sm).px())
                        .child(
                            tabs::bar_action_button::<()>(
                                &shell::icons::SETTINGS,
                                "Active toggle",
                                "Active toggle",
                                false,
                                true,
                                |_, _| {},
                            )
                            .key("active-toggle"),
                        )
                        .child(shell::toggle::<()>(
                            &shell::icons::SETTINGS,
                            "Panel toggle",
                            "shell-open-toggle",
                            false,
                            false,
                            true,
                            |_, _| {},
                        ))
                        .child(transcript::scroll_button::<()>(
                            "scroll-up",
                            "Scroll up",
                            true,
                            false,
                            |_, _| {},
                        ))
                        .child(settings::nav::<()>(
                            "Preferences",
                            "Sections",
                            [
                                ("general", "General", true),
                                ("palettes", "Palettes", false),
                            ],
                            |_, _| {},
                        ))
                })
            },
            (600.0, 500.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let active_bg = t.color("icon-toggle-active-bg");
        let mut now = 0.0;
        for key in ["active-toggle", "shell-open-toggle"] {
            let toggle = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(
                toggle.fill, active_bg,
                "{key} must use icon-toggle-active-bg at rest"
            );
            let toggle_rect = toggle.rect;
            let rest_alpha = rt
                .instances
                .iter()
                .find(|inst| {
                    inst.params[1] == KIND_RECT
                        && (0..4).all(|i| (inst.rect[i] - toggle_rect[i]).abs() <= 1.0)
                })
                .unwrap_or_else(|| panic!("{key} painted rest rect"))
                .fill[3];
            let (tx, ty) = rt.find(key).unwrap_or_else(|| panic!("{key} center"));
            rt.pointer_move(tx, ty);
            now += 1.0;
            rt.frame(now);
            let hover_alpha = rt
                .instances
                .iter()
                .find(|inst| {
                    inst.params[1] == KIND_RECT
                        && (0..4).all(|i| (inst.rect[i] - toggle_rect[i]).abs() <= 1.0)
                })
                .unwrap_or_else(|| panic!("{key} painted hover rect"))
                .fill[3];
            assert!(
                hover_alpha > rest_alpha + 0.08 && (hover_alpha - 0.56).abs() < 0.02,
                "{key} hover must intensify from ~0.44 to 0.56 (rest={rest_alpha}, hover={hover_alpha})"
            );
        }
        assert!(
            rt.instances
                .iter()
                .any(|inst| inst.params[1] == KIND_SHADOW),
            "scroll_button must emit scroll-elevation-shadow instances"
        );

        let nav_row = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("general"))
            .expect("settings nav row");
        assert!(
            (nav_row.rect[3] - 38.0).abs() < 0.01,
            "settings nav row height must be 38px (PR10), got {}",
            nav_row.rect[3]
        );
        assert!(
            elements.iter().any(|n| {
                n.fill == t.color("surface-control")
                    && (n.rect[2] - 24.0).abs() < 0.01
                    && (n.rect[3] - 24.0).abs() < 0.01
            }),
            "settings nav gear container must be 24x24"
        );

        let mut dialog_rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    settings::modal_dialog::<()>(
                        "test-modal",
                        "Modal",
                        el().size(24.0, 24.0),
                        col()
                            .child(transcript::message_card(
                                "user-card".into(),
                                true,
                                transcript::message_header(true, "You", None, Vec::new(), false),
                            ))
                            .child(transcript::message_card(
                                "assistant-card".into(),
                                false,
                                transcript::message_header(
                                    false,
                                    "Assistant",
                                    None,
                                    Vec::new(),
                                    false,
                                ),
                            )),
                        None,
                        |_, _| {},
                    )
                })
            },
            (600.0, 500.0),
            Env::new(dark, 1.0),
        );
        dialog_rt.frame(0.0);
        let dialog_elements = dialog_rt.elements();
        let user_card = dialog_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("user-card"))
            .expect("user message card");
        let assistant_card = dialog_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("assistant-card"))
            .expect("assistant message card");
        assert!(
            assistant_card.rect[3] < user_card.rect[3],
            "assistant card vertical padding (9.6px) should be tighter than user card (12px): assistant={}, user={}",
            assistant_card.rect[3],
            user_card.rect[3]
        );
        assert!(
            dialog_elements
                .iter()
                .any(|n| n.key.as_deref() == Some("test-modal")),
            "modal dialog must render"
        );
        assert!(
            dialog_rt
                .instances
                .iter()
                .any(|inst| inst.params[1] == KIND_SHADOW),
            "modal dialog must emit elevation.overlay shadow instances"
        );
    }
}

#[test]
fn dropdown_pickers_share_bordered_field_chrome() {
    for dark in [false, true] {
        let t = tokens(dark);
        let control_bg = t.color("surface-control");
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let raw_select = settings::build_picker(
                        Select::new("raw-select", &["One", "Two"])
                            .label("Raw")
                            .current(Some("One")),
                        &mut layers,
                    );
                    let preset = settings::build_picker(
                        settings::transcript_preset_picker(
                            "filters-preset",
                            "Preset",
                            &["Default", "Compact"],
                        )
                        .current(Some("Default")),
                        &mut layers,
                    );
                    let scope = timeline::search::build_scope(
                        timeline::search::scope_picker(
                            "history-search-scope",
                            &["Session", "Workspace"],
                            "Scope".into(),
                        )
                        .current(Some("Session")),
                        &mut layers,
                    );
                    let wt_labels = vec!["main".to_owned(), "feat".to_owned()];
                    let worktree = git_panel::session_worktree_picker::<()>(
                        &wt_labels,
                        Some("main"),
                        "Worktree",
                        "Unavailable",
                        false,
                        false,
                        |_| {},
                        |_| {},
                        |_, _, _| {},
                        &mut layers,
                    );
                    col()
                        .w(400.0)
                        .h(300.0)
                        .gap(8.0)
                        .child(raw_select)
                        .child(preset)
                        .child(scope)
                        .child(worktree)
                        .children(layers)
                })
            },
            (400.0, 300.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        for trigger_key in [
            "raw-select-trigger",
            "filters-preset-trigger",
            "history-search-scope-trigger",
            "session-worktree-trigger",
        ] {
            let trigger = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(trigger_key))
                .unwrap_or_else(|| panic!("missing picker trigger {trigger_key}"));
            assert_eq!(
                trigger.fill, control_bg,
                "{trigger_key} must use surface-control fill"
            );
            assert!(
                (trigger.rect[3] - 28.0).abs() < 0.01,
                "{trigger_key} must use 28px Field control height (not 24px Inline), got {}",
                trigger.rect[3]
            );
            // Verify exactly one 1px KIND_INSET border-base shadow is painted and no duplicate outer border exists.
            let inset_borders = rt
                .instances
                .iter()
                .filter(|inst| {
                    inst.params[1] == KIND_INSET
                        && (inst.params[0] - 1.0).abs() < 0.01
                        && inst.fill[3] > 0.0
                        && (0..4).all(|i| (inst.rect[i] - trigger.rect[i]).abs() <= 1.0)
                })
                .count();
            assert_eq!(
                inset_borders, 1,
                "{trigger_key} must paint exactly one 1px KIND_INSET border-base ring"
            );
            let outer_bordered = rt.instances.iter().any(|inst| {
                inst.params[1] == KIND_RECT
                    && inst.params[0] > 0.0
                    && inst.border[3] > 0.0
                    && (0..4).all(|i| (inst.rect[i] - trigger.rect[i]).abs() <= 1.0)
            });
            assert!(
                !outer_bordered,
                "{trigger_key} must not combine KIND_INSET with a second outer border"
            );
        }
    }
}
