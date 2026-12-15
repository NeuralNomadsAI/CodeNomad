use super::*;

struct Fielded {
    panel: Panel,
    fields: Fields,
}

#[test]
fn clicking_another_panel_field_moves_keyboard_input() {
    let panel = Panel::with_fields::<Fielded>(
        "form",
        Sources::single(
            r#"
            const ui = require("@rune/ui");
            const values = {};
            function field(key) {
                return ui.field({ key, label: key, rows: 1, value: values[key] || "",
                    onChange(event) { values[key] = event.text; } });
            }
            module.exports = {
                render() { return ui.col({ gap: 8 }, [field("first"), field("second")]); },
                result() { return values.first + ":" + values.second; },
            };
            "#,
        ),
        &[Permission::SessionContext],
        Context::default(),
        Rc::new(Lent::default()),
        |s: &mut Fielded| &mut s.fields,
    );
    let mut rt = Runtime::new(
        Fielded {
            panel,
            fields: Fields::default(),
        },
        |s: &Fielded, cx: &mut Cx<Fielded>| {
            rune_theme_codenomad::layout::render(cx, |_| {
                s.panel.script().render_uncached::<Fielded>("render", true)
            })
        },
        (240.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|s, now, tx| {
        s.panel.sync_fields(&mut s.fields);
        s.panel.script().poll(now, tx)
    });
    rt.frame(0.0);
    for (key, text) in [("first", "1"), ("second", "2")] {
        let [left, top, width, height] = rt
            .elements()
            .into_iter()
            .find(|e| e.label.as_deref() == Some(key))
            .expect("visible field")
            .rect;
        let (x, y) = (left + width / 2.0, top + height / 2.0);
        // A pointer press can redraw the panel before the next host poll.
        let poll = rt.poll.take();
        rt.pointer_down(x, y);
        rt.frame(0.0);
        rt.poll = poll;
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(text.into()),
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
    }
    let result = rt.state.panel.script().query("result", []).unwrap();
    assert_eq!(result.as_str(), Some("1:2"));
}

#[test]
fn a_field_shows_its_value_reports_each_edit_and_keeps_the_caret_when_echoed() {
    let panel = Panel::with_fields::<Fielded>(
        "notes",
        Sources::single(
            r#"
            const ui = require("@rune/ui");
            let text = "Hi";
            const seen = [];
            module.exports = {
                render() {
                    return ui.field({ key: "note", value: text, label: "Note",
                        onChange(event) { text = event.text; seen.push(event.text); } });
                },
                seen() { return seen.join("|"); },
                replace() { text = "Fresh"; },
            };
            "#,
        ),
        &[Permission::SessionContext],
        Context::default(),
        Rc::new(Lent::default()),
        |s: &mut Fielded| &mut s.fields,
    );
    let mut rt = Runtime::new(
        Fielded {
            panel,
            fields: Fields::default(),
        },
        |s: &Fielded, cx: &mut Cx<Fielded>| {
            rune_theme_codenomad::layout::render(cx, |cx| s.panel.script().view(cx))
        },
        (240.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(|s, now, tx| {
        s.panel.sync_fields(&mut s.fields);
        s.panel.script().poll(now, tx)
    });
    rt.frame(0.0);
    assert!(rt.accessibility_json().to_string().contains("Hi"));
    let (x, y) = rt.find("input").expect("the field is drawn");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    for typed in ["!", "?"] {
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(typed.into()),
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
    }
    let seen = rt.state.panel.script().query("seen", []).unwrap();
    assert_eq!(
        seen.as_str(),
        Some("Hi!|Hi!?"),
        "each edit reaches the script"
    );
    let held = &rt.state.fields.0[&("notes".to_owned(), "note".to_owned())];
    assert_eq!(
        (held.edit.text.as_str(), held.edit.focus),
        ("Hi!?", 4),
        "the echo keeps the caret"
    );

    rt.update(|s, _| s.panel.script().call("replace", []).unwrap());
    rt.frame(0.0);
    rt.frame(0.0);
    assert!(
        rt.accessibility_json().to_string().contains("Fresh"),
        "a new value replaces the text"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("s".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.0);
    let held = rt.state.fields.0[&("notes".to_owned(), "note".to_owned())]
        .edit
        .text
        .clone();
    assert!(held.len() == 6 && held.contains("Fresh"), "{held}");
    let seen = rt.state.panel.script().query("seen", []).unwrap();
    let expected = format!("Hi!|Hi!?|{held}");
    assert_eq!(
        seen.as_str(),
        Some(expected.as_str()),
        "typing goes on after a replacement"
    );
}
