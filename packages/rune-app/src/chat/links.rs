use crate::{
    State,
    links::{self, Kind, openable_http},
};
use rune::Tx;
use std::rc::Rc;

pub(in crate::chat) mod bare_paths;
mod project;
pub(crate) use project::display_path;
pub(super) use project::native_file;

#[cfg(any(test, feature = "test-support"))]
pub(crate) const SAMPLE: &str = "[IPv4](http://127.0.0.1:8123/view?a=1#top) · \
    [IPv6](https://[::1]:8123/view?a=1#top) · [Name](http://localhost:8123/view?a=1#top)\n\n\
    Bare http://localhost:8123/bare · [Ordinary](https://127.0.0.1.example.org/)";

pub(crate) fn on_open(scope: Rc<()>) -> impl Fn(&mut State, &str, &mut Tx) {
    move |s, href, tx| {
        if s.current_scope(&scope)
            && let Some(external) = links::external_click(s, tx)
        {
            follow(s, href, external, tx);
        }
    }
}

fn kind(s: &State, href: &str) -> Option<Kind> {
    if let Some(url) = openable_http(href) {
        return Some(Kind::web(s, &url));
    }
    if crate::git::file_link_scope(s).is_none() {
        return None;
    }
    file_kind(href, project::can_open_local_paths(s))
}

pub(crate) fn file_kind(href: &str, local: bool) -> Option<Kind> {
    if project::project_link_path(href).is_none() && links::local_file_url_path(href).is_none() {
        return None;
    }
    Some(if local { Kind::File } else { Kind::RemoteFile })
}

pub(crate) fn on_menu(
    scope: Rc<()>,
    locale: &'static str,
) -> impl Fn(&mut State, &str, (f32, f32), &mut Tx) {
    let look = rune_theme_codenomad::layout::popup_menu_look();
    let owner = scope.clone();
    let menu = links::context(locale, move |s| s.current_scope(&owner), kind, follow);
    move |s, href, press, tx| {
        if s.current_scope(&scope) && !super::selection::open_menu(s, press, locale, &look, tx) {
            menu(s, href, press, tx);
        }
    }
}

pub(crate) fn follow(s: &mut State, href: &str, external: bool, tx: &mut Tx) {
    if !project::open(s, href, external) {
        links::open_url(s, href, external, tx);
    }
}

/// A patch heading already has a literal path. Escape it for resolution only,
/// so Copy link still gives the user the original filename.
fn follow_card(s: &mut State, target: &str, external: bool, tx: &mut Tx) {
    if openable_http(target).is_some() {
        links::open_url(s, target, external, tx);
    } else {
        project::open(s, &project::literal(target), external);
    }
}

pub(super) fn button(
    s: &State,
    target: String,
    button: rune_theme_codenomad::button::Button<State>,
) -> rune::El {
    let scope = s.input_scope.clone();
    let current = move |s: &State| s.current_scope(&scope);
    let menu = links::context(
        crate::strings::locale(),
        current.clone(),
        |s, target| {
            if let Some(url) = openable_http(target) {
                Some(Kind::web(s, &url))
            } else {
                kind(s, &project::literal(target))
            }
        },
        follow_card,
    );
    let target = Rc::<str>::from(target);
    let link = target.clone();
    let activate = move |s: &mut State, tx: &mut Tx| {
        if current(s)
            && let Some(external) = links::external_click(s, tx)
        {
            follow_card(s, &link, external, tx);
        }
    };
    button
        .on_press_tx(activate.clone())
        .build()
        .on_middle_press(activate)
        .on_secondary_press(move |s, p, tx| menu(s, &target, (p.x, p.y), tx))
}

pub(crate) fn help_stamp(s: &State) -> (bool, bool, Option<(String, String)>) {
    (
        project::can_open_local_paths(s),
        s.settings.shared.borrow().open_links_externally(),
        project::scope_dirs(s),
    )
}

pub(crate) fn help_for(
    s: &State,
    locale: &'static str,
) -> impl Fn(&str) -> Option<String> + 'static {
    let (local_enabled, external, scope) = help_stamp(s);
    move |href| {
        crate::strings::with_locale(locale, || {
            let scope_refs = scope
                .as_ref()
                .map(|(native, host)| (native.as_str(), host.as_str()));
            project::help_for_scope(href, local_enabled, scope_refs, external)
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn web_links_honor_the_current_preference_and_explicit_menu_target() {
    use rune::{Env, Runtime};
    use serde_json::json;
    crate::platform::block_on(async {
        let mut s = crate::init();
        crate::settings::fixture_config(&mut s, "http://127.0.0.1:9/", json!({}));
        let mut rt = Runtime::new(
            s,
            |s, _| super::document::prose(s, "", "links".into(), SAMPLE, false),
            (800.0, 360.0),
            Env::new(false, 1.0),
        );
        let url = "https://127.0.0.1.example.org/";
        rt.click(url);
        let key = crate::preview::active_page(&rt.state).unwrap();
        assert_eq!(rt.state.preview.sessions[&key].target_url, url);
        assert!(rt.take_url_requests().is_empty());
        let (x, y) = rt.find(url).unwrap();
        rune_theme_codenomad::markdown::middle_click(&mut rt, x, y);
        rt.frame(0.02);
        assert_eq!(rt.take_url_requests(), [url]);
        crate::settings::fixture_transcript(&mut rt.state, json!({"openLinksExternally": true}));
        // The next primary click is a separate gesture after changing Settings.
        rt.frame(1.0);
        rt.click(url);
        assert_eq!(rt.take_url_requests(), [url]);
        let other = "http://localhost:8123/bare";
        let (x, y) = rt.find(other).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.02);
        rt.resolve_popup(Some("preview")).unwrap();
        assert_eq!(rt.state.preview.sessions[&key].target_url, other);
        assert!(rt.take_url_requests().is_empty());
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
            assert!(menu.find("preview").is_none(), "no connected conversation");
            assert_eq!(
                menu.find("open").map(|item| item.title()),
                Some("Ouvrir dans le navigateur")
            );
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
