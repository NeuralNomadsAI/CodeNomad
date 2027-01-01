use rune::{Cx, Env, Runtime};

use super::*;

/// The install review lists each permission by its sentence and skips one it cannot name:
/// every permission a package may hold, the context aside, must have one.
#[test]
fn every_permission_beyond_the_context_has_a_review_sentence() {
    for permission in Permission::ALL {
        if permission == Permission::SessionContext {
            continue;
        }
        let key = format!("panelExtensions.api4.{}", permission.name());
        for &locale in rune_theme_codenomad::catalogue::SUPPORTED_LOCALES {
            assert!(
                rune_theme_codenomad::catalogue::message(locale, &key).is_some(),
                "{locale}: {key}"
            );
        }
    }
}

#[derive(Default)]
struct Lent {
    calls: RefCell<Vec<(Method, Data)>>,
    image: RefCell<Option<rune::Image>>,
    viewport: RefCell<Option<ViewportSurface>>,
}

impl Services for Lent {
    fn call(&self, method: Method, input: Data, done: Completer) {
        self.calls.borrow_mut().push((method, input));
        done.complete(map([("cursor", Data::from("next"))]));
    }
    fn image(&self, _: &Data, _: bool) -> Option<rune::Image> {
        self.image.borrow().clone()
    }
    fn viewport_frame(&self, _integration: &str) -> Option<ViewportSurface> {
        self.viewport.borrow().clone()
    }
    fn format_time(&self, ms: i64, _: &str) -> String {
        ms.to_string()
    }
}

const SOURCE: &str = r#"
    const codenomad = require("@codenomad");
    let page = null;
    const seen = [];
    codenomad.contextChanged.Connect((context) => {
        seen.push(context.sessionId ?? "none");
    });
    module.exports = {
        async load() {
            page = await codenomad.images.list("c1");
        },
        page() {
            return page;
        },
        tables() {
            const found = [];
            for (const name of Object.keys(codenomad)) {
                const value = codenomad[name];
                if (value && typeof value === "object" && name !== "contextChanged") {
                    found.push(name);
                }
            }
            found.sort();
            return found.join(" ");
        },
        session() {
            return codenomad.context().sessionId;
        },
        seen() {
            return seen.join(",");
        },
        reach() {
            const found = [];
            if (typeof process !== "undefined") found.push("process");
            if (typeof fs !== "undefined") found.push("fs");
            if (typeof fetch !== "undefined") found.push("fetch");
            if (typeof XMLHttpRequest !== "undefined") found.push("XMLHttpRequest");
            if (typeof WebSocket !== "undefined") found.push("WebSocket");
            if (typeof Deno !== "undefined") found.push("Deno");
            if (typeof Bun !== "undefined") found.push("Bun");
            for (const mod of ["fs", "os", "child_process", "http", "net"]) {
                try {
                    require(mod);
                    found.push("require:" + mod);
                } catch (_) {}
            }
            return found.join(" ");
        },
    };
"#;

fn panel(permissions: &[Permission], lent: Rc<Lent>) -> Runtime<Panel> {
    let context = Context {
        session_id: Some("s1".into()),
        locale: "fr".into(),
        dark: true,
        ..Context::default()
    };
    let panel = Panel::new::<Panel>("probe", Sources::single(SOURCE), permissions, context, lent);
    assert!(
        panel.script().error().is_none(),
        "{:?}",
        panel.script().error()
    );
    let mut rt = Runtime::new(
        panel,
        |_: &Panel, _: &mut Cx<Panel>| rune::el(),
        (100.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    rt
}

fn text(rt: &Runtime<Panel>, export: &str) -> String {
    rt.state
        .script()
        .query(export, [])
        .unwrap()
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_script_has_no_way_to_files_processes_or_the_environment() {
    assert_eq!(
        text(
            &panel(&[Permission::SessionContext], Rc::default()),
            "reach"
        ),
        ""
    );
}

mod fields;

#[test]
fn a_script_button_names_its_glyph_with_the_explicit_accessible_label() {
    let panel = Panel::new::<Panel>(
        "design",
        Sources::single(
            r#"
            const ui = require("@rune/ui");
            module.exports = {
                render() {
                    return ui.button("↻", { label: "Actualiser", onPress() {} });
                },
            };
            "#,
        ),
        &[Permission::SessionContext],
        Context {
            session_id: Some("s1".into()),
            locale: "fr".into(),
            dark: true,
            ..Context::default()
        },
        Rc::new(Lent::default()),
    );
    let mut rt = Runtime::new(
        panel,
        |panel, cx| rune_theme_codenomad::layout::render(cx, |cx| panel.script().view(cx)),
        (160.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.label.as_deref() == Some("Actualiser"))
    );
    assert!(rt.accessibility_json().to_string().contains("Actualiser"));
}

#[test]
fn a_panel_holds_only_the_services_its_permissions_name() {
    assert_eq!(
        text(
            &panel(&[Permission::SessionContext], Rc::default()),
            "tables"
        ),
        ""
    );
    let design = [
        Permission::SessionContext,
        Permission::SessionImagesRead,
        Permission::PanelPreferences,
    ];
    assert_eq!(
        text(&panel(&design, Rc::default()), "tables"),
        "images preferences"
    );
    assert_eq!(
        text(&panel(&Permission::ALL, Rc::default()), "tables"),
        "clipboard composer conversation images links notes plugin preferences viewport workItems worktrees"
    );
}

#[test]
fn a_section_without_a_toggle_handler_keeps_its_content_reachable() {
    let panel = Panel::new::<Panel>(
        "sections",
        Sources::single(
            r#"
            const ui = require("@rune/ui");
            module.exports = {
                render() {
                    return ui.col([
                        ui.section("Notes", {}, [ui.text("Meeting notes")]),
                        ui.section("Files", { open: true, count: 7 }, [ui.text("Project files")]),
                        ui.section("Tasks", { open: false }, [ui.text("Review draft")]),
                    ]);
                }
            };
            "#,
        ),
        &[Permission::SessionContext],
        Context::default(),
        Rc::new(Lent::default()),
    );
    let mut rt = Runtime::new(
        panel,
        |panel, cx| rune_theme_codenomad::layout::render(cx, |cx| panel.script().view(cx)),
        (320.0, 240.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(a11y.contains("Meeting notes"), "{a11y}");
    assert!(a11y.contains("Project files"), "{a11y}");
    assert!(a11y.contains("Tasks"), "{a11y}");
    assert!(a11y.contains("Review draft"), "{a11y}");
    assert!(a11y.contains(r#""name":"7""#), "{a11y}");
    assert!(!rt.elements().iter().any(|el| el.role == "button"));
}

#[test]
fn badge_section_tab_badge_clipboard_and_links_work_end_to_end() {
    let lent = Rc::new(Lent::default());
    let src = r#"
        const ui = require("@rune/ui");
        const codenomad = require("@codenomad");
        let open = true;
        let count = 3;
        module.exports = {
            badge() { return String(count); },
            render() {
                return ui.col([
                    ui.badge("consumed 2026-12-10", { tone: "success" }),
                    ui.section("Handoffs", {
                        open,
                        count: "2",
                        onToggle() { open = !open; },
                    }, [
                        ui.text("CodeNomad Rust Rewrite Impact"),
                    ]),
                ]);
            },
            async actions() {
                await codenomad.clipboard.writeText("docs/plan.md");
                await codenomad.links.open({ file: "docs/plan.md", line: 12 });
                count = 123456789;
            },
        };
    "#;
    let p = Panel::new::<Panel>(
        "session-docs",
        Sources::single(src),
        &[
            Permission::SessionContext,
            Permission::PanelClipboard,
            Permission::PanelLinks,
        ],
        Context::default(),
        lent.clone(),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    assert_eq!(p.tab_badge().as_deref(), Some("3"));
    let mut rt = Runtime::new(
        p,
        |panel: &Panel, cx: &mut Cx<Panel>| panel.script().view(cx),
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(a11y.contains("consumed 2026-12-10"));
    assert!(a11y.contains("Handoffs"));
    assert!(a11y.contains("CodeNomad Rust Rewrite Impact"));

    let [x, y, w, h] = rt
        .elements()
        .iter()
        .find(|el| el.role == "button" && el.label.as_deref() == Some("Handoffs (2)"))
        .expect("the section has a toggle")
        .rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.05);
    let collapsed = rt.accessibility_json().to_string();
    assert!(collapsed.contains("Handoffs"));
    assert!(!collapsed.contains("CodeNomad Rust Rewrite Impact"));

    rt.state.script().call("actions", []).unwrap();
    rt.frame(0.1);
    rt.frame(0.2);
    rt.frame(0.3);
    assert_eq!(rt.state.tab_badge().as_deref(), Some("12345678"));
    let calls: Vec<Method> = lent
        .calls
        .borrow()
        .iter()
        .map(|(method, _)| *method)
        .collect();
    assert_eq!(calls, [Method::ClipboardWriteText, Method::LinksOpen]);
}

#[test]
fn session_docs_starter_example_compiles_and_renders_cleanly() {
    let src = include_str!("../../examples/session-docs/init.tsx");
    let p = Panel::new::<Panel>(
        "example.session-docs",
        Sources::new().with("init.tsx", src),
        &[
            Permission::SessionContext,
            Permission::PanelClipboard,
            Permission::PanelLinks,
        ],
        Context::default(),
        Rc::new(Lent::default()),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    assert_eq!(p.tab_badge().as_deref(), Some("5"));
    let mut rt = Runtime::new(
        p,
        |panel: &Panel, cx: &mut Cx<Panel>| panel.script().view(cx),
        (360.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(a11y.contains("Session Docs"));
    assert!(a11y.contains("HANDOFFS"));
    assert!(a11y.contains("consumed 2026-12-10"));
}

#[test]
fn notes_permission_exposes_the_note_calls_and_their_changed_signal() {
    let lent = Rc::new(Lent::default());
    let src = r#"
        const codenomad = require("@codenomad");
        let told = 0;
        codenomad.notes.changed.Connect(() => { told += 1; });
        module.exports = {
            async write() {
                await codenomad.notes.set({ text: "Plan", revision: 0 });
                await codenomad.notes.open("s2");
            },
            told() { return String(told); },
            calls() { return Object.keys(codenomad.notes).sort().join(" "); },
        };
    "#;
    let p = Panel::new::<Panel>(
        "notes",
        Sources::single(src),
        &[Permission::SessionContext, Permission::PanelNotes],
        Context::default(),
        lent.clone(),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    let mut rt = Runtime::new(
        p,
        |_: &Panel, _: &mut Cx<Panel>| rune::el(),
        (100.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    assert_eq!(text(&rt, "calls"), "changed delete get list open set");
    rt.state.script().call("write", []).unwrap();
    rt.state.notes_changed();
    rt.frame(0.1);
    assert_eq!(text(&rt, "told"), "1");
    let calls: Vec<Method> = lent
        .calls
        .borrow()
        .iter()
        .map(|(method, _)| *method)
        .collect();
    assert_eq!(calls, [Method::NotesSet, Method::NotesOpen]);
}

#[test]
fn viewport_permission_exposes_node_methods_and_changed_signal() {
    let lent = Rc::new(Lent::default());
    let src = r#"
        const ui = require("@rune/ui");
        const codenomad = require("@codenomad");
        let notified = "";
        codenomad.viewport.changed.Connect((e) => {
            notified = e.integration || "";
            if (e.disconnected === true && e.state === undefined) notified += ":offline";
        });
        module.exports = {
            async sendOrbit() {
                return await codenomad.viewport.input({ kind: "orbit", dx: 4, dy: -2 });
            },
            notified() {
                return notified;
            },
            render() {
                return ui.viewport({ integration: "usd", label: "USD RTX" }, [
                    ui.text("Waiting for host"),
                ]);
            },
        };
    "#;
    let p = Panel::new::<Panel>(
        "usd",
        Sources::single(src),
        &[Permission::SessionContext, Permission::IntegrationViewport],
        Context {
            session_id: Some("s1".into()),
            locale: "fr".into(),
            dark: true,
            ..Context::default()
        },
        lent.clone(),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    let mut rt = Runtime::new(
        p,
        |panel: &Panel, _: &mut Cx<Panel>| panel.script().render_uncached::<Panel>("render", true),
        (320.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    rt.state.script().call("sendOrbit", []).unwrap();
    rt.state.viewport_changed("usd");
    rt.frame(0.1);
    assert_eq!(text(&rt, "notified"), "usd");
    rt.state.viewport_disconnected("usd");
    rt.frame(0.2);
    assert_eq!(text(&rt, "notified"), "usd:offline");
    assert!(
        lent.calls
            .borrow()
            .iter()
            .any(|(m, _)| *m == Method::ViewportInput)
    );
}

#[test]
fn viewport_dispatches_drag_wheel_and_normalized_click() {
    let lent = Rc::new(Lent::default());
    let rgba = vec![255u8; 4 * 4 * 4];
    *lent.viewport.borrow_mut() = Some(ViewportSurface::Live(
        ViewportBuffer::from_rgba(4, 4, rgba),
        [4, 4],
    ));
    let src = r#"
        const ui = require("@rune/ui");
        const events = [];
        module.exports = {
            events() {
                return events.join("|");
            },
            render() {
                return ui.col({}, [
                    ui.viewport({
                        integration: "usd",
                        label: "USD RTX",
                        aspect: 2.0,
                        onPress(e) {
                            events.push(`press:${e.x.toFixed(2)},${e.y.toFixed(2)}`);
                        },
                        onDrag(e) {
                            events.push(`drag:${e.phase}:${Math.round(e.dx)},${Math.round(e.dy)}`);
                        },
                        onZoom(e) {
                            events.push(`zoom:${e.factor > 1 ? "in" : "out"}`);
                        },
                    }),
                ]);
            },
        };
    "#;
    let p = Panel::new::<Panel>(
        "usd-input",
        Sources::single(src),
        &[Permission::SessionContext, Permission::IntegrationViewport],
        Context {
            session_id: Some("s1".into()),
            locale: "fr".into(),
            dark: true,
            floating: true,
            wide: true,
        },
        lent.clone(),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    let mut rt = Runtime::new(
        p,
        |panel: &Panel, _: &mut Cx<Panel>| panel.script().render_uncached::<Panel>("render", true),
        (200.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    // Short click at (100, 50) on a 200x100 viewport -> normalized (0.50, 0.50).
    rt.pointer_down(100.0, 50.0);
    rt.pointer_up(100.0, 50.0);
    rt.frame(0.05);
    // Continuous drag of (+20, -10).
    rt.pointer_down(40.0, 40.0);
    rt.pointer_move(60.0, 30.0);
    rt.pointer_up(60.0, 30.0);
    rt.frame(0.1);
    // Wheel zoom in (negative dy).
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(100.0, 50.0));
    rt.frame(0.15);
    let log = text(&rt, "events");
    assert!(
        log.contains("press:0.50,0.50"),
        "expected normalized click: {log}"
    );
    assert!(
        log.contains("drag:move:20,-10"),
        "expected drag step delta: {log}"
    );
    assert!(log.contains("zoom:in"), "expected wheel zoom: {log}");
}

#[test]
fn scrollable_script_containers_attach_scrollbars_and_dispatch_on_scroll() {
    let src = r#"
        const ui = require("@rune/ui");
        const events = [];
        module.exports = {
            events() {
                return events.join("|");
            },
            render() {
                const tall = [];
                const wide = [];
                for (let i = 0; i < 6; i += 1) {
                    tall.push(ui.box({ key: `y-${i}`, w: 120, h: 40 }, [ui.text(`y-${i}`)]));
                    wide.push(ui.box({ key: `x-${i}`, w: 60, h: 40 }, [ui.text(`x-${i}`)]));
                }
                return ui.col({ w: 200, h: 480 }, [
                    ui.col({ key: "plain", w: 120, h: 20 }, [ui.text("plain-item")]),
                    ui.col({
                        key: "list-y",
                        w: 120,
                        h: 60,
                        scrollY: true,
                        onScroll(e) { events.push(`y:${Math.round(e.y)}`); },
                    }, tall),
                    ui.row({
                        key: "list-x",
                        w: 120,
                        h: 40,
                        scrollX: true,
                        onScroll(e) { events.push(`x:${Math.round(e.x)}`); },
                    }, wide),
                    ui.box({
                        key: "list-xy",
                        w: 120,
                        h: 60,
                        scrollX: true,
                        scrollY: true,
                        onScroll(e) { events.push(`xy:${Math.round(e.x)},${Math.round(e.y)}`); },
                    }, [ui.box({ w: 300, h: 240 }, [ui.text("xy-item")])]),
                    ui.virtualList({
                        key: "vlist",
                        w: 120,
                        h: 60,
                        count: 12,
                        estimatedRowHeight: 24,
                        renderRow(i) {
                            return ui.box({ w: 120, h: 24 }, [ui.text(`v-${i}`)]);
                        },
                        onScroll(e) { events.push(`v:${Math.round(e.y)}`); },
                    }),
                ]);
            },
        };
    "#;
    let p = Panel::new::<Panel>(
        "scroll-wrap",
        Sources::single(src),
        &[Permission::SessionContext],
        Context::default(),
        Rc::new(Lent::default()),
    );
    assert!(p.script().error().is_none(), "{:?}", p.script().error());
    let mut rt = Runtime::new(
        p,
        |panel: &Panel, cx: &mut Cx<Panel>| panel.script().view(cx),
        (200.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    for expected in ["plain-item", "y-0", "x-0", "xy-item", "v-0"] {
        assert!(a11y.contains(expected), "missing {expected} in {a11y}");
    }
    let paths: Vec<_> = rt.elements().iter().map(|el| el.path.clone()).collect();
    for suffix in [
        "/list-y-scroll-area/scroll-bar",
        "/list-x-scroll-area/scroll-bar",
        "/list-xy-scroll-area/scroll-bar",
        "/list-xy-scroll-area/scroll-bar-x",
        "/vlist-scroll-area/scroll-bar",
    ] {
        assert!(
            paths.iter().any(|p| p.ends_with(suffix)),
            "missing scrollbar {suffix} in {paths:?}"
        );
    }
    assert!(
        !paths.iter().any(|p| p.ends_with("/plain-scroll-area")),
        "non-scrollable container should not be wrapped: {paths:?}"
    );
    rt.update(|_, tx| {
        tx.scroll_to_y("list-y", 40.0);
        tx.scroll_to_x("list-x", 60.0);
        tx.scroll_to_x("list-xy", 30.0);
        tx.scroll_to_y("list-xy", 20.0);
        tx.scroll_to_y("vlist", 48.0);
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let log = text(&rt, "events");
    assert!(log.contains("y:40"), "expected y scroll event: {log}");
    assert!(log.contains("x:60"), "expected x scroll event: {log}");
    assert!(log.contains("xy:30,20"), "expected xy scroll event: {log}");
    assert!(log.contains("v:48"), "expected vlist scroll event: {log}");
    let _ = rt.state.script().render_uncached::<Panel>("render", false);
    assert!(
        rt.state.script().error().is_none(),
        "{:?}",
        rt.state.script().error()
    );
}

#[test]
fn a_permitted_call_reaches_the_application_and_answers_the_script() {
    let lent = Rc::new(Lent::default());
    let mut rt = panel(
        &[Permission::SessionContext, Permission::SessionImagesRead],
        lent.clone(),
    );
    rt.state.script().call("load", []).unwrap();
    rt.frame(0.1);
    assert_eq!(
        *lent.calls.borrow(),
        [(Method::ImagesList, Data::from("c1"))]
    );
    assert_eq!(
        rt.state
            .script()
            .query("page", [])
            .unwrap()
            .get("cursor")
            .as_str(),
        Some("next")
    );
}

#[test]
fn a_panel_follows_the_displayed_session() {
    let mut rt = panel(&[Permission::SessionContext], Rc::default());
    assert_eq!(text(&rt, "session"), "s1");
    rt.state.set_context(Context {
        session_id: None,
        locale: "fr".into(),
        dark: true,
        ..Context::default()
    });
    rt.state.set_context(Context {
        session_id: None,
        locale: "fr".into(),
        dark: true,
        ..Context::default()
    });
    rt.frame(0.1);
    assert_eq!(rt.state.script().query("session", []).unwrap(), Data::Nil);
    assert_eq!(text(&rt, "seen"), "none");
}

#[test]
fn rejects_repeated_string_references_exceeding_input_byte_budget() {
    let lent = Rc::new(Lent::default());
    let src = r#"
        const codenomad = require("@codenomad");
        let failed = false;
        module.exports = {
            async bomb() {
                const chunk = "x".repeat(32768);
                const items = [];
                for (let i = 0; i < 16; i += 1) {
                    items.push(chunk);
                }
                try {
                    await codenomad.images.list({ items });
                } catch (_) {
                    failed = true;
                }
            },
            did_fail() {
                return failed;
            },
            render() {
                return require("@rune/ui").col({});
            },
        };
    "#;
    let panel = Panel::new::<()>(
        "budget",
        Sources::single(src),
        &[Permission::SessionImagesRead],
        Context {
            session_id: Some("s1".into()),
            locale: "en".into(),
            dark: false,
            ..Context::default()
        },
        lent.clone(),
    );
    panel.script().call("bomb", []).unwrap();
    assert_eq!(
        panel.script().query("did_fail", []).unwrap(),
        Data::Bool(true)
    );
    assert!(lent.calls.borrow().is_empty());
}

#[test]
fn ui_image_ignores_non_finite_and_non_positive_size() {
    // Minimal valid 1x1 RGBA PNG.
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let image = cache.load(PNG_1X1.to_vec());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !image.is_ready() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(image.is_ready(), "1x1 PNG must decode for test");

    let lent = Rc::new(Lent::default());
    *lent.image.borrow_mut() = Some(image);
    let src = r#"
        const ui = require("@rune/ui");
        module.exports = {
            render() {
                return ui.col({}, [
                    ui.image({ target: { digest: "a" }, label: "neg", size: -10 }),
                    ui.image({ target: { digest: "a" }, label: "nan", size: NaN }),
                    ui.image({ target: { digest: "a" }, label: "zero", size: 0 }),
                    ui.image({ target: { digest: "a" }, label: "overflow", size: 1e308 }),
                    ui.image({ target: { digest: "a" }, label: "underflow", size: 1e-50 }),
                    ui.image({ target: { digest: "a" }, label: "valid", size: 64 }),
                ]);
            },
        };
    "#;
    let panel = Panel::new::<Panel>(
        "img-size",
        Sources::single(src),
        &[Permission::SessionContext, Permission::SessionImagesRead],
        Context {
            session_id: Some("s1".into()),
            locale: "en".into(),
            dark: false,
            ..Context::default()
        },
        lent,
    );
    let mut rt = Runtime::new(
        panel,
        |panel: &Panel, _: &mut Cx<Panel>| panel.script().render_uncached::<Panel>("render", false),
        (200.0, 1400.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let img_rect = |label: &str| {
        elements
            .iter()
            .find(|el| el.role == "img" && el.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing img element labeled `{label}`"))
            .rect
    };
    for invalid in ["neg", "nan", "zero", "overflow", "underflow"] {
        let r = img_rect(invalid);
        assert_eq!(
            (r[2], r[3]),
            (200.0, 200.0),
            "invalid size `{invalid}` must fall back to full-width aspect-ratio layout, got {r:?}"
        );
    }
    let valid = img_rect("valid");
    assert_eq!(
        (valid[2], valid[3]),
        (64.0, 64.0),
        "valid size must render at 64x64, got {valid:?}"
    );
}

#[test]
fn plugin_data_and_actions_respect_permissions_and_signal_updates() {
    let lent = Rc::new(Lent::default());
    let src = r#"
        const codenomad = require("@codenomad");
        let events = [];
        codenomad.plugin.changed.Connect((e) => {
            events.push(`${e.scope}:${e.sessionId ?? "none"}`);
        });
        module.exports = {
            trigger() {
                codenomad.plugin.getData({ scope: "session" });
                codenomad.plugin.action({ action: "refresh", payload: { force: true } });
            },
            seen() { return events.join(","); },
            render() { return null; },
        };
    "#;
    let panel = Panel::new::<Panel>(
        "plugin-bridge",
        Sources::single(src),
        &[
            Permission::SessionContext,
            Permission::PluginData,
            Permission::PluginActions,
        ],
        Context::default(),
        lent.clone(),
    );
    panel.plugin_data_changed("session", Some("ses_1"));
    panel.plugin_data_changed("global", None);
    panel.script().call("trigger", []).unwrap();
    assert_eq!(
        panel.script().query("seen", []).unwrap(),
        Data::from("session:ses_1,global:none")
    );
    let calls = lent.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, Method::PluginGetData);
    assert_eq!(calls[1].0, Method::PluginAction);

    // Without PluginData/PluginActions, `codenomad.plugin` is not exposed.
    let ungranted = Panel::new::<Panel>(
        "plugin-denied",
        Sources::single(
            r#"
            const codenomad = require("@codenomad");
            module.exports = { hasPlugin() { return codenomad.plugin !== undefined; }, render() { return null; } };
            "#,
        ),
        &[Permission::SessionContext],
        Context::default(),
        Rc::new(Lent::default()),
    );
    assert_eq!(
        ungranted.script().query("hasPlugin", []).unwrap(),
        Data::Bool(false)
    );
}
