use super::super::*;
use super::request;
use crate::files::test_http::Http;
use serde_json::json;

#[test]
fn permission_announcements_track_each_error_independently() {
    let mut owner = Permissions {
        visible: true,
        issue: Some(WriteIssue::Unverified),
        ..Default::default()
    };
    assert!(owner.new_errors().eq(["permissions.blockUnverified"]));
    owner.failed = true;
    assert!(owner.new_errors().eq(["permissions.unconfirmed"]));
    assert_eq!(owner.new_errors().next(), None);
    owner.issue = Some(WriteIssue::Unconfirmed);
    assert!(owner.new_errors().eq(["permissions.changeFailed"]));
}

#[test]
fn status_exposes_the_folded_mode_and_keyboard_controls() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || view(s).unwrap())
        })
    }
    fn node<'a>(tree: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }
    let mut s = crate::init();
    s.status_permissions = Box::new(Permissions {
        backend: Some(platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap()),
        visible: true,
        online: true,
        expanded: false,
        confirmed: Some(Snapshot {
            mode: Mode::Supervised,
            root: None,
        }),
        ..Permissions::default()
    });
    let mut runtime = Runtime::new(s, render, (320.0, 300.0), Env::new(false, 1.0));
    runtime.frame(0.0);
    let tree = runtime.accessibility_json();
    let trigger = node(&tree, "trigger").unwrap();
    assert!(trigger.to_string().contains("Permissions · Supervised"));
    assert!(node(&tree, "segment1").is_none());
    runtime.update(|_, tx| tx.focus("trigger", true));
    runtime.frame(0.02);
    let focused = runtime.accessibility_json();
    assert!(
        node(&focused, "trigger").unwrap()["states"]
            .to_string()
            .contains("focused"),
        "{focused}"
    );
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    runtime.key(enter.clone());
    runtime.key_up(enter);
    runtime.frame(0.04);
    let tree = runtime.accessibility_json();
    assert!(runtime.state.status_permissions.expanded, "{tree}");
    let supervised = node(&tree, "segment1").unwrap_or_else(|| panic!("{tree}"));
    assert_eq!(supervised["role"], "radio-button");
    assert!(
        supervised["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|state| state == "selected" || state == "checked"),
        "{supervised}"
    );
    assert!(
        node(&tree, "permission-mode-info")
            .unwrap()
            .to_string()
            .contains("About permission modes")
    );
    runtime.update(|_, tx| tx.focus("segment0", true));
    runtime.frame(0.06);
    let (_result, reply) = bounded(1);
    runtime.update(|s, _| s.status_permissions.write = Some((Mode::Autonomous, reply)));
    runtime.frame(0.08);
    let pending = runtime.accessibility_json();
    assert!(
        node(&pending, "segment0").unwrap()["states"]
            .to_string()
            .contains("focused"),
        "{pending}"
    );
}

#[test]
fn arrows_only_move_permission_focus_and_enter_or_space_writes() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || view(s).unwrap())
        })
    }
    platform::block_on(async {
        for activation in [Key::Enter, Key::Text(" ".into())] {
            let mut http = Http::new().await;
            http.backend.session = "ses_child".into();
            let mut s = crate::init();
            s.show_chat();
            s.status_permissions = Box::new(Permissions {
                backend: Some(http.backend.clone()),
                visible: true,
                online: true,
                expanded: true,
                confirmed: Some(Snapshot {
                    mode: Mode::Supervised,
                    root: None,
                }),
                ..Permissions::default()
            });
            let mut rt = Runtime::new(s, render, (440.0, 300.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
            rt.frame(0.01);
            assert!(rt.state.shell.visible(1));
            rt.update(|_, tx| tx.focus("segment1", true));
            rt.frame(0.02);
            let press = |rt: &mut Runtime<State>, at, key| {
                let event = KeyEvent {
                    key,
                    mods: Mods::default(),
                };
                rt.key(event.clone());
                rt.key_up(event);
                rt.frame(at);
            };
            press(&mut rt, 0.03, Key::Left);
            assert!(
                rt.elements()
                    .iter()
                    .any(|element| element.focused && element.key.as_deref() == Some("segment0"))
            );
            press(&mut rt, 0.04, Key::Right);
            press(&mut rt, 0.05, Key::Left);
            assert!(!rt.state.status_permissions.writing());
            http.quiet().await;
            press(&mut rt, 0.06, activation);
            let put = request(&http, "PUT").await;
            assert_eq!(put.body, json!({"mode":"autonomous"}));
            put.reply(200, json!({"mode":"autonomous"})).await;
            http.quiet().await;
        }
    });
}

#[test]
fn clicking_permission_segment_switches_between_autonomous_and_supervised() {
    use rune::{Env, Runtime};

    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || col().full_width().children(view(s)))
        })
    }

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_child".into();
        let mut s = crate::init();
        s.show_chat();
        s.status_permissions = Box::new(Permissions {
            backend: Some(backend),
            visible: true,
            online: true,
            expanded: true,
            confirmed: Some(Snapshot {
                mode: Mode::Autonomous,
                root: None,
            }),
            ..Permissions::default()
        });

        let mut rt = Runtime::new(s, render, (320.0, 220.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
        rt.frame(0.01);
        assert!(rt.state.shell.visible(1));
        let supervised = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("segment1"))
            .expect("Supervised segment");
        let [x, y, w, h] = supervised.target;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.02);
        assert_eq!(
            rt.state
                .status_permissions
                .write
                .as_ref()
                .map(|(mode, _)| *mode),
            Some(Mode::Supervised)
        );
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"supervised"}));
        put.reply(200, json!({"mode":"supervised"})).await;

        rt.update(|s, _| {
            s.status_permissions.write = None;
            s.status_permissions.confirmed = Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            });
        });
        rt.frame(0.03);
        let autonomous = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("segment0"))
            .expect("Autonomous segment");
        let [x, y, w, h] = autonomous.target;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.04);
        assert_eq!(
            rt.state
                .status_permissions
                .write
                .as_ref()
                .map(|(mode, _)| *mode),
            Some(Mode::Autonomous)
        );
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"autonomous"}));
        put.reply(200, json!({"mode":"autonomous"})).await;
    });
}

#[test]
fn reload_button_stays_disabled_while_write_is_in_flight() {
    use rune::{Env, Runtime};

    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || {
                col()
                    .full_width()
                    .children(s.status_permissions.confirmation(&s.input_scope))
            })
        })
    }

    let mut s = crate::init();
    let (_tx, reply) = bounded(1);
    s.status_permissions = Box::new(Permissions {
        backend: Some(platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap()),
        online: true,
        revalidating: true,
        dirty: false,
        write: Some((Mode::Supervised, reply)),
        ..Permissions::default()
    });
    let mut rt = Runtime::new(s, render, (320.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let reload = rt
        .elements()
        .into_iter()
        .find(|el| el.text.as_deref() == Some("Reload permissions"))
        .expect("Reload permissions button");
    assert!(
        !reload.focusable,
        "Reload permissions must be disabled while a PUT write is still in flight"
    );
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string().contains("\"disabled\""),
        "Reload permissions accessibility node must report disabled: {tree}"
    );
    let [x, y, w, h] = reload.target;
    rt.pointer_down(x + w * 0.5, y + h * 0.5);
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(0.02);
    assert!(
        !rt.state.status_permissions.dirty,
        "clicking disabled Reload permissions must not mark dirty while write is in flight"
    );
}
