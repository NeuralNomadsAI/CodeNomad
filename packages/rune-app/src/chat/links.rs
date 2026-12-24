use crate::{
    State,
    links::{open_external, openable_http},
};
use rune::Tx;
use std::rc::Rc;

pub(in crate::chat) mod bare_paths;
mod project;
pub(crate) use project::display_path;
pub(super) use project::{native_file, open_native};

#[cfg(any(test, feature = "test-support"))]
pub(crate) const SAMPLE: &str = "[IPv4](http://127.0.0.1:8123/view?a=1#top) · \
    [IPv6](https://[::1]:8123/view?a=1#top) · [Name](http://localhost:8123/view?a=1#top)\n\n\
    Bare http://localhost:8123/bare · [Ordinary](https://127.0.0.1.example.org/)";

pub(crate) fn on_open(scope: Rc<()>) -> impl Fn(&mut State, &str, &mut Tx) {
    move |s, href, tx| {
        if s.current_scope(&scope) {
            open(s, href, tx);
        }
    }
}

pub(crate) fn on_menu(
    scope: Rc<()>,
    locale: &'static str,
) -> impl Fn(&mut State, &str, (f32, f32), &mut Tx) {
    let look = rune_theme_codenomad::layout::popup_menu_look();
    move |s, href, press, tx| {
        if s.current_scope(&scope) && !super::selection::open_menu(s, press, locale, &look, tx) {
            menu(href, press, &scope, locale, look.clone(), tx);
        }
    }
}

/// A Direct thread's links open web and mail addresses only: a file link would resolve in the
/// main window's session rather than the thread's.
pub(crate) fn on_open_external(scope: Rc<()>) -> impl Fn(&mut State, &str, &mut Tx) {
    use rune_theme_codenomad::markdown::{LinkClick, link_click};
    move |s, href, tx| {
        if s.current_scope(&scope) && link_click(tx) != LinkClick::Other {
            open_external(href, tx);
        }
    }
}

/// Their menu, which leaves the transcript's selection alone.
pub(crate) fn on_menu_external(
    scope: Rc<()>,
    locale: &'static str,
) -> impl Fn(&mut State, &str, (f32, f32), &mut Tx) {
    let look = rune_theme_codenomad::layout::popup_menu_look();
    move |s, href, press, tx| {
        if s.current_scope(&scope) {
            menu(href, press, &scope, locale, look.clone(), tx);
        }
    }
}

pub(crate) fn help(href: &str) -> Option<String> {
    help_for_origin(href, crate::platform::web_origin().as_deref())
}

pub(crate) fn help_stamp(s: &State) -> (bool, Option<(String, String)>) {
    (project::can_open_local_paths(s), project::scope_dirs(s))
}

pub(crate) fn help_for(
    s: &State,
    locale: &'static str,
) -> impl Fn(&str) -> Option<String> + 'static {
    let (local_enabled, scope) = help_stamp(s);
    move |href| {
        crate::strings::with_locale(locale, || {
            help(href).or_else(|| {
                let scope_refs = scope
                    .as_ref()
                    .map(|(native, host)| (native.as_str(), host.as_str()));
                project::help_for_scope(href, local_enabled, scope_refs)
            })
        })
    }
}

fn help_for_origin(href: &str, origin: Option<&str>) -> Option<String> {
    (openable_http(href).is_some()
        && codenomad_client::http::is_loopback_http_url(href)
        && origin.is_some_and(|base| !codenomad_client::http::is_loopback_http_url(base)))
    .then(|| crate::strings::t("markdown.link.loopbackOnHost").into())
}

fn menu(
    href: &str,
    point: (f32, f32),
    scope: &Rc<()>,
    locale: &'static str,
    look: rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut Tx,
) {
    use crate::strings::{t, with_locale};
    let Some(url) = openable_http(href) else {
        return;
    };
    let (open, copy, help) = with_locale(locale, || {
        (
            t("remoteAccess.address.open"),
            t("remoteControl.pairing.copy"),
            help(href),
        )
    });
    let scope = scope.clone();
    rune_theme_codenomad::markdown::link_menu(
        tx,
        point,
        open,
        copy,
        help,
        look,
        move |s: &mut State, picked, tx| {
            if s.current_scope(&scope) {
                match picked {
                    Some("open") => {
                        let _ = tx.open_url(&url);
                    }
                    Some("copy-link") => {
                        s.transcript_display.children.cancel_copy();
                        tx.copy(url.as_str());
                    }
                    _ => {}
                }
            }
        },
    );
}

pub(super) fn open(s: &mut State, href: &str, tx: &mut Tx) {
    use rune_theme_codenomad::markdown::{LinkClick, link_click};
    let external = match link_click(tx) {
        LinkClick::Plain => false,
        LinkClick::External => true,
        LinkClick::Other => return,
    };
    if !project::open(s, href, external) {
        open_external(href, tx);
    }
}

#[cfg(test)]
#[test]
fn loopback_help_applies_only_to_loopback_links_on_remote_origins() {
    let expected =
        crate::strings::with_locale("en", || crate::strings::t("markdown.link.loopbackOnHost"));
    crate::strings::with_locale("en", || {
        assert_eq!(
            help_for_origin(
                " http://127.0.0.1:8123/view ",
                Some("https://code.example.test")
            )
            .as_deref(),
            Some(expected)
        );
        assert_eq!(
            help_for_origin("https://[::1]:8123/view", Some("https://code.example.test"))
                .as_deref(),
            Some(expected)
        );
        for omitted in [
            "https://127.0.0.1.example.org/",
            "http://alice:demo@localhost:8123/",
            "http://127.0.0.1:8123/%ZZ",
            "http://127.0.0.1:8123/%00",
        ] {
            assert!(
                help_for_origin(omitted, Some("https://code.example.test")).is_none(),
                "{omitted:?}"
            );
        }
        assert!(
            help_for_origin("http://127.0.0.1:8123/view", Some("http://127.0.0.1:4173")).is_none()
        );
        assert!(help_for_origin("http://127.0.0.1:8123/view", None).is_none());
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn native_transcript_dispatches_link_and_context_actions_without_a_window() {
    use rune::{Env, Runtime};
    const SOURCE: &str = "[IPv4](http://127.0.0.1:8123/view?a=1#top) · \
        [IPv6](https://[::1]:8123/view?a=1#top) · [Name](http://localhost:8123/view?a=1#top)\n\n\
        Bare http://localhost:8123/bare · [Ordinary](https://127.0.0.1.example.org/)\n\n\
        [Creds](http://alice:demo@localhost:8123/) · [Mail](mailto:local@example.org)";
    assert!(SOURCE.starts_with(SAMPLE));
    let mut rt = Runtime::new(
        crate::init(),
        |s, _| {
            crate::strings::with_locale("fr", || {
                super::document::prose(s, "", "links".into(), SOURCE, false)
            })
        },
        (800.0, 360.0),
        Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    assert!(rt.take_url_requests().is_empty());
    for url in [
        "http://127.0.0.1:8123/view?a=1#top",
        "https://[::1]:8123/view?a=1#top",
        "http://localhost:8123/view?a=1#top",
        "http://localhost:8123/bare",
    ] {
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|node| node.role == "link" && node.key.as_deref() == Some(url))
            .unwrap_or_else(|| panic!("missing accessible link {url}"))
            .rect;
        let (x, y) = ((x + w / 2.0) as f32, (y + h / 2.0) as f32);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(rt.take_url_requests(), [url]);
        for choice in [None, Some("copy-link"), Some("open")] {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            rt.frame(0.02);
            let menu = rt.popup_menu().expect("missing link context menu");
            assert!(menu.find("link-help").is_none());
            assert_eq!(menu.find("open").map(|item| item.title()), Some("Ouvrir"));
            assert_eq!(
                menu.find("copy-link").map(|item| item.title()),
                Some("Copier le lien")
            );
            rt.resolve_popup(choice).unwrap();
            if choice == Some("copy-link") {
                assert_eq!(
                    clipboard.text().as_ref().map(|value| value.as_str()),
                    Some(url)
                );
            }
            assert_eq!(
                rt.take_url_requests(),
                if choice == Some("open") {
                    vec![url]
                } else {
                    vec![]
                }
            );
        }
    }
    let creds = "http://alice:demo@localhost:8123/";
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .find(|node| node.role == "link" && node.key.as_deref() == Some(creds))
        .expect("missing credential link")
        .rect;
    let (x, y) = ((x + w / 2.0) as f32, (y + h / 2.0) as f32);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.take_url_requests().is_empty());
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.02);
    assert!(rt.popup_menu().is_none());

    let mail = "mailto:local@example.org";
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .find(|node| node.role == "link" && node.key.as_deref() == Some(mail))
        .expect("missing mailto link")
        .rect;
    let (x, y) = ((x + w / 2.0) as f32, (y + h / 2.0) as f32);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.take_url_requests(), [mail]);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.02);
    assert!(rt.popup_menu().is_none());
}
