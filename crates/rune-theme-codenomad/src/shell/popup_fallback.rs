//! Native OS context-menu fallback drawn in the window on platforms without native pop-ups
//! (Linux, phones, headless tests), backed directly by `rune_kit::Menu::from_popup_menu`.
pub use rune::PopupMenuRequest;
use rune::{El, Tx};

/// Adds `request` to `layer` with the app's kit, above raised surfaces, while Rune still waits for
/// its answer (`open`, from `Cx::popup_menu_fallback_open`), kept inside the part of a phone screen
/// the system bars and keyboard leave free. A pick or dismissal runs `close`, then answers the
/// runtime with the picked id or `None`.
pub fn popup_fallback<S: 'static>(
    open: bool,
    request: Option<&PopupMenuRequest>,
    close: fn(&mut S),
    layer: &mut Vec<El>,
) {
    let Some(request) = request.filter(|_| open) else {
        return;
    };
    let mut menu = Vec::new();
    let _ = rune_kit::Menu::from_popup_menu(
        "popup-fallback",
        request,
        move |s: &mut S, picked, tx: &mut Tx| {
            close(s);
            tx.resolve_popup_menu(picked);
        },
    )
    .boundary(crate::layout::SAFE_AREA_CONTENT)
    .build(&crate::kit(crate::layout::dark()), &mut menu);
    layer.extend(menu.into_iter().map(El::raise));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::layout::{self, editor_menu, headless_popup_runtime, popup_menu_look};
    use rune::rune_json::Value;
    use rune::{AppSpec, Cx, Env, Key, KeyEvent, Mods, PopupItem, PopupMenu, col};

    #[derive(Default)]
    struct FallbackApp {
        popup: Option<PopupMenuRequest>,
        picks: Vec<Option<String>>,
    }

    fn view(s: &FallbackApp, cx: &mut Cx<FallbackApp>) -> El {
        layout::render(cx, |cx| {
            let mut layer = Vec::new();
            popup_fallback(
                cx.popup_menu_fallback_open(),
                s.popup.as_ref(),
                |s: &mut FallbackApp| s.popup = None,
                &mut layer,
            );
            layout::with_overlays(col().w_full().h_full().key("canvas"), layer)
        })
    }

    fn runtime() -> rune::Runtime<FallbackApp> {
        let mut rt = headless_popup_runtime(
            AppSpec::new(
                "popup-fallback-test",
                (480.0, 320.0),
                FallbackApp::default,
                view,
            ),
            |s: &mut FallbackApp, req: PopupMenuRequest, _| s.popup = Some(req),
            (480.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node.get("key").and_then(Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn has_state(node: &Value, state: &str) -> bool {
        node.get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
    }

    fn focused_key(rt: &rune::Runtime<FallbackApp>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
    }

    fn key(rt: &mut rune::Runtime<FallbackApp>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
    }

    #[test]
    fn editor_menu_respects_platform_entries_disabled_state_and_single_pick() {
        let mut rt = runtime();
        let look = popup_menu_look();
        let expected_look = look.clone();
        rt.update(move |_, tx| {
            editor_menu(
                tx,
                (40.0, 40.0),
                false,
                look,
                |s: &mut FallbackApp, picked, _| {
                    s.picks.push(picked.map(str::to_owned));
                },
            );
        });
        rt.frame(0.016);

        let req = rt.state.popup.as_ref().expect("fallback popup request");
        assert!(expected_look.matches(req.menu()));

        let a11y = rt.accessibility_json();
        let menu = find_a11y(&a11y, "popup-fallback-menu").expect("menu in AT");
        assert_eq!(menu["role"], "menu");
        let cut = find_a11y(&a11y, "popup-fallback-item-cut").expect("cut item");
        assert!(has_state(cut, "disabled"));
        let paste = find_a11y(&a11y, "popup-fallback-item-paste").expect("paste item");
        assert!(!has_state(paste, "disabled"));
        assert_eq!(
            find_a11y(&a11y, "popup-fallback-item-select-all").is_some(),
            !cfg!(target_os = "macos")
        );

        // Clicking disabled item keeps menu open and delivers nothing.
        if let Some((x, y)) = rt.find("popup-fallback-item-cut") {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        }
        assert!(rt.state.popup.is_some());
        assert!(rt.state.picks.is_empty());

        // Clicking enabled item fires once and closes the menu.
        let (x, y) = rt.find("popup-fallback-item-paste").expect("paste bounds");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert!(rt.state.popup.is_none());
        assert_eq!(rt.state.picks, [Some("paste".into())]);
    }

    #[test]
    fn popup_fallback_handles_checked_shortcut_submenu_focus_return_and_escape() {
        let mut rt = runtime();
        rt.update(|_, tx| {
            let menu = PopupMenu::new()
                .item(PopupItem::new("copy", "Copy").key_equivalent("mod+c".parse().unwrap()))
                .item(PopupItem::new("disabled", "Disabled").enabled(false))
                .item(PopupItem::new("wrap", "Word Wrap").checked(true))
                .separator()
                .submenu(
                    "Export",
                    PopupMenu::new()
                        .item(PopupItem::new("pdf", "PDF"))
                        .item(PopupItem::new("png", "PNG")),
                );
            tx.popup_menu(menu, (40.0, 40.0), |s: &mut FallbackApp, picked, _| {
                s.picks.push(picked.map(str::to_owned));
            });
        });
        rt.frame(0.016);

        let a11y = rt.accessibility_json();
        let copy = find_a11y(&a11y, "popup-fallback-item-copy").expect("copy item");
        assert!(
            copy.get("shortcut")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            "shortcut hint must surface in AT: {copy}"
        );
        let wrap = find_a11y(&a11y, "popup-fallback-item-wrap").expect("wrap item");
        assert_eq!(wrap["role"], "menu-item-check-box");
        assert!(has_state(wrap, "checked"));
        let disabled = find_a11y(&a11y, "popup-fallback-item-disabled").expect("disabled item");
        assert!(has_state(disabled, "disabled"));

        // Focus submenu row (index 4 after separator), open via Right, close via Escape returning
        // focus to the submenu row, then Escape again to dismiss root menu with None.
        rt.update(|_, tx| tx.focus("popup-fallback-sub-4", true));
        rt.frame(0.016);
        key(&mut rt, Key::Right);
        rt.frame(0.016);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("popup-fallback-item-pdf"),
            "Right on submenu row must open submenu and focus first child"
        );
        key(&mut rt, Key::Escape);
        rt.frame(0.016);
        assert!(
            rt.find("popup-fallback-item-pdf").is_none(),
            "first Escape must close only the submenu"
        );
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("popup-fallback-sub-4"),
            "closing submenu must return focus to parent submenu row"
        );
        assert!(rt.state.popup.is_some());

        key(&mut rt, Key::Escape);
        rt.frame(0.016);
        assert!(rt.state.popup.is_none());
        assert_eq!(rt.state.picks, [None]);
    }
}
