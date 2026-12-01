use super::{close_from_menu, minimize, new_window, reload_view, toggle_full_screen};
use crate::{State, platform::Desktop};
use rune::{Chord, ChordKey, ChordMod, KeyEvent, KeyPlatform, Tx};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    NewWindow,
    Close,
    Minimize,
    Reload,
    ForceReload,
    ResetZoom,
    ZoomIn,
    ZoomOut,
    FullScreen,
}

fn key_platform(desktop: Desktop) -> KeyPlatform {
    match desktop {
        Desktop::Windows => KeyPlatform::Windows,
        Desktop::Mac => KeyPlatform::Mac,
        Desktop::Linux => KeyPlatform::Linux,
    }
}

impl Action {
    fn chord(self, desktop: Desktop) -> Option<Chord> {
        use ChordMod::{Alt, Ctrl, Primary, Shift};
        let primary = |c| Chord::new(ChordKey::Char(c)).with(Primary);
        Some(match (desktop, self) {
            (
                Desktop::Windows,
                Self::NewWindow | Self::Reload | Self::ForceReload | Self::Close | Self::Minimize,
            )
            | (Desktop::Linux, Self::Minimize) => return None,
            (_, Self::Undo) => primary('z'),
            (Desktop::Mac, Self::Redo) => primary('z').with(Shift),
            (_, Self::Redo) => primary('y'),
            (_, Self::Cut) => primary('x'),
            (_, Self::Copy) => primary('c'),
            (_, Self::Paste) => primary('v'),
            (_, Self::SelectAll) => primary('a'),
            // Shift+Mod+N is Rune's configurable default for New Conversation.
            (_, Self::NewWindow) => primary('n').with(Alt),
            // Mod+W remains Close Project Tab.
            (_, Self::Close) => primary('w').with(Alt),
            (_, Self::Minimize) => primary('m'),
            (_, Self::Reload) => primary('r'),
            (_, Self::ForceReload) => primary('r').with(Shift),
            (_, Self::ResetZoom) => primary('0'),
            (_, Self::ZoomIn) => primary('+'),
            (_, Self::ZoomOut) => primary('-'),
            (Desktop::Mac, Self::FullScreen) => primary('f').with(Ctrl),
            (_, Self::FullScreen) => Chord::new(ChordKey::Function(11)),
        })
    }

    pub(super) fn hint(self, desktop: Desktop) -> Option<String> {
        self.chord(desktop)
            .map(|key| key.label_on(key_platform(desktop)))
    }

    fn matches(self, desktop: Desktop, event: &KeyEvent, tx: &Tx) -> bool {
        self.chord(desktop)
            .is_some_and(|key| key.matches_tx_on(event, tx, key_platform(desktop)))
    }
}

#[test]
fn keyboard_routes_match_each_targets_displayed_chords() {
    use rune::{Key, Mods};
    let press = |key, mods| KeyEvent { key, mods };
    let cmd = Mods {
        logo: true,
        ..Mods::default()
    };
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let ctrl_cmd = Mods {
        ctrl: true,
        logo: true,
        ..Mods::default()
    };
    for (desktop, primary, wrong, full_screen) in [
        (Desktop::Mac, cmd, ctrl, press(Key::Command('f'), ctrl_cmd)),
        (
            Desktop::Linux,
            ctrl,
            cmd,
            press(Key::Function(11), Mods::default()),
        ),
    ] {
        let matches = |action: Action, event| {
            action
                .chord(desktop)
                .unwrap()
                .matches_on(&event, key_platform(desktop))
        };
        assert!(matches(Action::FullScreen, full_screen));
        assert!(!matches(
            Action::FullScreen,
            press(Key::Command('f'), primary)
        ));
        assert!(matches(Action::Reload, press(Key::Command('r'), primary)));
        assert!(!matches(Action::Reload, press(Key::Command('r'), wrong)));
        let shifted = Mods {
            shift: true,
            ..primary
        };
        assert!(matches(
            Action::ForceReload,
            press(Key::Command('r'), shifted)
        ));
        let alt = Mods {
            alt: true,
            ..primary
        };
        assert!(matches(Action::NewWindow, press(Key::Command('n'), alt)));
        assert!(matches(Action::Close, press(Key::Command('w'), alt)));
        assert!(!matches(Action::Close, press(Key::Command('w'), primary)));
        assert!(!matches(
            Action::NewWindow,
            press(Key::Command('n'), shifted)
        ));
    }
}

pub(super) fn dispatch(desktop: Desktop, s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Text editing and zoom shortcuts already have owners.
    let actions = [
        Action::NewWindow,
        Action::Close,
        Action::Minimize,
        Action::Reload,
        Action::ForceReload,
        Action::FullScreen,
    ];
    let Some(action) = actions
        .into_iter()
        .find(|action| action.matches(desktop, event, tx))
    else {
        return false;
    };
    if !tx.key_repeat() {
        match action {
            Action::NewWindow => new_window(s, tx),
            Action::Close => close_from_menu(s, tx),
            Action::Minimize => minimize(s, tx),
            Action::Reload => reload_view(s, false, tx),
            Action::ForceReload => reload_view(s, true, tx),
            Action::FullScreen => toggle_full_screen(tx),
            _ => {}
        }
    }
    true
}
