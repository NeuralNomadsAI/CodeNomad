use super::{Preferences, catalog, record, reserved};
use crate::strings::t;
use rune::{El, Key, TextEdit, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    search_field::SearchField,
    settings as chrome,
};
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc};

type Access<S> = fn(&mut S) -> Option<(&mut bool, &mut Capture)>;

#[derive(Default)]
pub(in crate::settings) struct Capture {
    target: Option<String>,
    refused: bool,
    announced: Option<&'static str>,
}

impl Capture {
    pub fn target(&self, recording: bool) -> Option<&str> {
        self.target.as_deref().filter(|_| recording)
    }

    pub fn poll(&mut self, recording: &mut bool, prefs: &Preferences, tx: &mut rune::Tx) -> bool {
        let ended = *recording && tx.focused() != self.target.as_deref();
        if ended {
            *recording = false;
            self.refused = false;
        }
        if !prefs.shortcuts_pending()
            && let Some(id) = self.announced.take()
        {
            #[cfg(target_arch = "wasm32")]
            if !prefs.shortcut_failed(Some(id))
                && let Some(row) = catalog::rows(prefs, "")
                    .into_iter()
                    .find(|row| row.id == id)
                && !row.conflicts.is_empty()
            {
                let warnings: Vec<_> = row
                    .conflicts
                    .iter()
                    .map(|(key, names)| conflict(key, names))
                    .collect();
                layout::announce_polite(tx, warnings.join(" · "));
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = id;
        }
        ended
    }
}

pub(in crate::settings) fn view<S: 'static>(
    shared: &Rc<RefCell<Preferences>>,
    filter: &TextEdit,
    filter_edit: fn(&mut S) -> &mut TextEdit,
    recording: bool,
    capture: &Capture,
    access: Access<S>,
) -> El {
    let prefs = shared.borrow();
    let locked = !prefs.config_loaded() || prefs.shortcuts_pending();
    let failed = prefs.config_read_failed() || prefs.shortcuts_failed();
    let row_locked = locked || prefs.resetting_shortcuts();
    let mut rows = catalog::rows(&prefs, &filter.text);
    rows.sort_by_key(|row| !row.active);
    let reset = shared.clone();
    let retry = shared.clone();
    let mut view = col()
        .full_width()
        .separate(Space::Sm)
        .children(crate::platform::keyboard::name().map(|name| {
            text(format!("{}: {name}", t("hotkeys.layout")))
                .text_role(TextRole::Small)
                .wrap()
        }))
        .child(chrome::input_action_row(
            SearchField::boxed(
                layout::hinted_field(filter, t("hotkeys.filter"))
                    .label(t("hotkeys.filter"))
                    .input_mode(rune::InputMode::Search)
                    .autofill(rune::Autofill::Off)
                    .on_edit(filter_edit)
                    .on_change(move |s: &mut S, _| {
                        if let Some((recording, capture)) = access(s) {
                            *recording = false;
                            capture.refused = false;
                        }
                    })
                    .on_key(move |s: &mut S, event, tx| {
                        if event.key == Key::Escape
                            && event.mods == rune::Mods::default()
                            && !filter_edit(s).text.is_empty()
                        {
                            if !tx.key_repeat() {
                                *filter_edit(s) = TextEdit::new("");
                                if let Some((recording, capture)) = access(s) {
                                    *recording = false;
                                    capture.refused = false;
                                }
                                tx.focus("hotkey-filter", tx.focus_visible());
                            }
                            return true;
                        }
                        false
                    }),
                "hotkey-filter",
            )
            .clear_button(
                !filter.text.is_empty(),
                t("sessionList.status.clear"),
                move |s: &mut S, tx| {
                    *filter_edit(s) = TextEdit::new("");
                    if let Some((recording, capture)) = access(s) {
                        *recording = false;
                        capture.refused = false;
                    }
                    tx.focus("hotkey-filter", tx.focus_visible());
                },
            )
            .build(),
            chrome::secondary_action(t("hotkeys.resetAll"), locked, move |s: &mut S| {
                if let Some((recording, capture)) = access(s) {
                    *recording = false;
                    capture.refused = false;
                    reset.borrow_mut().reset_shortcuts();
                }
            })
            .key("hotkey-reset-all"),
        ))
        .children(
            prefs
                .shortcut_failed(None)
                .then(|| rune_theme_codenomad::feedback::inline_error(t("hotkeys.saveFailed"))),
        )
        .children(failed.then(|| {
            layout::action_row().child(layout::button(
                t("sessionList.loadError.retry"),
                !prefs.can_retry(),
                move |_: &mut S| retry.borrow_mut().retry_shortcuts(),
            ))
        }));
    if rows.is_empty() {
        view = view.child(
            text(t("hotkeys.noResults"))
                .text_role(TextRole::Small)
                .role("status"),
        );
    }
    view.children(rows.into_iter().map(|row| {
        let failed = prefs.shortcut_failed(Some(row.id));
        row_view(
            row,
            shared,
            capture.target(recording),
            capture.refused,
            row_locked,
            failed,
            access,
        )
    }))
}

fn row_view<S: 'static>(
    row: catalog::Row,
    shared: &Rc<RefCell<Preferences>>,
    recording: Option<&str>,
    refused: bool,
    locked: bool,
    failed: bool,
    access: Access<S>,
) -> El {
    let id = row.id;
    let row_text_input_scope = matches!(row.scope, "composer" | "search");
    let edit_key = format!("settings-{id}-edit");
    let disabled = locked || !row.active;
    let editing = recording == Some(edit_key.as_str()) && !disabled;
    let prefs = shared.clone();
    // Pinned `rune-kit` (`51bc5b5`) `ShortcutRecorder` / `rune_headless::ShortcutRecorder` cannot
    // replace this editor: it captures only `PhysicalInput` -> OS global `Shortcut`
    // (`rune-headless/src/shortcut.rs:199-249, 588`) without logical `KeyEvent` / `tx.key_base()`
    // layout mapping or Web/composer-scope reserved checks (`reserved.rs`), clears on `Backspace`
    // (`shortcut.rs:236-238`), captures `Tab` instead of moving focus (`shortcut.rs:231-246`), and
    // hardcodes English placeholders/errors (`shortcut_recorder.rs:103-132`). Mirror its WAI-ARIA
    // name/value/pressed/invalid semantics (`shortcut.rs:405-431`) and immediate focus-loss cancel
    // (`shortcut.rs:201-206`) on the existing capture button instead.
    let action_label = t("hotkeys.captureFor").replace("{action}", &row.label);
    let a11y_value = if editing {
        t("hotkeys.capture")
    } else if row.binding.is_empty() {
        t("hotkeys.empty")
    } else {
        row.binding.as_str()
    };
    let press_key = edit_key.clone();
    let focus_key = edit_key.clone();
    let key_target = edit_key.clone();
    let mut edit = layout::button_tx(
        t(if editing {
            "hotkeys.capture"
        } else {
            "hotkeys.edit"
        }),
        disabled,
        move |s: &mut S, tx| {
            if let Some((recording, capture)) = access(s) {
                *recording = !*recording || capture.target.as_deref() != Some(press_key.as_str());
                capture.target = Some(press_key.clone());
                capture.refused = false;
                if *recording {
                    tx.focus(&press_key, true);
                }
            }
        },
    )
    .key(edit_key)
    .label(action_label)
    .a11y_value(a11y_value)
    .checked(editing)
    .invalid(editing && refused)
    .on_focus_change(move |s: &mut S, focused, _| {
        if !focused
            && let Some((recording, capture)) = access(s)
            && capture.target.as_deref() == Some(focus_key.as_str())
        {
            *recording = false;
            capture.refused = false;
        }
    })
    .on_key(move |s: &mut S, event, tx| {
        let Some((recording, capture)) = access(s) else {
            return false;
        };
        if disabled
            || !*recording
            || capture.target.as_deref() != Some(key_target.as_str())
            || tx.focused() != Some(key_target.as_str())
        {
            return false;
        }
        if tx.key_repeat() {
            return true;
        }
        if event.key == Key::Escape {
            *recording = false;
            capture.refused = false;
        } else if event.key == Key::Tab
            && !event.mods.ctrl
            && !event.mods.alt
            && !event.mods.logo
            && !event.mods.cmd
        {
            *recording = false;
            capture.refused = false;
            return false;
        } else if reserved::blocks_recording(event, tx.key_base(), row_text_input_scope) {
            capture.refused = true;
            #[cfg(target_arch = "wasm32")]
            layout::announce_alert(tx, t("hotkeys.reserved"));
        } else if let Some(binding) = record(event, tx) {
            *recording = false;
            capture.refused = false;
            capture.announced = Some(id);
            prefs.borrow_mut().stage_shortcut(id, binding);
        }
        true
    });
    if editing && refused {
        edit = edit.description(t("hotkeys.reserved"));
    }
    let mutate = |value: Value| {
        let prefs = shared.clone();
        move |s: &mut S| {
            if let Some((recording, capture)) = access(s) {
                *recording = false;
                capture.refused = false;
                capture.announced = Some(id);
                prefs.borrow_mut().stage_shortcut(id, value.clone());
            }
        }
    };
    let warnings: Vec<_> = row
        .conflicts
        .iter()
        .map(|(key, names)| conflict(key, names))
        .collect();
    let mut extra: Vec<El> = warnings
        .iter()
        .map(|message| {
            text(message)
                .text_role(TextRole::Small)
                .role("status")
                .wrap()
        })
        .collect();
    if editing && refused {
        extra.push(rune_theme_codenomad::feedback::inline_error(t(
            "hotkeys.reserved",
        )));
    }
    if failed {
        extra.push(rune_theme_codenomad::feedback::inline_error(t(
            "hotkeys.saveFailed",
        )));
    }
    let actions = if row.active {
        vec![
            edit,
            layout::button(
                t("hotkeys.reset"),
                disabled || !row.overridden,
                mutate(Value::Null),
            ),
        ]
    } else {
        Vec::new()
    };
    let (description, help) = if !row.active {
        let why = t("hotkeys.unavailable");
        let description = if warnings.is_empty() {
            why.to_owned()
        } else {
            format!("{why} · {}", warnings.join(" · "))
        };
        (Some(description), Some(why))
    } else if !warnings.is_empty() {
        (Some(warnings.join(" · ")), None)
    } else {
        (None, None)
    };
    chrome::shortcut_row(
        format!("shortcut-{id}"),
        &row.label,
        &row.binding,
        t("hotkeys.empty"),
        t("hotkeys.clear"),
        !row.active || disabled || row.binding.is_empty(),
        mutate(json!([])),
        actions,
        extra,
        description,
        help,
    )
}

fn conflict(key: &str, names: &str) -> String {
    t("hotkeys.conflict")
        .replace("{shortcut}", key)
        .replace("{actions}", names)
}

#[cfg(test)]
#[test]
fn hotkey_filter_escape_clears_query() {
    struct Harness {
        shared: Rc<RefCell<Preferences>>,
        filter: TextEdit,
        recording: bool,
        capture: Capture,
    }
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
    }
    let mut rt = rune::Runtime::new(
        Harness {
            shared,
            filter: TextEdit::default(),
            recording: false,
            capture: Capture::default(),
        },
        |s, cx| {
            rune_theme_codenomad::settings::render(cx, true, None, |_| {
                crate::strings::with_locale("en", || {
                    view(
                        &s.shared,
                        &s.filter,
                        |s: &mut Harness| &mut s.filter,
                        s.recording,
                        &s.capture,
                        |s: &mut Harness| Some((&mut s.recording, &mut s.capture)),
                    )
                })
            })
        },
        (720.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    rt.update(|s, tx| {
        s.filter = TextEdit::new("send");
        tx.focus("hotkey-filter", true);
    });
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(
        rt.state.filter.text.is_empty(),
        "Escape inside non-empty hotkey-filter must clear the query"
    );
}

#[cfg(test)]
#[test]
fn shortcut_capture_exposes_a11y_handles_reserved_escape_tab_and_focus_loss() {
    fn find<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| find(child, key))
    }

    fn has_state(node: &Value, state: &str) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == state))
    }

    struct Harness {
        shared: Rc<RefCell<Preferences>>,
        filter: TextEdit,
        recording: bool,
        capture: Capture,
    }
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture();
        prefs.fixture_locale("en");
        prefs.fixture_shortcuts(serde_json::json!({}));
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = rune::Runtime::new(
        Harness {
            shared,
            filter: TextEdit::new("Save file"),
            recording: false,
            capture: Capture::default(),
        },
        |s, cx| {
            rune_theme_codenomad::settings::render(cx, true, None, |_| {
                crate::strings::with_locale("en", || {
                    view(
                        &s.shared,
                        &s.filter,
                        |s: &mut Harness| &mut s.filter,
                        s.recording,
                        &s.capture,
                        |s: &mut Harness| Some((&mut s.recording, &mut s.capture)),
                    )
                })
            })
        },
        (720.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let edit_btn = find(&tree, "settings-file-save-edit").expect("save edit button");
    assert_eq!(edit_btn["role"], "button");
    assert_eq!(edit_btn["name"], "Shortcut for Save file");
    assert!(has_state(edit_btn, "unchecked"), "{edit_btn}");
    assert!(!has_state(edit_btn, "invalid"), "{edit_btn}");
    let initial_value = edit_btn["value"].as_str().unwrap_or_default().to_owned();
    assert!(!initial_value.is_empty());

    let click_save_edit = |rt: &mut rune::Runtime<Harness>| {
        let (x, y) = rt
            .find("settings-file-save-edit")
            .expect("save edit coords");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
    };

    // Entering capture toggles pressed state and announces recording value.
    click_save_edit(&mut rt);
    assert!(rt.state.recording);
    let tree = rt.accessibility_json();
    let edit_btn = find(&tree, "settings-file-save-edit").unwrap();
    assert!(has_state(edit_btn, "checked"), "{edit_btn}");
    assert_eq!(edit_btn["value"], "Press a key combination");

    // Reserved shortcut (F6) keeps recording active, marks invalid, and renders an alert.
    rt.key(rune::KeyEvent {
        key: Key::Function(6),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.recording);
    assert!(rt.state.capture.refused);
    assert!(!rt.state.shared.borrow().shortcuts_pending());
    let tree = rt.accessibility_json();
    let edit_btn = find(&tree, "settings-file-save-edit").unwrap();
    assert!(has_state(edit_btn, "invalid"), "{edit_btn}");
    assert!(edit_btn["description"].as_str().is_some());
    assert!(tree.to_string().contains("\"role\":\"alert\""), "{tree}");

    // Escape cancels capture, clears refusal, and preserves the existing shortcut.
    rt.key(rune::KeyEvent {
        key: Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.recording);
    assert!(!rt.state.capture.refused);
    assert!(!rt.state.shared.borrow().shortcuts_pending());
    let tree = rt.accessibility_json();
    let edit_btn = find(&tree, "settings-file-save-edit").unwrap();
    assert_eq!(edit_btn["value"].as_str(), Some(initial_value.as_str()));

    // Tab exits capture and allows focus to leave without trapping.
    click_save_edit(&mut rt);
    assert!(rt.state.recording);
    rt.key(rune::KeyEvent {
        key: Key::Tab,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.recording);
    assert!(!rt.state.capture.refused);

    // Moving focus away cancels capture immediately via on_focus_change (without polling).
    click_save_edit(&mut rt);
    assert!(rt.state.recording);
    rt.update(|_, tx| tx.focus("hotkey-filter", true));
    rt.frame(0.02);
    assert!(!rt.state.recording);
    assert!(!rt.state.capture.refused);
}
