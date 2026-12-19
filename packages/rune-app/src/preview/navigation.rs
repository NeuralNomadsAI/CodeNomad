//! Preview toolbar navigation actions: address submission, history traversal, reload, and external open.
use super::{
    PreviewHost, ViewKind, active_backend, active_session_id, active_tab_key, navigate_session,
    open_session_preview, refresh_remote_sidecar, session::start_proxy_preview, sync,
};
use crate::{State, strings};
use codenomad_client::previews;
use rune::{Tx, edit::TextEdit};

pub(crate) fn submit_address(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        // A saved server's SideCar navigates once its content capability is issued.
        if sidecar
            .remote
            .as_ref()
            .is_some_and(|remote| remote.base.is_none())
        {
            return;
        }
        let next_url = sidecar.resolve_relative_path(&sidecar.path_edit.text);
        sidecar.pending_event = None;
        sidecar.current_url = next_url.clone();
        sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&next_url));
        sidecar.history.visit(next_url.clone());
        sidecar.error = None;
        if let Err(key) = s.preview.platform.navigate(&next_url) {
            sidecar.error = Some(strings::t(key).to_owned());
        }
        sync(s);
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let raw = s
        .preview
        .sessions
        .get(&session_id)
        .map(|p| p.address.text.clone())
        .unwrap_or_default();
    let normalized = match previews::normalize_url(&raw) {
        Ok(url) => url,
        Err(key) => {
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = Some(strings::t(key).to_owned());
            }
            tx.instant();
            return;
        }
    };
    s.preview.viewport_picker_scope = None;
    let tab_key = active_tab_key(s);
    open_session_preview(s, &session_id, &tab_key, Some(&normalized), None, tx);
}

pub(crate) fn go_back(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        sidecar.pending_event = None;
        if s.preview.platform.is_native_active() && sidecar.native_can_back {
            s.preview.platform.go_back();
        } else if let Some(prev) = sidecar.history.back().map(str::to_owned) {
            sidecar.current_url = prev.clone();
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&prev));
            let _ = s.preview.platform.navigate(&prev);
        }
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let active_view = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = active_view && s.preview.platform.is_native_active();
    let target = {
        let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        if !entry.loading
            && active_view
            && let Some(key) = entry.history.frame_step(false)
            && s.preview.platform.step(key, false)
        {
            s.preview.viewport_picker_scope = None;
            return;
        }
        if native && entry.native_history_known {
            if entry.native_can_back {
                entry.error = None;
                let moved = entry.history.back().is_some();
                s.preview.viewport_picker_scope = None;
                s.preview.platform.go_back();
                if moved {
                    s.preview.note_history_changed(&session_id);
                }
                tx.instant();
                return;
            }
            if let Some(url) = entry.restore_native_step(false) {
                s.preview.platform.close();
                navigate_session_history_url(s, &session_id, &url, tx);
            }
            return;
        }
        entry.history.back().map(str::to_owned)
    };
    if let Some(url) = target {
        navigate_session_history_url(s, &session_id, &url, tx);
    }
}

pub(crate) fn go_forward(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &mut s.preview.active_sidecar {
        sidecar.pending_event = None;
        if s.preview.platform.is_native_active() && sidecar.native_can_forward {
            s.preview.platform.go_forward();
        } else if let Some(next) = sidecar.history.forward().map(str::to_owned) {
            sidecar.current_url = next.clone();
            sidecar.path_edit = TextEdit::new(sidecar.display_path_from_url(&next));
            let _ = s.preview.platform.navigate(&next);
        }
        tx.instant();
        return;
    }
    let Some(session_id) = active_session_id(s) else {
        return;
    };
    let active_view = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = active_view && s.preview.platform.is_native_active();
    let target = {
        let Some(entry) = s.preview.sessions.get_mut(&session_id) else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        if !entry.loading
            && active_view
            && let Some(key) = entry.history.frame_step(true)
            && s.preview.platform.step(key, true)
        {
            s.preview.viewport_picker_scope = None;
            return;
        }
        if native && entry.native_history_known {
            if entry.native_can_forward {
                entry.error = None;
                let moved = entry.history.forward().is_some();
                s.preview.viewport_picker_scope = None;
                s.preview.platform.go_forward();
                if moved {
                    s.preview.note_history_changed(&session_id);
                }
                tx.instant();
                return;
            }
            if let Some(url) = entry.restore_native_step(true) {
                s.preview.platform.close();
                navigate_session_history_url(s, &session_id, &url, tx);
            }
            return;
        }
        entry.history.forward().map(str::to_owned)
    };
    if let Some(url) = target {
        navigate_session_history_url(s, &session_id, &url, tx);
    }
}

fn navigate_session_history_url(s: &mut State, session_id: &str, url: &str, tx: &mut Tx) {
    s.preview.viewport_picker_scope = None;
    navigate_session(s, session_id, Some(url), active_backend(s));
    sync(s);
    tx.instant();
}

pub(crate) fn reload(s: &mut State, tx: &mut Tx) {
    if let Some(sidecar) = &s.preview.active_sidecar {
        if sidecar.remote.is_some() && sidecar.remote_release().is_none() {
            refresh_remote_sidecar(s, tx);
        } else if s
            .preview
            .is_target(ViewKind::SideCar, &sidecar.platform_key())
        {
            s.preview.platform.reload();
        }
    } else if let Some(session_id) = active_session_id(s)
        && let Some(entry) = s.preview.sessions.get_mut(&session_id)
        && !entry.loading
    {
        s.preview.viewport_picker_scope = None;
        if entry.restricted && !entry.can_navigate_resolved() {
            let target = entry.target_url.clone();
            entry.error = None;
            start_proxy_preview(s, &session_id, &target);
            sync(s);
        } else if s.preview.is_target(ViewKind::WebPreview, &session_id) {
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.error = None;
                #[cfg(target_arch = "wasm32")]
                entry.history.await_frame();
            }
            s.preview.platform.reload();
        }
    }
    tx.instant();
}

pub(crate) fn open_external(s: &mut State, tx: &mut Tx) {
    // A saved server's SideCar content address stays confined to the embedded view.
    if let Some(sidecar) = &s.preview.active_sidecar {
        if sidecar.remote.is_none() && previews::is_allowed_url(&sidecar.current_url) {
            let _ = tx.open_url(&sidecar.current_url);
        }
        return;
    }
    if let Some(session_id) = active_session_id(s)
        && let Some(entry) = s.preview.sessions.get(&session_id)
        && !entry.restricted
        && previews::is_allowed_url(&entry.target_url)
    {
        let _ = tx.open_url(&entry.target_url);
    }
}
