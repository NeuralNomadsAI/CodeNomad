use crate::{
    Space,
    card::{Card, CardBorder, CardPadding},
    icons, info_trigger, layout, missions, provider_usage,
    section_header::{HeaderScale, SectionHeader},
    settings,
    shell::notices::sidebar::{
        SessionBadgeKind, SessionRowSlots, session_row, session_status_pill,
    },
    status_panel, tokens, web_preview,
    window_control::CloseKind,
    window_frame::{HeaderSurface, UtilityHeader, WindowElevation, WindowFrame, centered_backdrop},
};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, col, text};

#[test]
fn cards_preserve_surface_roles_square_corners_and_borders_in_both_themes() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .child(
                    Card::canvas()
                        .key("card-canvas")
                        .role("region")
                        .label("Canvas card")
                        .child(text("Reading content"))
                        .build(),
                )
                .child(
                    Card::inset()
                        .key("card-inset")
                        .role("region")
                        .label("Inset card")
                        .pad_style(CardPadding::Regular)
                        .child(text("Status output"))
                        .build(),
                )
                .child(
                    Card::code()
                        .key("card-code")
                        .frame_border(CardBorder::Strong)
                        .child(text("fn main() {}"))
                        .build(),
                )
                .child(
                    Card::secondary()
                        .key("card-secondary")
                        .frame_border(CardBorder::Subtle)
                        .pad_style(CardPadding::Panel)
                        .child(text("Secondary card"))
                        .build(),
                )
                .child(
                    Card::overlay()
                        .key("card-overlay")
                        .child(text("Overlay card"))
                        .build(),
                )
                .child(
                    Card::section()
                        .key("card-section")
                        .child(text("Settings section"))
                        .build(),
                )
        })
    }

    for dark in [false, true] {
        let mut rt = Runtime::new((), view, (480.0, 420.0), Env::new(dark, 1.0));
        rt.frame(0.0);
        let t = tokens(dark);
        let els = rt.elements();

        for (key, fill_role, border_color) in [
            (
                "card-canvas",
                Some("surface-canvas"),
                Some(t.color("border-base")),
            ),
            (
                "card-inset",
                Some("surface-inset"),
                Some(t.color("border-base")),
            ),
            (
                "card-code",
                Some("surface-code"),
                Some(t.color("border-strong")),
            ),
            (
                "card-secondary",
                Some("surface-secondary"),
                Some(t.color("border-base").alpha(0.5)),
            ),
            (
                "card-overlay",
                Some("surface-overlay"),
                Some(t.color("border-base")),
            ),
            ("card-section", None, Some(t.color("border-divider"))),
        ] {
            let node = els
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(node.radius, 0.0, "{key} must stay square");
            if let Some(role) = fill_role {
                assert_eq!(node.fill, t.color(role), "{key} surface role mismatch");
            }
            assert_eq!(node.border_color, border_color, "{key} border mismatch");
        }

        let canvas = els
            .iter()
            .find(|e| e.key.as_deref() == Some("card-canvas"))
            .unwrap();
        assert_eq!(canvas.role, "region");
        assert_eq!(canvas.label.as_deref(), Some("Canvas card"));
    }
}

#[test]
fn section_header_exposes_heading_status_counter_and_inline_info() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        layout::render(cx, |_| {
            let info = info_trigger::tip("About section", "Details", false, |_: &mut ()| {})
                .key("hdr-info");
            col()
                .w_full()
                .child(
                    SectionHeader::new("Providers")
                        .key("hdr-card")
                        .title_key("hdr-card-title")
                        .scale(HeaderScale::Card)
                        .icon(&icons::INFO)
                        .inline_after_title(info)
                        .status("Ready")
                        .counter("3")
                        .build(),
                )
                .child(
                    SectionHeader::new("MCP Servers")
                        .key("hdr-service")
                        .title_key("hdr-service-title")
                        .scale(HeaderScale::Service)
                        .truncate_title(true)
                        .wrap_row(false)
                        .build(),
                )
                .child(
                    SectionHeader::new("Briefing")
                        .key("hdr-compact")
                        .title_key("hdr-compact-title")
                        .scale(HeaderScale::Compact)
                        .wrap_row(false)
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new((), view, (480.0, 260.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let els = rt.elements();

    for (key, expected_text) in [
        ("hdr-card-title", "Providers"),
        ("hdr-service-title", "MCP Servers"),
        ("hdr-compact-title", "Briefing"),
    ] {
        let heading = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(heading.role, "heading");
        assert_eq!(heading.text.as_deref(), Some(expected_text));
    }

    assert!(
        els.iter()
            .any(|e| e.role == "status" && e.text.as_deref() == Some("Ready")),
        "section status text must expose status role"
    );
    assert!(
        els.iter().any(|e| e.text.as_deref() == Some("3")),
        "section counter chip must render"
    );
    assert!(
        els.iter().any(|e| e.key.as_deref() == Some("hdr-info")),
        "inline info trigger must mount beside title"
    );
}

#[test]
fn utility_header_places_close_button_at_trailing_top_bar_and_activates() {
    #[derive(Default)]
    struct State {
        closed: usize,
    }

    fn view(_: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            let header = UtilityHeader::new("Diagnostic Output")
                .key("util-header")
                .surface(HeaderSurface::Chrome)
                .chrome_height()
                .close_button(
                    CloseKind::Window,
                    "Close output",
                    Some("util-close"),
                    |s: &mut State, _| {
                        s.closed += 1;
                    },
                )
                .build();
            WindowFrame::new("Diagnostic Output")
                .key("util-window")
                .width_px(420.0)
                .header(header)
                .child(text("Log body"))
                .elevation(WindowElevation::Overlay)
                .build()
        })
    }

    let mut rt = Runtime::new(State::default(), view, (640.0, 360.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let els = rt.elements();
    let t = tokens(true);

    let win = els
        .iter()
        .find(|e| e.key.as_deref() == Some("util-window"))
        .expect("utility window");
    assert_eq!(win.role, "dialog");
    assert_eq!(win.radius, 0.0);
    assert_eq!(win.fill, t.color("surface-overlay"));
    assert_eq!(win.border_color, Some(t.color("border-base")));

    let header = els
        .iter()
        .find(|e| e.key.as_deref() == Some("util-header"))
        .expect("utility header");
    let heading = els
        .iter()
        .find(|e| e.role == "heading" && e.text.as_deref() == Some("Diagnostic Output"))
        .expect("utility heading");
    let close = els
        .iter()
        .find(|e| e.key.as_deref() == Some("util-close"))
        .expect("utility close button");

    assert_eq!(header.fill, t.color("surface-chrome"));
    assert!(
        close.rect[0] > heading.rect[0],
        "close button must sit at trailing edge of header row"
    );
    assert!(
        close.rect[1] >= header.rect[1] - 1.0
            && close.rect[1] + close.rect[3] <= header.rect[1] + header.rect[3] + 1.0,
        "close button must live inside the existing top toolbar row"
    );

    rt.click("util-close");
    assert_eq!(rt.state.closed, 1);

    rt.update(|_, tx| tx.focus("util-close", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.closed, 3);
}

#[test]
fn centered_backdrop_and_migrated_cards_preserve_roles_and_surfaces() {
    fn view(_: &(), cx: &mut Cx<()>) -> El {
        layout::render(cx, |_| {
            let dialog = WindowFrame::new("Confirm")
                .alert()
                .key("sample-alert")
                .width_px(360.0)
                .header(
                    UtilityHeader::new("Confirm")
                        .surface(HeaderSurface::Chrome)
                        .pad_uniform(Space::Sm)
                        .build(),
                )
                .child(
                    col()
                        .child(settings::framed_panel(text("Binaries"), text("Found")))
                        .child(settings::remote_status_card(
                            "connected",
                            "Connected",
                            None,
                            "https://example.test",
                            true,
                        ))
                        .child(status_panel::mcp_server_card("MCP", text("server")))
                        .child(provider_usage::card([text("5h: 12%")]))
                        .child(missions::compare_verdict_card(
                            "Verdict", "A wins", "A", "B",
                        ))
                        .child(web_preview::status_card("Preview ready", None, Vec::new())),
                )
                .elevation(WindowElevation::Overlay)
                .build();
            centered_backdrop("sample-alert-backdrop", dialog)
        })
    }

    let viewport = (960.0, 720.0);
    let mut rt = Runtime::new((), view, viewport, Env::new(true, 1.0));
    rt.frame(0.0);
    let els = rt.elements();
    let t = tokens(true);

    let backdrop = els
        .iter()
        .find(|e| e.key.as_deref() == Some("sample-alert-backdrop"))
        .expect("backdrop");
    assert_eq!(backdrop.fill, t.color("overlay-scrim"));
    assert!((backdrop.rect[2] - viewport.0).abs() <= 1.0);
    assert!((backdrop.rect[3] - viewport.1).abs() <= 1.0);

    let alert = els
        .iter()
        .find(|e| e.key.as_deref() == Some("sample-alert"))
        .expect("alert dialog");
    assert_eq!(alert.role, "alertdialog");
    assert_eq!(alert.radius, 0.0);
    let cx = alert.rect[0] + alert.rect[2] * 0.5;
    let cy = alert.rect[1] + alert.rect[3] * 0.5;
    assert!((cx - viewport.0 * 0.5).abs() <= 2.0);
    assert!((cy - viewport.1 * 0.5).abs() <= 2.0);

    let remote_card = els
        .iter()
        .find(|e| e.key.as_deref() == Some("remote-control-status-card"))
        .expect("remote status card");
    assert_eq!(remote_card.fill, t.color("surface-inset"));
    assert_eq!(remote_card.radius, 0.0);
    assert_eq!(remote_card.border_color, Some(t.color("border-base")));
}

type Scene = (&'static crate::palettes::Palette, fn() -> El);

fn palette(id: &str) -> &'static crate::palettes::Palette {
    crate::palettes::built_in()
        .iter()
        .find(|p| p.id == id)
        .unwrap()
}

fn scene(palette: &'static crate::palettes::Palette, build: fn() -> El) -> Runtime<Scene> {
    let mut rt = Runtime::new(
        (palette, build),
        |&(palette, build), cx| {
            settings::render(cx, palette.dark, Some(palette.into()), |_| {
                col()
                    .w_full()
                    .h_full()
                    .fill(tokens(palette.dark).color("surface-secondary"))
                    .child(build())
            })
        },
        (320.0, 64.0),
        Env::new(palette.dark, 1.0),
    );
    rt.frame(1.0);
    rt
}

fn pixels(rt: &Runtime<Scene>) -> Vec<u8> {
    use rune::render::cpu_boot;
    let scene = cpu_boot::Scene::new(
        &rt.instances,
        &rt.text.atlas,
        &rt.images,
        (320, 64),
        rt.clear_color(),
    )
    .fade_stops(rt.fade_stops())
    .srgb_blend(rt.srgb_blend())
    .font_smoothing(rt.font_smoothing())
    .degraded(true);
    let mut pixels = vec![0; 320 * 64 * 4];
    cpu_boot::paint(&scene, &mut cpu_boot::Target::new(&mut pixels, 320, 64), 2).unwrap();
    pixels
}

fn peak_contrast(a: &[u8], b: &[u8], [x, y, w, h]: [f32; 4]) -> f64 {
    let rgb = |p: &[u8]| [p[2], p[1], p[0]];
    let mut peak = 1.0_f64;
    for row in y.floor() as usize..(y + h).ceil().min(64.0) as usize {
        for col in x.floor() as usize..(x + w).ceil().min(320.0) as usize {
            let i = (row * 320 + col) * 4;
            peak = peak.max(crate::palettes::contrast_ratio(rgb(&a[i..]), rgb(&b[i..])));
        }
    }
    peak
}

// Erase glyphs to compare their ink with the composited background beneath them.
fn assert_readable(mut rt: Runtime<Scene>, rect: [f32; 4]) {
    let painted = pixels(&rt);
    rt.instances
        .retain(|i| i.params[1] != rune::render::KIND_GLYPH);
    let ratio = peak_contrast(&painted, &pixels(&rt), rect);
    assert!(
        ratio >= 4.5,
        "{}: text contrast {ratio:.2}:1",
        rt.state.0.id
    );
}

#[test]
fn assistant_markdown_link_contrasts_with_the_message_card() {
    let rt = scene(palette("parchment"), || {
        crate::transcript::assistant_content_card(None).child(crate::markdown::prose::<Scene>(
            "[Documentation](https://example.test)",
            false,
            false,
            true,
            None,
            |_, _, _| {},
            |_, _, _, _| {},
            |_| None,
            |_, _| false,
            |el, _| el,
            |el, _| el,
        ))
    });
    assert_readable(rt, [0.0, 0.0, 320.0, 64.0]);
}

fn badge_row(kind: SessionBadgeKind, label: &'static str, selected: bool) -> El {
    let clearable = matches!(kind, SessionBadgeKind::Interrupted | SessionBadgeKind::Idle);
    let badge = session_status_pill::<Scene>(
        "badge",
        kind,
        label,
        None,
        Some("Clear"),
        if clearable {
            Some(std::rc::Rc::new(|_, _| {}))
        } else {
            None
        },
    );
    session_row::<Scene>(
        "row",
        "Session",
        selected,
        false,
        false,
        true,
        false,
        false,
        SessionRowSlots {
            status_pill: Some((badge, label.into())),
            status_clearable: clearable,
            ..Default::default()
        },
        |_, _| {},
    )
}

fn assert_glyph_pixels_painted(mut rt: Runtime<Scene>, rect: [f32; 4], label: &str) {
    let painted = pixels(&rt);
    rt.instances
        .retain(|i| i.params[1] != rune::render::KIND_GLYPH);
    let background = pixels(&rt);
    let mut rows = rect[1].floor().max(0.0) as usize..(rect[1] + rect[3]).ceil().min(64.0) as usize;
    let cols = rect[0].floor().max(0.0) as usize..(rect[0] + rect[2]).ceil().min(320.0) as usize;
    let painted_any = rows.any(|row| {
        cols.clone().any(|col| {
            let i = (row * 320 + col) * 4;
            painted[i..i + 3] != background[i..i + 3]
        })
    });
    assert!(
        painted_any,
        "{}: no painted glyph pixels inside {rect:?} for {label:?}",
        rt.state.0.id
    );
}

fn assert_badge_theme_text_color(rt: Runtime<Scene>, label: &str, token: &str) {
    let palette = rt.state.0;
    let expected = palette.theme().color(token);
    assert_ne!(
        expected,
        palette.theme().color("text-primary"),
        "{}: badge test token {token} should differ from text-primary",
        palette.id
    );
    let expected_fill = if rt.srgb_blend() {
        expected.premul_srgb(1.0)
    } else {
        expected.premul(1.0)
    };
    let elements = rt.elements();
    let badge = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("badge"))
        .unwrap_or_else(|| panic!("{}: missing badge element", palette.id));
    let badge_prefix = format!("{}/", badge.path);
    let text_el = elements
        .iter()
        .find(|e| e.path.starts_with(&badge_prefix) && e.text.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("{}: missing badge label {label:?}", palette.id));
    let rect = text_el.rect;
    assert!(
        rect[2] > 0.0 && rect[3] > 0.0,
        "{}: empty badge label rect {rect:?} for {label:?}",
        palette.id
    );
    let x_range = rect[0]..=rect[0] + rect[2];
    let y_range = rect[1]..=rect[1] + rect[3];
    let mut glyphs = 0usize;
    for inst in &rt.instances {
        if inst.params[1] != rune::render::KIND_GLYPH {
            continue;
        }
        let cx = inst.rect[0] + inst.rect[2] * 0.5;
        let cy = inst.rect[1] + inst.rect[3] * 0.5;
        if x_range.contains(&cx) && y_range.contains(&cy) {
            glyphs += 1;
            assert!(
                inst.fill
                    .iter()
                    .zip(expected_fill)
                    .all(|(actual, want)| (actual - want).abs() <= 1e-4),
                "{}: badge {label:?} glyph fill {:?} != expected {:?} ({token})",
                palette.id,
                inst.fill,
                expected_fill
            );
        }
    }
    assert!(
        glyphs > 0,
        "{}: no painted glyphs inside badge label rect {rect:?} for {label:?}",
        palette.id
    );
    assert_glyph_pixels_painted(rt, rect, label);
}

#[test]
fn compacting_badge_uses_theme_text_color_on_a_selected_session() {
    let porcelain = palette("porcelain");
    let rt = scene(porcelain, || {
        badge_row(SessionBadgeKind::Compacting, "Compacting", true)
    });
    let selected_fill = porcelain.theme().color("session-user-active-bg");
    assert!(
        rt.elements().iter().any(|e| e.fill == selected_fill),
        "selected session row should paint its active fill"
    );
    assert_badge_theme_text_color(rt, "COMPACTING", "session-status-compacting-fg");
}

fn sage_high_contrast() -> &'static crate::palettes::Palette {
    let base = palette("sage");
    crate::palettes::increased_contrast(Some(base), base.dark).unwrap()
}

#[test]
fn interrupted_badge_uses_theme_text_color_on_an_unselected_docked_row() {
    let rt = scene(sage_high_contrast(), || {
        badge_row(SessionBadgeKind::Interrupted, "Interrupted", false)
    });
    assert_badge_theme_text_color(rt, "INTERRUPTED", "status-warning");
}

#[test]
fn interrupted_badge_uses_theme_text_color_on_an_unselected_floating_row() {
    let high = sage_high_contrast();
    assert_ne!(
        high.theme().color("surface-canvas"),
        high.theme().color("surface-secondary"),
        "floating and docked supports should use distinct surface colors"
    );
    let rt = scene(high, || {
        col()
            .w_full()
            .fill(tokens(layout::dark()).color("surface-canvas"))
            .child(badge_row(
                SessionBadgeKind::Interrupted,
                "Interrupted",
                false,
            ))
    });
    assert_badge_theme_text_color(rt, "INTERRUPTED", "status-warning");
}

#[test]
fn idle_badge_uses_theme_text_color_when_hovered() {
    let mut rt = scene(palette("sage"), || {
        badge_row(SessionBadgeKind::Idle, "Idle", false)
    });
    let rest = pixels(&rt);
    let (x, y) = rt.find("badge").unwrap();
    rt.pointer_move(x, y);
    rt.frame(2.0);
    let badge = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("badge"))
        .unwrap();
    assert!(
        badge.hover >= 0.99,
        "idle badge did not settle into hover state (hover={})",
        badge.hover
    );
    assert_ne!(
        pixels(&rt),
        rest,
        "hovering the idle badge should change the rendered frame"
    );
    assert_badge_theme_text_color(rt, "IDLE", "session-status-idle-fg");
}

fn send(shell: bool) -> El {
    rune::row()
        .padding(8.0)
        .child(crate::composer::send_button::<Scene>(
            "Send",
            None,
            String::new(),
            shell,
            false,
            |_, _| {},
        ))
}

#[test]
fn send_has_visible_keyboard_focus() {
    let mut rt = scene(palette("porcelain"), || send(false));
    let rest = pixels(&rt);
    let tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    rt.key(tab.clone());
    rt.key_up(tab);
    rt.frame(1.0);
    let button = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("send"))
        .unwrap();
    assert!(button.focused, "Send did not receive Tab focus");
    let focused = pixels(&rt);
    let ratio = peak_contrast(&rest, &focused, button.rect);
    assert!(ratio >= 3.0, "Send focus contrast {ratio:.2}:1");
}

#[test]
fn shell_send_icon_contrasts_with_its_high_contrast_fill() {
    let base = palette("parchment");
    let high = crate::palettes::increased_contrast(Some(base), base.dark).unwrap();
    let rt = scene(high, || send(true));
    let elements = rt.elements();
    let button = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("send"))
        .unwrap();
    let prefix = format!("{}/", button.path);
    let ink = elements
        .iter()
        .filter(|e| e.path.starts_with(&prefix))
        .find_map(|e| e.text_color)
        .expect("Shell icon");
    let ratio = layout::contrast_ratio(ink, button.fill);
    assert!(ratio >= 4.5, "Shell Send contrast {ratio:.2}:1");
}
