use crate::{
    Space, TextRole, attachment, catalogue, composer, document_reader, git_panel, info_trigger,
    kit, layout, live_voice, markdown, missions, settings, shell, status_panel, tabs, timeline,
    tokens, transcript, web_preview,
};
use rune::{
    Color, Env, Family, Runtime, col, el,
    render::{KIND_INSET, KIND_RECT, KIND_SHADOW},
};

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
        assert!(
            debug.contains(&format!("accent: {:?}", t.color("accent-primary")))
                && debug.contains(&format!("link_hover: Some({:?})", t.color("accent-hover"))),
            "markdown links must use accent-primary and accent-hover directly: {debug}"
        );
        let assistant_debug = format!("{:?}", markdown::prose_style(&k, dark, true));
        assert!(
            assistant_debug.contains("paragraph_margin: [0.0, 0.0]"),
            "assistant thread prose must have zero paragraph margin: {assistant_debug}"
        );
        assert!(
            assistant_debug.contains("list_indent: 24.0")
                && assistant_debug.contains("list_gap: 4.0"),
            "assistant thread prose list indent must match Solid 1.5rem (24px): {assistant_debug}"
        );
        assert!(
            assistant_debug.contains("table_outline: None")
                && assistant_debug.contains("table_frame: None"),
            "thread prose must clear rounded table frame/outline for square corners: {assistant_debug}"
        );
        assert!(
            debug.contains("table_frame: Some("),
            "document preview codenomad_markdown_style must preserve table_frame: {debug}"
        );
        let user_debug = markdown::with_prose_accent(markdown::ProseAccent::User, || {
            format!("{:?}", markdown::prose_style(&k, dark, true))
        });
        assert!(
            user_debug.contains("paragraph_margin: [0.0, 0.0]"),
            "user thread prose must have zero paragraph margin: {user_debug}"
        );
        assert!(
            user_debug.contains("list_indent: 24.0") && user_debug.contains("list_gap: 4.0"),
            "user thread prose list indent must match Solid 1.5rem (24px): {user_debug}"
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
            "document preview codenomad_markdown_style must keep [0, 16]: {debug}"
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
            "list indent/gap must match Solid outside markers (36, 4): {debug}"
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
            "markdown body font must match Solid optical measure (~13.35px / 20px Sans w400): {debug}"
        );
        assert!(
            debug.contains(
                "code_block: TextStyle { size: 12.0, weight: 400.0, family: Mono, line_height: 19.0"
            ),
            "markdown code block font must be 12px / 19px Mono w400: {debug}"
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
                        None,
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
        let primary_ink = t.color("text-primary");
        for key in ["active-toggle", "shell-open-toggle"] {
            let toggle = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(
                toggle.fill, active_bg,
                "{key} must use icon-toggle-active-bg at rest"
            );
            if key == "shell-open-toggle" {
                assert!(
                    elements.iter().any(|n| {
                        n.rect[0] >= toggle.rect[0] - 0.5
                            && n.rect[1] >= toggle.rect[1] - 0.5
                            && n.rect[0] + n.rect[2] <= toggle.rect[0] + toggle.rect[2] + 0.5
                            && n.rect[1] + n.rect[3] <= toggle.rect[1] + toggle.rect[3] + 0.5
                            && n.text_color == Some(primary_ink)
                    }),
                    "{key} active icon must use text-primary"
                );
            }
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
            "settings nav row height must be 38px, got {}",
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
                        crate::select::Select::new("raw-select", &["One", "Two"])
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

#[test]
fn chrome_controls_and_geometry_match_solid() {
    for dark in [false, true] {
        let t = tokens(dark);
        let k = kit(dark);
        let active_bg = t.color("icon-toggle-active-bg");
        let mut clicks = 0usize;

        let mut rt = Runtime::new(
            0usize,
            |_, cx| {
                layout::render(cx, |_| {
                    let header_with_title = shell::header_two_row(
                        false,
                        false,
                        false,
                        [
                            shell::command_palette::trigger::<usize>(
                                "Command palette",
                                "Command palette".into(),
                                true,
                                false,
                                |count, _| *count += 1,
                            ),
                            missions::toolbar_icon_button::<usize>(
                                &missions::EYE,
                                "Overview",
                                missions::ActionTone::Neutral,
                                false,
                                false,
                                Some(true),
                                |count, _| *count += 1,
                            )
                            .checked(true)
                            .key("missions-eye-active"),
                            missions::toolbar_icon_button::<usize>(
                                &missions::EYE,
                                "Disabled overview",
                                missions::ActionTone::Neutral,
                                true,
                                false,
                                Some(true),
                                |count, _| *count += 1,
                            )
                            .checked(false)
                            .key("missions-eye-disabled"),
                        ],
                        Some(
                            shell::header_active_title("Long session title")
                                .role("heading")
                                .key("two-row-title"),
                        ),
                    )
                    .key("two-row-header");
                    let header_touch = shell::header_two_row(
                        false,
                        false,
                        true,
                        [shell::command_palette::trigger::<usize>(
                            "Touch palette",
                            "Touch palette".into(),
                            false,
                            true,
                            |count, _| *count += 1,
                        )
                        .key("touch-header-trigger")],
                        Some(
                            shell::header_active_title("Touch session title")
                                .role("heading")
                                .key("touch-row-title"),
                        ),
                    )
                    .key("touch-header");
                    let header_plain = shell::header_two_row(
                        false,
                        false,
                        false,
                        [shell::command_palette::trigger::<usize>(
                            "Command palette",
                            "Command palette".into(),
                            false,
                            false,
                            |_, _| {},
                        )
                        .key("plain-header-trigger")],
                        None,
                    )
                    .key("plain-header");
                    let info = info_trigger::structured_tip::<usize>(
                        "Tokens",
                        &[("Tokens", "Token counts")],
                        false,
                        |_| {},
                    )
                    .key("status-info-btn");
                    let info_open = info_trigger::structured_tip::<usize>(
                        "Usage",
                        &[("Usage", "Usage details")],
                        true,
                        |_| {},
                    )
                    .key("status-info-open");
                    let row = shell::notices::sidebar::session_row::<usize>(
                        "desktop-session-row",
                        "Session",
                        false,
                        false,
                        false,
                        false,
                        false,
                        false,
                        shell::notices::sidebar::SessionRowSlots::default(),
                        |_, _| {},
                    );
                    let customize_host = col().key("customize-host").w(360.0).h(140.0).child(
                        status_panel::right_panel_header(
                            false,
                            false,
                            false,
                            status_panel::customize_trigger::<usize>(
                                "Customize",
                                true,
                                false,
                                |count, _| *count += 1,
                            ),
                            el().size(60.0, 36.0),
                        ),
                    );
                    let unified_toggles = rune::row()
                        .key("unified-toggles")
                        .child(
                            tabs::bar_action_button_compact::<usize>(
                                &missions::EYE,
                                "Notifications",
                                "Notifications",
                                false,
                                true,
                                |_, _| {},
                            )
                            .key("tab-bar-toggle-active"),
                        )
                        .child(web_preview::comment_button::<usize>(
                            "Comment",
                            true,
                            false,
                            |_, _| {},
                        ))
                        .child(
                            web_preview::comment_button::<usize>(
                                "Comment disabled",
                                true,
                                true,
                                |_, _| {},
                            )
                            .key("web-preview-comment-disabled"),
                        )
                        .child(
                            transcript::icon_toggle::<usize>(
                                &missions::EYE,
                                "Wrap",
                                true,
                                false,
                                |_, _| {},
                            )
                            .key("transcript-toggle-active"),
                        )
                        .child(
                            document_reader::eye::<usize>(
                                layout::dark(),
                                "Preview",
                                false,
                                true,
                                |_, _| {},
                            )
                            .key("doc-reader-eye-active"),
                        )
                        .child(
                            git_panel::header_icon_button::<usize>(
                                &missions::EYE,
                                "Whitespace",
                                false,
                                Some(true),
                                |_, _| {},
                            )
                            .key("git-header-toggle-active"),
                        )
                        .child(
                            git_panel::icon_button::<usize>(
                                &missions::EYE,
                                "Filter",
                                false,
                                Some(true),
                                |_, _| {},
                            )
                            .key("git-controls-toggle-active"),
                        )
                        .child(live_voice::conversation_button::<usize>(
                            "Voice",
                            "Voice".into(),
                            true,
                            false,
                            |_, _| {},
                        ))
                        .child(
                            live_voice::conversation_button::<usize>(
                                "Voice disabled",
                                "Voice disabled".into(),
                                true,
                                true,
                                |_, _| {},
                            )
                            .key("composer-conversation-disabled"),
                        );
                    col()
                        .w(360.0)
                        .h(560.0)
                        .child(header_with_title)
                        .child(header_touch)
                        .child(header_plain)
                        .child(info)
                        .child(info_open)
                        .child(row)
                        .child(customize_host)
                        .child(unified_toggles)
                })
            },
            (360.0, 560.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        // Active toggles share .icon-toggle fill (~44%), hover (~56%), text-primary icon and no extra border on borderless triggers.
        let mut now = 0.0;
        let primary_ink = t.color("text-primary");
        for (key, expect_borderless) in [
            (shell::command_palette::TRIGGER, true),
            ("missions-eye-active", true),
            ("right-panel-customize-toggle", true),
            ("tab-bar-toggle-active", true),
            ("web-preview-comment", false),
            ("transcript-toggle-active", true),
            ("doc-reader-eye-active", true),
            ("git-header-toggle-active", false),
            ("git-controls-toggle-active", false),
            ("composer-conversation", true),
        ] {
            let btn = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(
                btn.fill, active_bg,
                "{key} must use icon-toggle-active-bg at rest"
            );
            let has_primary_glyph = elements.iter().any(|n| {
                n.rect[0] >= btn.rect[0] - 0.5
                    && n.rect[1] >= btn.rect[1] - 0.5
                    && n.rect[0] + n.rect[2] <= btn.rect[0] + btn.rect[2] + 0.5
                    && n.rect[1] + n.rect[3] <= btn.rect[1] + btn.rect[3] + 0.5
                    && n.text_color == Some(primary_ink)
            });
            assert!(
                has_primary_glyph,
                "{key} active toggle icon must use text-primary"
            );
            let rect = btn.rect;
            let rest_inst = rt
                .instances
                .iter()
                .find(|inst| {
                    inst.params[1] == KIND_RECT
                        && (0..4).all(|i| (inst.rect[i] - rect[i]).abs() <= 1.0)
                })
                .unwrap_or_else(|| panic!("{key} painted rest rect"));
            let rest_alpha = rest_inst.fill[3];
            if expect_borderless {
                assert_eq!(
                    rest_inst.border[3], 0.0,
                    "{key} must not draw a border when active"
                );
            }
            let (tx, ty) = rt.find(key).unwrap_or_else(|| panic!("{key} center"));
            rt.pointer_move(tx, ty);
            now += 1.0;
            rt.frame(now);
            let hover_alpha = rt
                .instances
                .iter()
                .find(|inst| {
                    inst.params[1] == KIND_RECT
                        && (0..4).all(|i| (inst.rect[i] - rect[i]).abs() <= 1.0)
                })
                .unwrap_or_else(|| panic!("{key} painted hover rect"))
                .fill[3];
            assert!(
                hover_alpha > rest_alpha + 0.08 && (hover_alpha - 0.56).abs() < 0.02,
                "{key} hover must intensify from ~0.44 to 0.56 (rest={rest_alpha}, hover={hover_alpha})"
            );
        }

        // Disabled toggles must not paint the active tint.
        for key in [
            "missions-eye-disabled",
            "web-preview-comment-disabled",
            "composer-conversation-disabled",
        ] {
            let disabled_btn = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing disabled toggle {key}"));
            assert_ne!(
                disabled_btn.fill, active_bg,
                "disabled toggle {key} must be excluded from active tint"
            );
        }

        // Two-row header keeps buttons centered at 27 px and pins title in lower 23 px band.
        let two_row_hdr = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("two-row-header"))
            .expect("two-row header");
        let plain_hdr = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("plain-header"))
            .expect("plain header");
        let two_row_btn = elements
            .iter()
            .find(|n| n.key.as_deref() == Some(shell::command_palette::TRIGGER))
            .expect("two-row action button");
        let plain_btn = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("plain-header-trigger"))
            .expect("plain action button");
        let two_row_title = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("two-row-title"))
            .expect("two-row title");
        let two_row_cy = (two_row_btn.rect[1] + two_row_btn.rect[3] * 0.5) - two_row_hdr.rect[1];
        let plain_cy = (plain_btn.rect[1] + plain_btn.rect[3] * 0.5) - plain_hdr.rect[1];
        assert!(
            (two_row_cy - 27.0).abs() <= 0.5 && (two_row_cy - plain_cy).abs() <= 0.5,
            "two-row header action center must stay at 27px (two_row={two_row_cy}, plain={plain_cy})"
        );
        let title_top = two_row_title.rect[1] - two_row_hdr.rect[1];
        let title_bottom = title_top + two_row_title.rect[3];
        assert!(
            title_top >= 37.0 && title_bottom <= 60.5,
            "two-row title must sit in lower 37..60px band, got {title_top}..{title_bottom}"
        );
        // Title heading stays visible in both Web a11y mirror and Desktop AccessKit (never inert).
        let web_a11y: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        assert!(
            web_a11y.iter().any(|item| {
                item["i"] == "two-row-title"
                    && item["k"] == "heading"
                    && item.get("dis") != Some(&serde_json::Value::Bool(true))
            }),
            "two-row title must remain exposed and enabled in web a11y mirror: {}",
            rt.a11y_json()
        );
        assert!(
            web_a11y.iter().any(|item| {
                item["p"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("/missions-eye-active"))
                    && item["pr"] == "true"
            }),
            "Missions overview toggle must expose aria-pressed=\"true\" in web a11y mirror: {}",
            rt.a11y_json()
        );
        assert!(
            web_a11y.iter().any(|item| {
                item["p"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("/missions-eye-disabled"))
                    && item["pr"] == "false"
                    && item["dis"] == true
            }),
            "Disabled Missions overview toggle must expose aria-pressed=\"false\" and disabled in web a11y mirror: {}",
            rt.a11y_json()
        );
        fn find_accesskit<'a>(
            tree: &'a serde_json::Value,
            key: &str,
        ) -> Option<&'a serde_json::Value> {
            if tree["key"] == key {
                return Some(tree);
            }
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_accesskit(child, key))
        }
        fn has_accesskit_state(node: &serde_json::Value, state: &str) -> bool {
            node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == state))
        }
        let accesskit = rt.accessibility_json();
        let ak_title = find_accesskit(&accesskit, "two-row-title")
            .expect("two-row-title must be present in Desktop AccessKit tree");
        assert_eq!(ak_title["role"], "heading", "{ak_title}");
        assert!(
            !has_accesskit_state(ak_title, "disabled"),
            "two-row-title must not be disabled in Desktop AccessKit: {ak_title}"
        );
        let ak_eye_active = find_accesskit(&accesskit, "missions-eye-active")
            .expect("missions-eye-active in Desktop AccessKit");
        assert!(
            has_accesskit_state(ak_eye_active, "checked"),
            "active Missions overview toggle must expose checked/pressed state in Desktop AccessKit: {ak_eye_active}"
        );
        let ak_eye_disabled = find_accesskit(&accesskit, "missions-eye-disabled")
            .expect("missions-eye-disabled in Desktop AccessKit");
        assert!(
            has_accesskit_state(ak_eye_disabled, "disabled")
                && !has_accesskit_state(ak_eye_disabled, "checked"),
            "disabled Missions overview toggle must expose disabled and unchecked in Desktop AccessKit: {ak_eye_disabled}"
        );
        // Clicking the bottom edge of both desktop and touch top-row buttons activates them.
        for key in [shell::command_palette::TRIGGER, "touch-header-trigger"] {
            let btn = elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            let click_x = btn.rect[0] + btn.rect[2] * 0.5;
            let click_y = btn.rect[1] + btn.rect[3] - 1.5;
            rt.pointer_down(click_x, click_y);
            rt.pointer_up(click_x, click_y);
            now += 0.05;
            rt.frame(now);
            clicks += 1;
            assert_eq!(
                rt.state, clicks,
                "pinned title row must not steal clicks from the bottom edge of {key}"
            );
        }

        // Status info icon uses the shared Action icon-button template with a 12 px anchored glyph.
        rt.pointer_move(0.0, 0.0);
        now += 1.0;
        rt.frame(now);
        let info_rest = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("status-hint-Tokens"))
            .expect("status info icon at rest");
        assert!(
            (info_rest.rect[2] - 12.0).abs() <= 0.5 && (info_rest.rect[3] - 12.0).abs() <= 0.5,
            "status info icon must be 12x12, got {:?}",
            info_rest.rect
        );
        assert_eq!(
            info_rest.text_color,
            Some(k.c.icon_muted),
            "status info icon at rest must use icon_muted"
        );
        let (ix, iy) = rt.find("status-info-btn").expect("status info button");
        rt.pointer_move(ix, iy);
        now += 1.0;
        rt.frame(now);
        let info_hover = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("status-hint-Tokens"))
            .expect("status info icon on hover");
        let hover_color = info_hover.text_color.expect("status info icon hover color");
        assert!(
            (hover_color.r - k.c.icon_base.r).abs() <= 1e-3
                && (hover_color.g - k.c.icon_base.g).abs() <= 1e-3
                && (hover_color.b - k.c.icon_base.b).abs() <= 1e-3
                && (hover_color.a - k.c.icon_base.a).abs() <= 1e-3,
            "status info icon on hover must use icon_base (got {hover_color:?}, expected {:?})",
            k.c.icon_base
        );
        rt.pointer_move(0.0, 0.0);
        now += 1.0;
        rt.frame(now);
        let open_elements = rt.elements();
        let info_open_btn = open_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("status-info-open"))
            .expect("open status info button");
        assert_ne!(
            info_open_btn.fill, active_bg,
            "an open status info button keeps the Action look, never the toggle fill"
        );
        let info_open_rest = open_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("status-hint-Usage"))
            .expect("open status info icon");
        assert_eq!(
            info_open_rest.text_color,
            Some(k.c.icon_muted),
            "open status info icon must stay icon_muted at rest"
        );

        // Right-panel customize trigger sits on the 27 px action line, clearing the 44 px popover.
        let mut pop_rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .key("customize-host")
                        .w(360.0)
                        .h(140.0)
                        .child(status_panel::right_panel_header(
                            false,
                            false,
                            false,
                            status_panel::customize_trigger::<()>(
                                "Customize",
                                true,
                                false,
                                |_, _| {},
                            ),
                            el().size(60.0, 36.0),
                        ))
                        .child(status_panel::customization_popover::<()>(
                            "Customize right panel",
                            320.0,
                            false,
                            false,
                            Vec::new(),
                            "Reset",
                            |_, _| {},
                            |_, _| {},
                            None,
                        ))
                })
            },
            (360.0, 140.0),
            Env::new(dark, 1.0),
        );
        pop_rt.frame(0.0);
        let pop_elements = pop_rt.elements();
        let customize_host = pop_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("customize-host"))
            .expect("customize host");
        let customize_btn = pop_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("right-panel-customize-toggle"))
            .expect("customize trigger");
        let customize = pop_elements
            .iter()
            .find(|n| n.key.as_deref() == Some("right-panel-customization-popover"))
            .expect("customization popover");
        let customize_btn_cy =
            (customize_btn.rect[1] + customize_btn.rect[3] * 0.5) - customize_host.rect[1];
        let customize_btn_bottom =
            (customize_btn.rect[1] + customize_btn.rect[3]) - customize_host.rect[1];
        let customize_top = customize.rect[1] - customize_host.rect[1];
        assert!(
            (customize_btn_cy - 27.0).abs() <= 0.5,
            "right-panel customize trigger must center on the 27px action line, got {customize_btn_cy}"
        );
        assert!(
            (customize_top - 44.0).abs() <= 0.5 && customize_top >= customize_btn_bottom + 2.0,
            "customization popover must pin at 44px below header action line without crowding trigger (top={customize_top}, btn_bottom={customize_btn_bottom})"
        );

        // Desktop session row uses 36 px min-height matching Solid .session-item-base.
        let session_btn = elements
            .iter()
            .find(|n| n.key.as_deref() == Some("desktop-session-row"))
            .expect("desktop session row");
        assert!(
            (session_btn.rect[3] - 36.0).abs() <= 0.5,
            "desktop session row must be 36px tall, got {}",
            session_btn.rect[3]
        );
    }
}

#[test]
fn anchored_popover_gaps_match_solid() {
    for dark in [false, true] {
        let mut rt = Runtime::new(
            layout::DrawnRect::new([0.0; 4]),
            |_viewport_rect, cx| {
                layout::render(cx, |_| {
                    let mut overlays = Vec::new();
                    composer::model_picker::thinking_picker_popover::<layout::DrawnRect>(
                        "anchor-attached",
                        "Thinking",
                        |_, _, _| false,
                        |_, _| {},
                        el().size(120.0, 32.0),
                        None,
                        &mut overlays,
                    );
                    overlays.push(crate::action_menu::surface::<layout::DrawnRect>(
                        "session-header-actions-popover".into(),
                        "More",
                        "anchor-gap4",
                        crate::action_menu::SurfaceOptions {
                            bounds: Some("popover-bounds"),
                            min_width: Some(crate::action_menu::HEADER_MIN_WIDTH),
                            ..Default::default()
                        },
                        vec![el().size(120.0, 28.0)],
                        |_, _| {},
                    ));
                    overlays.push(shell::transcript_filters::popup::<layout::DrawnRect>(
                        "anchor-gap6",
                        Some("popover-bounds"),
                        "Message content",
                        "Filter message types",
                        el().size(120.0, 24.0),
                        el().size(120.0, 48.0),
                        240.0,
                        500.0,
                        |_, _| {},
                    ));
                    col()
                        .key("popover-bounds")
                        .w(600.0)
                        .h(500.0)
                        .child(
                            el().size(28.0, 28.0)
                                .pin(Some(40.0), Some(180.0), None, None)
                                .key("anchor-attached"),
                        )
                        .child(
                            el().size(28.0, 28.0)
                                .pin(Some(260.0), Some(40.0), None, None)
                                .key("anchor-gap4"),
                        )
                        .child(
                            el().size(28.0, 28.0)
                                .pin(Some(480.0), Some(40.0), None, None)
                                .key("anchor-gap6"),
                        )
                        .children(overlays)
                })
            },
            (600.0, 500.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let rect = |key: &str| {
            elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };

        // Flush selector (0 px gap above trigger).
        let attached_anchor = rect("anchor-attached");
        let attached_popup = rect("composer-thinking-menu");
        let attached_gap = attached_anchor[1] - (attached_popup[1] + attached_popup[3]);
        assert!(
            attached_gap.abs() <= 0.5,
            "flush selector popover must attach with 0px gap (dark={dark}), got {attached_gap}"
        );

        // Overflow menu (4 px gap below trigger).
        let gap4_anchor = rect("anchor-gap4");
        let gap4_popup = rect("session-header-actions-popover");
        let gap4 = gap4_popup[1] - (gap4_anchor[1] + gap4_anchor[3]);
        assert!(
            (gap4 - 4.0).abs() <= 0.5,
            "overflow menu popover must use 4px gap (dark={dark}), got {gap4}"
        );

        // Transcript filters panel popover (6 px gap below trigger).
        let gap6_anchor = rect("anchor-gap6");
        let gap6_popup = rect("transcript-filters");
        let gap6 = gap6_popup[1] - (gap6_anchor[1] + gap6_anchor[3]);
        assert!(
            (gap6 - 6.0).abs() <= 0.5,
            "transcript filters popover must use 6px gap (dark={dark}), got {gap6}"
        );
    }
}
