//! The reader belongs to the project tab. Only its native window is shared between tabs.
use super::{
    Ui, html_preview,
    view::{self, AttachHooks},
};
use crate::{State, strings::t};
use rune::{Cx, El, Tx, WindowHandle};
use rune_theme_codenomad::{layout::Layout, shell::CloseResponse, web_preview};
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct Window {
    pub(super) handle: Option<WindowHandle>,
    attach: Option<AttachHooks>,
    pub(super) pending: Option<(Rc<()>, u64)>,
    shown: bool,
    pub(super) visible: bool,
    mount: u64,
    title_locale: Option<&'static str>,
}

pub(super) fn content(s: &State, cx: &mut Cx<State>) -> El {
    let Some(attach) = s.document_window.attach else {
        return rune::el();
    };
    if !showing(s) {
        return rune::el();
    }
    let locale = crate::settings::app_locale(s);
    let mount = s.document_window.mount;
    rune_theme_codenomad::shell::apply_zoom(cx, s.ui_zoom);
    crate::settings::render(s, cx, |_| {
        let mut root = rune::col()
            .key(format!("document-reader-mount-{mount}"))
            .full_width()
            .full_height()
            .child(view::in_shell(s, attach));
        if s.document_window.title_locale != Some(locale) {
            root = root.child(
                rune::el()
                    .key(format!("document-reader-title-{locale}"))
                    .on_layout_tx(move |s: &mut State, _, tx| {
                        s.document_window.title_locale = Some(locale);
                        tx.set_title(crate::strings::with_locale(locale, || {
                            t("filesPanel.viewer")
                        }));
                    }),
            );
        }
        root
    })
}

fn showing(s: &State) -> bool {
    !s.launcher_replaces_project()
        && s.files
            .as_ref()
            .is_some_and(|ui| ui.detached && ui.reader.target().is_some())
}

fn remount(ui: &mut Ui, detached: bool) {
    ui.document.restore_source_scroll();
    ui.presentation.rendered_scroll.retain_for_remount();
    ui.reader_width = None;
    ui.detached = detached;
}

pub(super) fn toggle(s: &mut State, attach: AttachHooks, detached: bool, tx: &mut Tx) {
    let Some(ui) = s.files.as_mut().filter(|ui| {
        ui.detached == detached
            && ui.reader.target().is_some()
            && !ui.document.edit().is_composing()
            && !ui.presentation.search.query.is_composing()
    }) else {
        return;
    };
    if detached {
        redock(s, tx);
        return;
    }
    if s.document_window.pending.is_some() {
        return;
    }
    view::transfer::capture(ui, tx);
    let doc_scope = ui.document.scope();
    let locale = crate::settings::app_locale(s);
    let host = &mut s.document_window;
    host.pending = Some((s.input_scope.clone(), doc_scope));
    host.attach = Some(attach);
    host.shown = true;
    host.visible = true;
    if let Some(window) = host.handle.as_ref().filter(|w| !w.is_closed()) {
        window.show();
        if !window.is_ready() {
            // Let the host process Show before reading the previous creation result.
            tx.wake_after(std::time::Duration::from_millis(16));
            return;
        }
    } else {
        let main = s.preview.window.as_ref();
        let wake = s.wake.clone();
        let title = crate::strings::with_locale(locale, || t("filesPanel.viewer"));
        host.title_locale = Some(locale);
        let spec = web_preview::floating_window_spec(
            "document-reader",
            title,
            (1024., 768.),
            (480., 360.),
            main,
            content,
            move |_| wake(),
            visibility,
            closed,
            crate::preview::native::window_owner(main),
        )
        .open_inactive()
        .on_close_request(close_request);
        host.handle = Some(tx.open_shared_window(spec));
    }
    sync(s, tx);
    tx.instant();
}

pub(super) fn visibility(s: &mut State, visible: bool, tx: &mut Tx) {
    s.document_window.visible = visible;
    html_preview::sync(s, tx);
}

pub(super) fn close_request(s: &mut State, tx: &mut Tx) -> CloseResponse {
    redock(s, tx);
    CloseResponse::Close
}

pub(super) fn closed(s: &mut State, tx: &mut Tx) {
    s.document_window.visible = false;
    if s.document_window.shown {
        s.document_window.shown = false;
        redock(s, tx);
    }
}

pub(in crate::files) fn focus(s: &mut State) {
    if showing(s)
        && let Some(window) = s.document_window.handle.as_ref().filter(|w| !w.is_closed())
    {
        window.open();
        window.focus();
    }
}

pub(super) fn redock(s: &mut State, tx: &mut Tx) {
    s.document_window.pending = None;
    if s.files.as_ref().is_some_and(|ui| ui.detached) {
        if !html_preview::transfer(s, false) {
            // A closing native host cannot keep its child. Keep the document in source mode.
            html_preview::close(s);
            if let Some(ui) = &mut s.files {
                ui.presentation.source = true;
            }
        }
        if let Some(ui) = &mut s.files {
            view::transfer::capture(ui, tx);
            remount(ui, false);
        }
        if crate::preview::is_showing_for_active_session(s) {
            crate::preview::show_chat(s, tx);
        }
        crate::git::close_preview(s);
        if let Some(workspace) = &mut s.workspace {
            let _ = workspace.close_mission_reader();
        }
    }
    sync(s, tx);
    tx.instant();
}

pub(crate) fn shutdown(s: &mut State) {
    if let Some(window) = s.document_window.handle.take() {
        window.hide();
    }
}

fn finish_open(s: &mut State, tx: &mut Tx) {
    if html_preview::transfer(s, true) {
        s.document_window.mount = s.document_window.mount.wrapping_add(1);
        s.document_window.visible = true;
        if let Some(ui) = &mut s.files {
            remount(ui, true);
        }
        view::return_to_chat(s, tx);
    }
}

pub(crate) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let Some(window) = s.document_window.handle.clone() else {
        return false;
    };
    let mut changed = false;
    if let Some((owner, scope)) = &s.document_window.pending {
        let valid = s.current_scope(owner)
            && s.files
                .as_ref()
                .is_some_and(|ui| ui.reader.target().is_some() && ui.document.scope() == *scope);
        if valid && !window.is_closed() && window.failure().is_none() {
            if !window.is_ready() {
                return false;
            }
            finish_open(s, tx);
            if showing(s) {
                window.focus();
            }
        }
        s.document_window.pending = None;
        changed = true;
    }
    let show = showing(s);
    if show && s.document_window.shown && (window.is_closed() || window.failure().is_some()) {
        closed(s, tx);
        return true;
    }
    if show != s.document_window.shown {
        s.document_window.shown = show;
        s.document_window.visible = show;
        if show {
            s.document_window.mount = s.document_window.mount.wrapping_add(1);
        }
        // A tab switch must leave keyboard focus in the main window.
        window.set_visible(show);
        changed = true;
    }
    changed
}
