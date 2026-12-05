//! CodeNomad shared dismissal control. The theme owns every visual decision.
use rune::{El, Tx};

#[derive(Default)]
pub struct WindowCloseState {
    hovered: bool,
}

pub fn close_button<S: 'static>(
    state: &WindowCloseState,
    key: &str,
    dark: bool,
    label: Option<&str>,
    lens: fn(&mut S) -> &mut WindowCloseState,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    scoped_close_button(state, key, dark, label, move |s| Some(lens(s)), on_close)
}

pub fn scoped_close_button<S: 'static>(
    state: &WindowCloseState,
    key: &str,
    dark: bool,
    label: Option<&str>,
    lens: impl Fn(&mut S) -> Option<&mut WindowCloseState> + 'static,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let label = label.unwrap_or(crate::strings::t("toastHistory.close"));
    let on_close = std::rc::Rc::new(on_close);
    let on_enter = on_close.clone();
    rune_theme_codenomad::window_control::close_button(dark, state.hovered)
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .on_hover_change(move |s: &mut S, hovered, _| {
            if let Some(state) = lens(s) {
                state.hovered = hovered;
            }
        })
        // Preserve HTML's Shift+Enter and held-Enter activation, plus unmodified Space.
        .on_key(move |s: &mut S, event, tx| {
            let enter = event.key == rune::Key::Enter
                && !event.mods.cmd
                && !event.mods.ctrl
                && !event.mods.alt
                && !event.mods.logo;
            if enter {
                on_enter(s, tx);
                return true;
            }
            if matches!(&event.key, rune::Key::Text(ch) if ch == " ")
                && event.mods == rune::Mods::default()
            {
                if !tx.key_repeat() {
                    on_enter(s, tx);
                }
                return true;
            }
            false
        })
        .on_press_tx(move |s: &mut S, tx| on_close(s, tx))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[derive(Default)]
    struct App {
        close: WindowCloseState,
        closed: usize,
    }

    #[test]
    fn close_button_activates_on_enter_and_space_without_duplicate_description() {
        let mut rt = Runtime::new(
            App::default(),
            |s, _| {
                close_button(
                    &s.close,
                    "win-close",
                    true,
                    Some("Close window"),
                    |s: &mut App| &mut s.close,
                    |s: &mut App, _| s.closed += 1,
                )
            },
            (120.0, 60.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let el = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("win-close"))
            .expect("close button mounted");
        assert_eq!(el.label.as_deref(), Some("Close window"));
        assert_eq!(
            el.description.as_deref(),
            None,
            "close button must not duplicate label as description"
        );

        rt.update(|_, tx| tx.focus("win-close", true));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.closed, 1, "Space must activate close button");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.closed, 2, "Enter must activate close button");
    }
}
