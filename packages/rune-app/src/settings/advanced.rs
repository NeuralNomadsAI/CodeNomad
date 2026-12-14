use super::Preferences;
use crate::platform::Desktop;
use crate::strings::t;
use rune::{El, col};
use rune_theme_codenomad::{Space, info_trigger, layout::Layout, settings as chrome};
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
}

impl Toggle {
    const ALL: [Self; 7] = [
        Self::EmptySessions,
        Self::UnseenSubagents,
        Self::SecondLaunch,
        Self::ProviderBalance,
        Self::Whitespace,
        Self::RespectGitignore,
        Self::LongReplies,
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
        }
    }

    pub fn default_value(self) -> bool {
        !matches!(
            self,
            Self::SecondLaunch | Self::ProviderBalance | Self::RespectGitignore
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

pub(super) fn view<S: 'static>(
    prefs: &Preferences,
    native: bool,
    help_open: Option<Toggle>,
    info: fn(&mut S, Toggle),
    toggle: fn(&mut S, Toggle, bool),
    retry: fn(&mut S),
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
                    .map(|choice| {
                        let (title, help) = choice.labels();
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

#[cfg(test)]
#[test]
fn advanced_rows_place_info_tip_beside_title_in_both_themes() {
    struct Harness {
        dark: bool,
        prefs: Preferences,
        open: Option<Toggle>,
    }
    for dark in [false, true] {
        let mut prefs = Preferences::default();
        prefs.fixture();
        let mut rt = rune::Runtime::new(
            Harness {
                dark,
                prefs,
                open: None,
            },
            |s, cx| {
                rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                    crate::strings::with_locale("en", || {
                        view(
                            &s.prefs,
                            true,
                            s.open,
                            |s: &mut Harness, choice| {
                                s.open = (s.open != Some(choice)).then_some(choice)
                            },
                            |_: &mut Harness, _, _| {},
                            |_: &mut Harness| {},
                        )
                    })
                })
            },
            (720.0, 560.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.02);
        let help = rt
            .find("advanced-help-autoCleanupBlankSessions")
            .expect("info tip positioned");
        let switch = rt
            .find("advanced-switch-autoCleanupBlankSessions")
            .expect("switch positioned");
        assert!(
            help.0 < switch.0,
            "dark={dark}: expected info tip ({help:?}) to sit left of switch ({switch:?})"
        );
        assert!(
            (help.1 - switch.1).abs() < 24.0,
            "dark={dark}: expected info tip ({help:?}) on the same row as switch ({switch:?})"
        );
    }
}
