mod history;
pub mod sidebar;
pub mod worktrees;
pub use history::{
    DateGroup, Filter, HistoryAction, HistoryChrome, HistoryItem, Variant, actions_toolbar,
    empty_state, filter_bar, group_section, history, history_item, is_mobile_viewport,
};
pub use rune_kit::headless::toast::{
    ToastEntry, ToastEvent, ToastPage, ToastStack, ToastTimer, VISIBLE as VISIBLE_TOASTS,
};

use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, Key, KeyEvent, LiveRegion, Mods, ScrollSpec, Tx, col, row, text};

pub const ANCHOR: &str = "notification-history-toggle";

pub fn bell<S: 'static>(
    label: &str,
    unread: Option<(String, String)>,
    open: bool,
    touch: bool,
    skip_tab: bool,
    compact: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::tabs::badged_bar_action(
        &super::icons::BELL,
        label,
        ANCHOR,
        "notification-bell-badge",
        unread,
        open,
        touch,
        skip_tab,
        compact,
        invoke,
    )
}

fn title(title: &str) -> El {
    text(title)
        .text_role(TextRole::Button)
        .wrap_anywhere()
        .max_lines(2)
}

/// Configuration for a transient toast card rendered through [`rune_kit::headless::Toast`].
pub struct ToastCard<'a> {
    pub key: String,
    pub variant: Variant,
    pub title: &'a str,
    pub body: &'a str,
    pub toolbar: El,
    pub bubble_height: Option<f32>,
    pub skip_tab: bool,
}

/// Web neutralizes the mirrored card's own live region so `Tx::announce`'s pre-mounted regions
/// remain the single active live source; native hosts keep the card's AccessKit live region.
const CARD_LIVE_OVERRIDE: Option<LiveRegion> = if cfg!(target_arch = "wasm32") {
    Some(LiveRegion::Off)
} else {
    None
};

/// Announces a toast message through `Tx::announce` using [`Variant::live_region`],
/// the single urgency mapping shared with [`toast`].
pub fn announce(tx: &mut Tx, variant: Variant, message: impl Into<String>) {
    tx.announce(message, variant.live_region());
}

/// Renders a square-cornered `surface-overlay` toast card backed by [`rune_kit::headless::Toast`].
///
/// Card role and urgency follow [`Variant::live_region`] (`role="alert"` for `Error`,
/// `role="status"` for other variants). On Web, the card sets `aria-live="off"` so `Tx::announce`
/// owns live announcements without changing the card's role, label, description, actions, or focus.
pub fn toast<S: 'static>(card: ToastCard<'_>, on_escape: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    toast_with_live(card, CARD_LIVE_OVERRIDE, on_escape)
}

fn toast_with_live<S: 'static>(
    card: ToastCard<'_>,
    live_override: Option<LiveRegion>,
    on_escape: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let accent = match card.variant {
        Variant::Info => t.color("accent-primary"),
        Variant::Success => t.color("status-success"),
        Variant::Warning => t.color("status-warning"),
        Variant::Error => t.color("status-error"),
    };
    let body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .child(title(card.title))
        .child(if let Some(height) = card.bubble_height {
            col()
                .key("notification-text")
                .focusable(true)
                .tab_index(if card.skip_tab { -1 } else { 0 })
                .max_h((height * 0.15).max(32.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(text(card.body).wrap_anywhere())
                .hover_scrollbar()
        } else {
            text(card.body).wrap_anywhere()
        })
        .child(card.toolbar);
    let mut content = row()
        .full_width()
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(rune::el().w(3.0).fill(accent).a11y_hidden())
        .child(body);
    for sh in t.shadows("scroll-elevation-shadow") {
        content = content.shadow(sh.y, sh.blur, sh.color);
    }

    let mut builder = match card.variant.live_region() {
        LiveRegion::Assertive => rune_kit::headless::Toast::alert(card.key),
        LiveRegion::Polite | LiveRegion::Off => rune_kit::headless::Toast::new(card.key),
    };
    if let Some(live) = live_override {
        builder = builder.live_region(live);
    }
    if card.title.trim().is_empty() {
        builder = builder.label(card.body);
    } else {
        builder = builder.label(card.title).description(card.body);
    }
    builder
        .content(content)
        .build()
        .on_key(move |s: &mut S, event: &KeyEvent, tx: &mut Tx| {
            if event.key == Key::Escape && event.mods == Mods::default() && !tx.key_repeat() {
                on_escape(s, tx);
                true
            } else {
                false
            }
        })
}

/// Renders the floating top-right toast landmark region backed by
/// [`rune_kit::headless::ToastRegion`].
pub fn toast_region<S: 'static>(
    key: &str,
    label: &str,
    cards: impl IntoIterator<Item = El>,
    viewport: f32,
    on_hover_change: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_focus_within_change: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let inset = t.space(Space::Sm).px();
    rune_kit::headless::ToastRegion::new()
        .key(key)
        .label(label)
        .pin(None, Some(inset), Some(inset), None)
        .gap(t.space(Space::Sm).px())
        .toasts(cards)
        .on_hover_change(on_hover_change)
        .on_focus_within_change(on_focus_within_change)
        .build()
        .w(viewport.min(320.0))
        .raise()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    fn find_a11y<'a>(
        v: &'a rune::rune_json::Value,
        key: &str,
    ) -> Option<&'a rune::rune_json::Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn has_state(node: &rune::rune_json::Value, state: &str) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|item| item == state))
    }

    #[test]
    fn toast_region_exposes_region_landmark_and_variant_politeness() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let info = toast::<()>(
                ToastCard {
                    key: "notification-info".into(),
                    variant: Variant::Info,
                    title: "Saved",
                    body: "Configuration written",
                    toolbar: layout::action_row(),
                    bubble_height: Some(480.0),
                    skip_tab: false,
                },
                |_, _| {},
            );
            let error = toast::<()>(
                ToastCard {
                    key: "notification-error".into(),
                    variant: Variant::Error,
                    title: "Write failed",
                    body: "Disk full",
                    toolbar: layout::action_row(),
                    bubble_height: Some(480.0),
                    skip_tab: false,
                },
                |_, _| {},
            );
            let blank = toast::<()>(
                ToastCard {
                    key: "notification-blank".into(),
                    variant: Variant::Info,
                    title: "   ",
                    body: "Body only",
                    toolbar: layout::action_row(),
                    bubble_height: Some(480.0),
                    skip_tab: false,
                },
                |_, _| {},
            );
            let region = toast_region::<()>(
                "notification-bubbles",
                "Notifications",
                [info, error, blank],
                640.0,
                |_, _, _| {},
                |_, _, _| {},
            );
            layout::with_overlays(col().w_full().h_full(), vec![region])
        }

        let mut rt = Runtime::new((), view, (640.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let region = find_a11y(&tree, "notification-bubbles").expect("toast region landmark");
        assert_eq!(region["role"], "region");
        assert_eq!(region["name"], "Notifications");

        let info = find_a11y(&tree, "notification-info").expect("info toast");
        assert_eq!(info["role"], "status");
        assert_eq!(info["name"], "Saved");
        assert_eq!(info["description"], "Configuration written");
        assert!(has_state(info, "live-polite"));
        assert!(!has_state(info, "live-assertive"));

        let error = find_a11y(&tree, "notification-error").expect("error toast");
        assert_eq!(error["role"], "alert");
        assert_eq!(error["name"], "Write failed");
        assert_eq!(error["description"], "Disk full");
        assert!(has_state(error, "live-assertive"));
        assert!(!has_state(error, "live-polite"));

        let blank = find_a11y(&tree, "notification-blank").expect("blank-title toast");
        assert_eq!(blank["role"], "status");
        assert_eq!(blank["name"], "Body only");
        assert!(blank["description"].is_null());
        assert!(has_state(blank, "live-polite"));
    }

    #[test]
    fn toast_region_hover_focus_and_escape_or_close_dismiss_work() {
        #[derive(Default)]
        struct App {
            open: bool,
            hovered: bool,
            focused_within: bool,
        }

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let mut overlays = Vec::new();
            if s.open {
                let toolbar = layout::action_row().child(
                    layout::button_tx("Close", false, |s: &mut App, tx| {
                        s.open = false;
                        tx.instant();
                    })
                    .key("notification-dismiss-1"),
                );
                let card = toast(
                    ToastCard {
                        key: "notification-1".into(),
                        variant: Variant::Info,
                        title: "Notice",
                        body: "Details",
                        toolbar,
                        bubble_height: Some(480.0),
                        skip_tab: false,
                    },
                    |s: &mut App, tx| {
                        s.open = false;
                        tx.instant();
                    },
                );
                overlays.push(toast_region(
                    "notification-bubbles",
                    "Notifications",
                    [card],
                    640.0,
                    |s: &mut App, over, tx| {
                        s.hovered = over;
                        tx.live_only();
                    },
                    |s: &mut App, inside, tx| {
                        s.focused_within = inside;
                        tx.live_only();
                    },
                ));
            }
            layout::with_overlays(col().w_full().h_full(), overlays)
        }

        let mut rt = Runtime::new(
            App {
                open: true,
                ..App::default()
            },
            view,
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("notification-1"))
            .expect("toast card")
            .rect;
        rt.pointer_move(rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.hovered);

        rt.pointer_move(20.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.hovered);

        rt.update(|_, tx| tx.focus("notification-dismiss-1", true));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.focused_within);

        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(escape.clone());
        rt.key_up(escape);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.open);
        assert!(rt.find("notification-bubbles").is_none());

        // Re-open and dismiss via the Close action button.
        rt.update(|s, _| s.open = true);
        rt.frame(1.0 / 60.0);
        let (x, y) = rt.find("notification-dismiss-1").expect("close button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.open);
    }

    #[test]
    fn toast_escape_is_focus_scoped_and_dismisses_only_focused_toast() {
        struct App {
            older_open: bool,
            newer_open: bool,
            outside_escapes: usize,
        }

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let mut cards = Vec::new();
            if s.newer_open {
                let toolbar = layout::action_row().child(
                    layout::button_tx("Close", false, |s: &mut App, tx| {
                        s.newer_open = false;
                        tx.instant();
                    })
                    .key("notification-dismiss-newer"),
                );
                cards.push(toast(
                    ToastCard {
                        key: "notification-newer".into(),
                        variant: Variant::Info,
                        title: "Newer",
                        body: "Newest notice",
                        toolbar,
                        bubble_height: Some(480.0),
                        skip_tab: false,
                    },
                    |s: &mut App, tx| {
                        s.newer_open = false;
                        tx.instant();
                    },
                ));
            }
            if s.older_open {
                let toolbar = layout::action_row().child(
                    layout::button_tx("Close", false, |s: &mut App, tx| {
                        s.older_open = false;
                        tx.instant();
                    })
                    .key("notification-dismiss-older"),
                );
                cards.push(toast(
                    ToastCard {
                        key: "notification-older".into(),
                        variant: Variant::Info,
                        title: "Older",
                        body: "Older notice",
                        toolbar,
                        bubble_height: Some(480.0),
                        skip_tab: false,
                    },
                    |s: &mut App, tx| {
                        s.older_open = false;
                        tx.instant();
                    },
                ));
            }
            let outside = layout::button_tx("Outside", false, |_: &mut App, _| {})
                .key("outside-button")
                .on_key(|s: &mut App, event: &KeyEvent, _| {
                    if event.key == Key::Escape && event.mods == Mods::default() {
                        s.outside_escapes += 1;
                        true
                    } else {
                        false
                    }
                });
            let overlays = if cards.is_empty() {
                Vec::new()
            } else {
                vec![toast_region::<App>(
                    "notification-bubbles",
                    "Notifications",
                    cards,
                    640.0,
                    |_, _, _| {},
                    |_, _, _| {},
                )]
            };
            layout::with_overlays(col().w_full().h_full().child(outside), overlays)
        }

        let mut rt = Runtime::new(
            App {
                older_open: true,
                newer_open: true,
                outside_escapes: 0,
            },
            view,
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };

        // Escape with no focus leaves both toasts open.
        rt.key(escape.clone());
        rt.key_up(escape.clone());
        rt.frame(1.0 / 60.0);
        assert!(rt.state.newer_open);
        assert!(rt.state.older_open);

        // Escape while focused outside the toasts reaches the outside element and leaves both toasts open.
        rt.update(|_, tx| tx.focus("outside-button", true));
        rt.frame(1.0 / 60.0);
        rt.key(escape.clone());
        rt.key_up(escape.clone());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.outside_escapes, 1);
        assert!(rt.state.newer_open);
        assert!(rt.state.older_open);

        // Escape while focused inside the newest toast dismisses only the newest toast.
        rt.update(|_, tx| tx.focus("notification-dismiss-newer", true));
        rt.frame(1.0 / 60.0);
        rt.key(escape.clone());
        rt.key_up(escape.clone());
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.newer_open);
        assert!(rt.state.older_open);

        // Escape while focused on the remaining toast's body text container dismisses it.
        rt.update(|_, tx| tx.focus("notification-text", true));
        rt.frame(1.0 / 60.0);
        rt.key(escape.clone());
        rt.key_up(escape);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.older_open);
    }

    #[test]
    fn variant_live_region_and_announce_share_urgency_mapping() {
        fn empty_view(_: &(), _: &mut Cx<()>) -> El {
            rune::el()
        }
        assert_eq!(Variant::Error.live_region(), LiveRegion::Assertive);
        assert_eq!(Variant::Info.live_region(), LiveRegion::Polite);
        assert_eq!(Variant::Success.live_region(), LiveRegion::Polite);
        assert_eq!(Variant::Warning.live_region(), LiveRegion::Polite);

        let mut rt = Runtime::new((), empty_view, (320.0, 200.0), Env::new(true, 1.0));
        rt.update(|_, tx| {
            announce(tx, Variant::Info, "Info notice");
            announce(tx, Variant::Error, "Error notice");
            announce(tx, Variant::Success, "Success notice");
            announce(tx, Variant::Warning, "Warning notice");
        });
        assert_eq!(
            rt.take_announcements(),
            vec![
                ("Error notice".to_owned(), LiveRegion::Assertive),
                ("Info notice".to_owned(), LiveRegion::Polite),
                ("Success notice".to_owned(), LiveRegion::Polite),
                ("Warning notice".to_owned(), LiveRegion::Polite),
            ]
        );
    }

    #[test]
    fn muted_web_toast_card_keeps_role_semantics_actions_and_focus_without_live_region() {
        #[derive(Default)]
        struct App {
            error_dismissed: bool,
        }

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let mut cards = vec![toast_with_live(
                ToastCard {
                    key: "notification-info".into(),
                    variant: Variant::Info,
                    title: "Saved",
                    body: "Configuration written",
                    toolbar: layout::action_row().child(
                        layout::button_tx("Close", false, |_: &mut App, _| {})
                            .key("notification-dismiss-info"),
                    ),
                    bubble_height: Some(480.0),
                    skip_tab: false,
                },
                Some(LiveRegion::Off),
                |_: &mut App, _| {},
            )];
            if !s.error_dismissed {
                cards.push(toast_with_live(
                    ToastCard {
                        key: "notification-error".into(),
                        variant: Variant::Error,
                        title: "Write failed",
                        body: "Disk full",
                        toolbar: layout::action_row().child(
                            layout::button_tx("Close", false, |s: &mut App, tx| {
                                s.error_dismissed = true;
                                tx.instant();
                            })
                            .key("notification-dismiss-error"),
                        ),
                        bubble_height: Some(480.0),
                        skip_tab: false,
                    },
                    Some(LiveRegion::Off),
                    |s: &mut App, tx| {
                        s.error_dismissed = true;
                        tx.instant();
                    },
                ));
            }
            let region = toast_region::<App>(
                "notification-bubbles",
                "Notifications",
                cards,
                640.0,
                |_, _, _| {},
                |_, _, _| {},
            );
            layout::with_overlays(col().w_full().h_full(), vec![region])
        }

        let mut rt = Runtime::new(App::default(), view, (640.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let info = find_a11y(&tree, "notification-info").expect("info toast");
        assert_eq!(info["role"], "status");
        assert_eq!(info["name"], "Saved");
        assert_eq!(info["description"], "Configuration written");
        assert!(!has_state(info, "live-polite"));
        assert!(!has_state(info, "live-assertive"));
        assert!(find_a11y(&tree, "notification-dismiss-info").is_some());

        let error = find_a11y(&tree, "notification-error").expect("error toast");
        assert_eq!(error["role"], "alert");
        assert_eq!(error["name"], "Write failed");
        assert_eq!(error["description"], "Disk full");
        assert!(!has_state(error, "live-assertive"));
        assert!(!has_state(error, "live-polite"));
        assert!(find_a11y(&tree, "notification-dismiss-error").is_some());

        let mirror: Vec<serde_json::Value> =
            serde_json::from_str(&rt.a11y_json()).expect("valid web mirror a11y json");
        assert!(
            mirror.iter().any(|item| item["o"] == "status"
                && item["t"] == "Saved"
                && item["d"] == "Configuration written"
                && item["lv"] == "off"),
            "{}",
            rt.a11y_json()
        );
        assert!(
            mirror.iter().any(|item| item["o"] == "alert"
                && item["t"] == "Write failed"
                && item["d"] == "Disk full"
                && item["lv"] == "off"),
            "{}",
            rt.a11y_json()
        );
        assert!(
            !mirror
                .iter()
                .any(|item| matches!(item["lv"].as_str(), Some("polite" | "assertive"))),
            "muted Web toast cards must expose no active live region: {}",
            rt.a11y_json()
        );

        rt.update(|_, tx| tx.focus("notification-dismiss-error", true));
        rt.frame(1.0 / 60.0);
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(escape.clone());
        rt.key_up(escape);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.error_dismissed);
    }
}
