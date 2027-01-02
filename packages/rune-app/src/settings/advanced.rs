use super::{Preferences, tab_server::Slot};
use crate::platform::Desktop;
use crate::strings::t;
use rune::{El, col};
use rune_theme_codenomad::{Space, info_trigger, layout::Layout, settings as chrome};
use std::{cell::RefCell, rc::Rc};
pub(super) mod environment;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Toggle {
    EmptySessions,
    UnseenSubagents,
    SecondLaunch,
    ProviderBalance,
    Whitespace,
    RespectGitignore,
    LongReplies,
    RegionalSettings,
}

impl Toggle {
    const ALL: [Self; 8] = [
        Self::EmptySessions,
        Self::UnseenSubagents,
        Self::SecondLaunch,
        Self::ProviderBalance,
        Self::Whitespace,
        Self::RespectGitignore,
        Self::LongReplies,
        Self::RegionalSettings,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::EmptySessions => "autoCleanupBlankSessions",
            Self::UnseenSubagents => "keepUnseenSubagentIdleStatus",
            Self::SecondLaunch => "focusExistingWindowOnSecondLaunch",
            Self::ProviderBalance => "showProviderUsageCreditBalance",
            Self::Whitespace => "hideDiffWhitespaceChanges",
            Self::RespectGitignore => "respectGitignore",
            Self::LongReplies => "holdLongAssistantReplies",
            Self::RegionalSettings => "useSystemRegionalSettings",
        }
    }

    pub fn default_value(self) -> bool {
        !matches!(
            self,
            Self::SecondLaunch
                | Self::ProviderBalance
                | Self::RespectGitignore
                | Self::RegionalSettings
        )
    }

    pub fn supported(self) -> bool {
        self.supported_on(Desktop::CURRENT)
    }

    fn supported_on(self, desktop: Option<Desktop>) -> bool {
        self != Self::SecondLaunch || desktop.is_some()
    }

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::EmptySessions => (
                "settings.behavior.autoCleanup.title",
                "settings.behavior.autoCleanup.subtitle",
            ),
            Self::UnseenSubagents => (
                "settings.behavior.keepUnseenSubagentIdle.title",
                "settings.behavior.keepUnseenSubagentIdle.subtitle",
            ),
            Self::SecondLaunch => (
                "settings.behavior.focusExistingWindowOnSecondLaunch.title",
                "settings.behavior.focusExistingWindowOnSecondLaunch.subtitle",
            ),
            Self::ProviderBalance => (
                "settings.behavior.providerUsageCreditBalance.title",
                "settings.behavior.providerUsageCreditBalance.subtitle",
            ),
            Self::Whitespace => (
                "advancedSettings.hideDiffWhitespace.title",
                "advancedSettings.hideDiffWhitespace.subtitle",
            ),
            Self::RespectGitignore => (
                "advancedSettings.respectGitignore.title",
                "advancedSettings.respectGitignore.subtitle",
            ),
            Self::LongReplies => (
                "settings.behavior.holdLongAssistantReplies.title",
                "settings.behavior.holdLongAssistantReplies.subtitle",
            ),
            Self::RegionalSettings => (
                "settings.behavior.useSystemRegionalSettings.title",
                "settings.behavior.useSystemRegionalSettings.subtitle",
            ),
        }
    }
}

#[test]
fn second_launch_is_supported_on_desktop_and_defaults_to_opening_a_window() {
    for os in ["windows", "macos", "linux"] {
        assert!(Toggle::SecondLaunch.supported_on(Desktop::for_os(os)));
    }
    for os in ["android", "ios", "unknown"] {
        assert!(!Toggle::SecondLaunch.supported_on(Desktop::for_os(os)));
    }
    assert!(!Toggle::SecondLaunch.default_value());
}

#[test]
fn regional_settings_is_supported_everywhere_and_defaults_off() {
    for os in ["windows", "macos", "linux", "android", "ios", "unknown"] {
        assert!(Toggle::RegionalSettings.supported_on(Desktop::for_os(os)));
    }
    assert!(!Toggle::RegionalSettings.default_value());
}

/// The whole page: the toggles, with those the server applies and its environment variables below
/// the picker when there is one.
pub(super) fn page<S: 'static>(
    shared: &Rc<RefCell<Preferences>>,
    server: Slot,
    native: bool,
    help_open: Option<Toggle>,
    info: fn(&mut S, Toggle),
    environment: impl FnOnce(&Rc<RefCell<Preferences>>) -> El,
) -> Vec<El> {
    let split = server.split(shared);
    let toggles = |owner: &Rc<RefCell<Preferences>>, of_server: Option<bool>| {
        let (edit, again) = (owner.clone(), owner.clone());
        view(
            &owner.borrow(),
            native,
            help_open,
            of_server,
            info,
            move |_: &mut S, toggle, checked| {
                edit.borrow_mut().set_advanced_toggle(toggle, checked)
            },
            move |_: &mut S| again.borrow_mut().retry_advanced(),
        )
    };
    let mut cards = vec![toggles(shared, split.then_some(false))];
    cards.extend(server.selector);
    match server.prefs {
        Ok(owner) => {
            if split {
                cards.push(toggles(&owner, Some(true)));
            }
            cards.push(environment(&owner));
        }
        Err(status) => cards.push(status),
    }
    cards
}

/// `of_server` keeps only the toggles the server applies, or only this device's.
fn view<S: 'static>(
    prefs: &Preferences,
    native: bool,
    help_open: Option<Toggle>,
    of_server: Option<bool>,
    info: fn(&mut S, Toggle),
    toggle: impl Fn(&mut S, Toggle, bool) + Clone + 'static,
    retry: impl Fn(&mut S) + 'static,
) -> El {
    let read_failed = prefs.config_read_failed();
    chrome::card(
        col()
            .full_width()
            .separate(Space::Sm)
            .children((read_failed || prefs.advanced_failed()).then(|| {
                rune_theme_codenomad::feedback::retry_row(
                    t(if read_failed {
                        "rune.connect_error"
                    } else {
                        "settings.preferenceSaveFailed"
                    }),
                    rune_theme_codenomad::layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        retry,
                    ),
                )
            }))
            .child(chrome::divided_rows(
                Toggle::ALL
                    .into_iter()
                    .filter(|choice| native || *choice != Toggle::SecondLaunch)
                    .filter(|choice| {
                        // The server applies it to the files it lists and searches.
                        of_server
                            .is_none_or(|server| server == (*choice == Toggle::RespectGitignore))
                    })
                    .map(|choice| {
                        let (title, help) = choice.labels();
                        let toggle = toggle.clone();
                        let value = prefs.advanced_toggle(choice);
                        let checked = value.unwrap_or_else(|| choice.default_value());
                        let explanation = if !choice.supported() {
                            Some(t("advancedSettings.unavailable"))
                        } else if choice != Toggle::SecondLaunch
                            || Desktop::CURRENT == Some(Desktop::Windows)
                        {
                            Some(t(help))
                        } else {
                            None
                        };
                        let info = explanation.map(|text| {
                            info_trigger::tip(t(title), text, help_open == Some(choice), move |s| {
                                info(s, choice)
                            })
                            .key(format!("advanced-help-{}", choice.key()))
                        });
                        let checkbox = rune_theme_codenomad::selection_controls::Checkbox::cell(
                            t(title),
                            checked,
                        )
                        .disabled(
                            !choice.supported()
                                || !prefs.can_retry()
                                || read_failed
                                || value.is_none()
                                || prefs.advanced_pending(choice),
                        )
                        .on_toggle(move |s| toggle(s, choice, !checked))
                        .build()
                        .key(format!("advanced-switch-{}", choice.key()));
                        let checkbox = match explanation {
                            Some(text) => checkbox.description(text),
                            None => checkbox,
                        };
                        chrome::setting_row_with_info(t(title), info, checkbox)
                    }),
            )),
    )
}

#[cfg(test)]
#[test]
fn audit_prefs_advanced_offers_retry_when_config_read_fails() {
    let mut prefs = Preferences::default();
    prefs.backend = Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    prefs.fixture_config_read_failed(true);
    let mut rt = rune::Runtime::new(
        prefs,
        |prefs, cx| {
            chrome::render(cx, true, None, |_| {
                crate::strings::with_locale("en", || {
                    view(
                        prefs,
                        true,
                        None,
                        None,
                        |_, _| {},
                        |_, _, _| {},
                        Preferences::retry_advanced,
                    )
                })
            })
        },
        (720.0, 560.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let retry = crate::strings::with_locale("en", || t("sessionList.loadError.retry"));
    assert!(rt.accessibility_json().to_string().contains(retry));
}
