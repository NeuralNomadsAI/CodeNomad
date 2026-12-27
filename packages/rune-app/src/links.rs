//! Link helpers shared by the transcript and the file reader.

mod external;
mod scoped;

use crate::{State, preview, strings};
use rune::Tx;
use rune_theme_codenomad::markdown::{self, LinkClick};

pub(crate) use external::{open_external, openable_http};
pub(crate) use scoped::{
    decode, is_windows_drive, local_file_url_path, non_file, resolve, resolve_scoped,
    trim_trailing_slashes,
};

/// Read the preference on activation: a rendered message can outlive a settings change.
pub(crate) fn external_click(s: &State, tx: &Tx) -> Option<bool> {
    let alternate = match markdown::link_click(tx) {
        LinkClick::Plain => false,
        LinkClick::Alternate => true,
        LinkClick::Other => return None,
    };
    Some(s.settings.shared.borrow().open_links_externally() != alternate)
}

pub(crate) enum Kind {
    Web { preview: bool },
    File,
    RemoteFile,
}

impl Kind {
    pub(crate) fn web(s: &State) -> Self {
        Self::Web {
            preview: link_page(s).is_some(),
        }
    }

    pub(crate) fn outside_label(&self) -> &'static str {
        match self {
            Self::Web { .. } => "markdown.link.openBrowser",
            Self::File => "instanceShell.filesShell.actions.openDefault",
            Self::RemoteFile if cfg!(target_arch = "wasm32") => "markdown.link.downloadCopy",
            Self::RemoteFile => "markdown.link.openCopy",
        }
    }
}

fn link_page(s: &State) -> Option<preview::PreviewKey> {
    if cfg!(target_os = "ios") || preview::active_backend(s).is_none() {
        return None;
    }
    preview::active_page(s)
}

pub(crate) fn open_url(s: &mut State, href: &str, external: bool, tx: &mut Tx) {
    if !external
        && let Some(url) = openable_http(href)
        && let Some(page) = link_page(s)
    {
        preview::open_session_preview(s, &page.session, &page.tab, Some(&url), tx);
    } else {
        open_external(href, tx);
    }
}

pub(crate) fn context(
    locale: &'static str,
    current: impl Fn(&State) -> bool + Clone + 'static,
    kind: fn(&State, &str) -> Option<Kind>,
    follow: fn(&mut State, &str, bool, &mut Tx),
) -> impl Fn(&mut State, &str, (f32, f32), &mut Tx) {
    let look = rune_theme_codenomad::layout::popup_menu_look();
    move |s, href, point, tx| {
        if !current(s) {
            return;
        }
        let Some(kind) = kind(s, href) else { return };
        let (inside, outside, copy) = strings::with_locale(locale, || {
            use strings::t;
            let outside = t(kind.outside_label());
            let inside = (!matches!(kind, Kind::Web { preview: false }))
                .then(|| t("markdown.link.openPreview"));
            (inside, outside, t("remoteControl.pairing.copy"))
        });
        let link = openable_http(href).unwrap_or_else(|| href.trim().to_owned());
        let current = current.clone();
        markdown::link_menu(
            tx,
            point,
            inside,
            outside,
            copy,
            look.clone(),
            move |s: &mut State, picked, tx| {
                if !current(s) {
                    return;
                }
                match picked {
                    Some("preview") => follow(s, &link, false, tx),
                    Some("open") => follow(s, &link, true, tx),
                    Some("copy-link") => {
                        crate::clipboard_epoch::note_clipboard_write();
                        tx.copy(link.as_str());
                    }
                    _ => {}
                }
            },
        );
    }
}
