//! Preview viewport measurement, geometry clipping, and platform host synchronization.
#[cfg(any(
    target_arch = "wasm32",
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
))]
use super::comment;
use super::{
    PreviewHost, ViewKind, active_session_id, active_tab_key, is_active_sidecar, is_occluded,
    is_showing_for_active_session, owns_session_preview, viewport_picker, viewport_picker_open,
};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use super::{SessionPreview, detached, native_browser_views};
use crate::State;
use rune::Tx;

pub(crate) fn measure_viewport(s: &mut State, rect: [f32; 4], tx: &mut Tx) {
    let changed = s.preview.viewport_bounds != Some(rect);
    if changed {
        s.preview.viewport_bounds = Some(rect);
    }
    sync(s);
    if !changed {
        tx.live_only();
    }
}

pub(crate) fn measure_session_stack(s: &mut State, bounds: [f32; 4]) -> bool {
    if s.preview.session_stack_bounds != Some(bounds) {
        let old = s.preview.session_stack_bounds.replace(bounds);
        if is_showing_for_active_session(s) {
            sync(s);
            let compact = rune_theme_codenomad::web_preview::compact_toolbar;
            return old.is_none_or(|old| compact(old[2]) != compact(bounds[2]));
        }
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn clip_to_stack(
    [x, y, w, h]: [f32; 4],
    [stack_x, stack_y, stack_w, stack_h]: [f32; 4],
) -> Option<[f32; 4]> {
    let left = x.max(stack_x);
    let top = y.max(stack_y);
    let width = (x + w).min(stack_x + stack_w) - left;
    let height = (y + h).min(stack_y + stack_h) - top;
    (width > 0.0 && height > 0.0).then_some([left, top, width, height])
}

/// Synchronize the native child WebView2 (or WASM iframe) with current ownership, bounds, and occlusion.
pub(crate) fn sync(s: &mut State) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    detached::sync(s);
    let occluded = is_occluded(s);
    if occluded {
        s.preview.viewport_picker_scope = None;
    }
    let desired = if is_active_sidecar(s)
        && let Some(sidecar) = &s.preview.active_sidecar
    {
        // A saved server's SideCar is that server's preview content: restricted, without
        // cookies, and only once its capability is issued.
        let remote = sidecar.remote.is_some();
        (!sidecar.current_url.is_empty()).then(|| {
            (
                ViewKind::SideCar,
                sidecar.platform_key(),
                sidecar.current_url.clone(),
                remote,
                (!remote).then(|| (sidecar.backend.clone(), sidecar.sidecar.proxy_base_path())),
            )
        })
    } else if !crate::shell::launcher_replaces_project(s)
        && crate::launcher::pending_selection(s).is_none()
        && is_showing_for_active_session(s)
        && let Some(session_id) = active_session_id(s)
        && owns_session_preview(s, &session_id, &active_tab_key(s))
        && let Some(entry) = s.preview.sessions.get(&session_id)
    {
        if !entry.can_navigate_resolved() {
            None
        } else {
            Some((
                ViewKind::WebPreview,
                session_id,
                entry.resolved_url.clone(),
                entry.restricted,
                None,
            ))
        }
    } else {
        None
    };

    let Some((kind, id, url, restricted, sidecar_auth)) = desired else {
        #[cfg(target_arch = "wasm32")]
        s.preview.platform.set_comment_mode(false);
        s.preview.platform.hide();
        #[cfg(test)]
        {
            s.preview.last_visible_for_test = false;
        }
        return;
    };

    let clip = if kind == ViewKind::WebPreview {
        s.preview.session_stack_bounds
    } else {
        None
    };
    let (preset, picker_open) = if kind == ViewKind::WebPreview {
        let preset = s.preview.sessions.get(&id).map(|entry| entry.viewport);
        (preset.unwrap_or_default(), viewport_picker_open(s))
    } else {
        (viewport_picker::Preset::default(), false)
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let _ = preset;
    let session_error = kind == ViewKind::WebPreview
        && s.preview
            .sessions
            .get(&id)
            .is_some_and(|entry| entry.error.is_some());
    if !occluded {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        native_browser_views::select(s, kind, &id);
        let auth_ref = sidecar_auth
            .as_ref()
            .map(|(backend, prefix)| (backend, prefix.as_str()));
        if kind == ViewKind::WebPreview
            && !s.preview.is_target(kind, &id)
            && let Some(entry) = s.preview.sessions.get_mut(&id)
        {
            entry.native_history_known = false;
            #[cfg(target_arch = "wasm32")]
            entry.history.await_frame();
            #[cfg(not(target_arch = "wasm32"))]
            {
                entry.native_restore = Some(entry.history.clone());
            }
        }
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        let site = s.preview.sessions.get(&id).and_then(SessionPreview::site);
        s.preview.platform.ensure(
            s.preview.window.as_ref(),
            (kind, id),
            &url,
            restricted,
            auth_ref,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            preset,
            s.wake.clone(),
        );
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        s.preview
            .platform
            .set_site(site.filter(|_| kind == ViewKind::WebPreview));
    }

    let bounds = s.preview.viewport_bounds;
    #[cfg(not(target_arch = "wasm32"))]
    let bounds = match clip {
        Some(clip) => bounds.and_then(|rect| clip_to_stack(rect, clip)),
        None => bounds,
    };
    let visible = !occluded && !session_error && !picker_open && bounds.is_some();
    let zoom = rune_theme_codenomad::shell::clamp_zoom(s.ui_zoom);
    let bounds = bounds.map(|rect| rect.map(|value| value * zoom));
    #[cfg(target_arch = "wasm32")]
    let clip = clip.map(|rect| rect.map(|value| value * zoom));
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    let visible = visible && !comment::is_open(s);
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    {
        let enabled = visible && kind == ViewKind::WebPreview && comment::enabled(s);
        s.preview.platform.set_comment_mode(enabled);
    }
    s.preview.platform.sync_geometry(
        s.preview.window.as_ref(),
        bounds,
        visible,
        #[cfg(any(
            target_arch = "wasm32",
            target_os = "windows",
            target_os = "macos",
            target_os = "linux"
        ))]
        preset,
        #[cfg(target_arch = "wasm32")]
        clip,
    );
    #[cfg(test)]
    {
        s.preview.last_visible_for_test = visible;
    }
}
