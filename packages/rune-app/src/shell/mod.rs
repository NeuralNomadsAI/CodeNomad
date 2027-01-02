pub(crate) mod blank_cleanup;
pub(crate) mod command_palette;
pub(crate) mod context_inspector;
pub(crate) mod direct;
pub(crate) mod directory_browser;
pub(crate) mod new_instance_launcher;
pub(crate) mod notifications;
mod panels;
pub(crate) use panels::HEADER_MENU_TRIGGER;
pub(crate) mod render;
mod retry;
mod right_panel;
pub(crate) mod right_panel_customize;
pub(crate) mod session_actions;
pub(crate) mod session_target;
pub(crate) mod shortcuts;
pub(crate) use shortcuts::occludes_preview;
mod sidebar;
#[cfg(test)]
pub(crate) use sidebar::row_visible as sidebar_row_visible;
#[cfg(test)]
pub(crate) use sidebar::visible_session_ids_for_test;
#[cfg(test)]
mod sidebar_filters_tests;
pub(crate) mod status_automations;
pub(crate) mod status_background_shells;
pub(crate) mod status_goal;
pub(crate) mod status_jobs;
pub(crate) mod status_permissions;
pub(crate) mod status_services;
pub(crate) mod status_usage;
pub(crate) mod tab_rename;
pub(crate) mod tab_strip;
pub(crate) mod tab_strip_menu;
pub(crate) use tab_strip_menu::TRIGGER as TAB_STRIP_MENU_TRIGGER;
pub(crate) mod temporary;
#[cfg(not(target_arch = "wasm32"))]
mod titlebar_hooks;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use titlebar_hooks::titlebar_hooks;
#[cfg(target_arch = "wasm32")]
mod web_orientation;
mod workspace_hooks;
pub(crate) use workspace_hooks::{git_hooks, settings_hooks, workspace_hooks};
pub(crate) mod workspace_open;
pub(crate) mod worktree_dialogs;

use crate::{Phase, Screen, State, launcher_view, strings::t, workspace};
use rune::{Cx, El, Tx, col};
use rune_theme_codenomad::layout::{self, Layout};

pub(crate) fn restore_reading_position(s: &mut State, tx: &mut Tx) {
    crate::chat::reading::restore_position(s, tx);
}

pub(crate) fn choose_session(s: &mut State, session_id: String, tx: &mut Tx) {
    if s.screen.launcher().is_some_and(|l| !l.can_select_session()) {
        return;
    }
    crate::launcher::choose(s, session_id, tx);
}

pub(crate) fn apply_sidecar_preview_events(
    s: &mut State,
    expired_owner: Option<String>,
    events: Vec<(
        crate::backend::Backend,
        codenomad_client::transport::WorkspaceEvent,
    )>,
    tx: &mut Tx,
) {
    if let Some(owner) = expired_owner {
        crate::preview::close_sidecar_for_owner(s, &owner);
    }
    for (owner, event) in events {
        match event {
            codenomad_client::transport::WorkspaceEvent::SidecarUpdated(sidecar) => {
                if owner.client.relayed() {
                    crate::preview::apply_remote_sidecar_change(
                        s,
                        &owner,
                        &sidecar.id,
                        Some(&sidecar),
                        tx,
                    );
                } else {
                    crate::preview::on_sidecar_updated(s, Some(&owner.client_id), &sidecar);
                }
            }
            codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id } => {
                if owner.client.relayed() {
                    crate::preview::apply_remote_sidecar_change(s, &owner, &id, None, tx);
                } else {
                    crate::preview::on_sidecar_removed(s, Some(&owner.client_id), &id);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn shortcut_blocked_for_menu(s: &State) -> bool {
    shortcuts::modal_open(s) || shortcuts::authentication_required(s)
}

pub(crate) fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    shortcuts::authentication_required(s)
}

pub(crate) fn handle_unauthorized(s: &mut State, backend: &crate::backend::Backend) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = crate::settings::authentication_required(s, backend);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        crate::platform::pairing::observe(s);
    }
}

pub(crate) use panels::{Panels, toggle as toggle_panel};
pub(crate) use right_panel::effective_active_tab as right_panel_shown_tab;
pub(crate) use right_panel::resolve_active_tab as right_panel_resolve_tab;

pub(crate) fn host_supports_remote_control(s: &State) -> bool {
    let backend = s
        .screen
        .launcher()
        .and_then(|l| l.connection.clone())
        .or_else(|| crate::settings::bound_backend(s));
    backend
        .is_none_or(|b| b.client.server_identity().is_none() || b.client.supports("remote-control"))
}

pub(crate) fn remote_control_entry(s: &State, touch: bool, skip_tab: bool) -> Option<El> {
    if !host_supports_remote_control(s) {
        return None;
    }
    Some(
        rune_theme_codenomad::tabs::BarAction::Remote
            .button_tx(
                touch,
                t("instanceTabs.remote.ariaLabel"),
                t("instanceTabs.remote.title"),
                |s: &mut State, tx| {
                    Panels::dismiss_outside(s, tx);
                    crate::settings::open_remote(s);
                },
            )
            .tab_index(if skip_tab { -1 } else { 0 })
            .key("open-remote-control"),
    )
}

fn direct_remote_control_entry(s: &State, touch: bool, skip_tab: bool) -> Option<El> {
    if s.workspace.is_some() || crate::settings::bound_backend(s).is_none() {
        return None;
    }
    remote_control_entry(s, touch, skip_tab)
}

fn touch_controls(s: &State, cx: &Cx<State>) -> bool {
    let _ = s;
    #[cfg(test)]
    if s.shell.touch_override {
        return true;
    }
    cx.touch_controls()
}

pub fn view(
    s: &State,
    cx: &mut Cx<State>,
    conversation: impl FnOnce(&State, &mut Cx<State>) -> El,
) -> El {
    let finger = touch_controls(s, cx);
    let touch = layout::touch_sizes(finger);
    let skip_tab = s.shell.has_floating();
    let mut root = col()
        .key("application-shell")
        .full_width()
        .full_height()
        .reading_surface()
        .child(rune_theme_codenomad::shell::viewport_probe(
            finger,
            move |s: &mut State, [_, _, width, height], tx| {
                let overlay = crate::git::panel_overlay_open(s);
                if s.shell.measure(width, height, finger, overlay, tx) == Some(1) {
                    crate::git::dismiss_panel_overlays(s, tx);
                }
            },
        ));
    if crate::platform::titlebar::available() {
        root = root.child(crate::platform::titlebar::view(s, cx));
    }
    if let Some(ui) = &s.workspace {
        root = root.child(
            tab_strip::strip(s, touch, skip_tab).on_background_press(Panels::dismiss_outside),
        );
        let primary = workspace::status(s);
        let secondary = workspace::file_draft_status(s).filter(|&draft| primary != Some(draft));
        if let Some(error) = primary {
            let retry = ui.can_retry_persistence().then(|| {
                layout::button_tx(
                    t("sessionList.loadError.retry"),
                    false,
                    crate::screen::action_tx(&s.input_scope, workspace::retry),
                )
                .key("workspace-retry")
                .tab_index(if skip_tab { -1 } else { 0 })
            });
            root = root.child(rune_theme_codenomad::feedback::retry_block(
                t(error),
                secondary.map(t),
                retry,
            ));
        }
        let body = body(s, cx, conversation).key(format!("tab-body-{}", ui.active_key()));
        root.child(body.remaining())
    } else {
        root.child(
            rune::row()
                .full_width()
                .on_background_press(Panels::dismiss_outside)
                .child(crate::settings::direct_entry(s, touch, skip_tab))
                .child(notifications::direct_history_entry(s, touch, skip_tab))
                .child(direct::direct_entry(s, touch, skip_tab))
                .children(direct_remote_control_entry(s, touch, skip_tab)),
        )
        .child(body(s, cx, conversation).remaining())
    }
}

fn file_reader(s: &State) -> El {
    crate::files::view::in_shell(
        s,
        crate::files::view::AttachHooks {
            draft_admissible: crate::workspace::attachment_draft_admissible,
            draft_changed: crate::workspace::draft_changed,
        },
    )
}

fn mission_reader_viewport(s: &State, cx: &Cx<State>) -> [f32; 2] {
    let valid = |size: [f32; 2]| {
        size[0].is_finite() && size[0] > 0.0 && size[1].is_finite() && size[1] > 0.0
    };
    let raw = cx
        .layout_size("mission-workflow-shell")
        .filter(|&size| valid(size))
        .or_else(|| cx.layout_size("mission-reader").filter(|&size| valid(size)))
        .or_else(|| cx.layout_size("session-stack").filter(|&size| valid(size)))
        .unwrap_or(s.window_size);
    [
        if raw[0].is_finite() {
            raw[0].max(320.0)
        } else {
            320.0
        },
        if raw[1].is_finite() {
            raw[1].max(240.0)
        } else {
            240.0
        },
    ]
}

fn body(
    s: &State,
    cx: &mut Cx<State>,
    conversation: impl FnOnce(&State, &mut Cx<State>) -> El,
) -> El {
    if crate::preview::is_active_sidecar(s) {
        return crate::preview::view::view_with_toolbar(
            s,
            rune_theme_codenomad::web_preview::compact_toolbar(s.shell.width()),
        );
    }
    if launcher_replaces_project(s) {
        return launcher_view::view(s, cx);
    }
    let has_project = s.screen.launcher().is_some_and(|l| l.project.is_some());
    let body = match &s.screen {
        _ if crate::launcher::pending_selection(s).is_some() => {
            crate::chat::view::pending_selection_view(s, cx)
        }
        Screen::Launcher(_) if crate::git::has_preview(s) => {
            crate::git::reader(s, crate::workspace::draft_changed)
        }
        Screen::Launcher(_) if crate::files::has_preview(s) => file_reader(s),
        Screen::Launcher(_) if workspace::mission_has_reader(s) => {
            workspace::mission_reader(s, mission_reader_viewport(s, cx))
        }
        Screen::Launcher(_) => crate::chat::view::no_session_view(s, cx),
        Screen::Chat { .. } => conversation(s, cx),
    };
    let touch = layout::touch_sizes(touch_controls(s, cx));
    panels::view(s, touch, has_project, body)
}

pub(crate) fn panel_reads_deferred(s: &State) -> bool {
    crate::launcher::pending_selection(s).is_some()
        || (!s.screen.is_launcher()
            && s.reader
                .as_ref()
                .is_some_and(|reader| reader.awaiting_first_draw().is_some()))
}

pub(crate) fn launcher_replaces_project(s: &State) -> bool {
    s.launcher_replaces_project()
}

pub(crate) fn right_panel_visible(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return false;
    }
    !launcher_replaces_project(s)
        && s.screen.launcher().is_some_and(|l| l.project.is_some())
        && s.shell.visible(1)
}

impl Panels {
    pub(crate) const fn open_sponsor_page_fn(&self) -> fn(&mut State, &mut Tx) {
        shortcuts::open_sponsor_page
    }

    pub(crate) const fn shortcut_blocked_fn(&self) -> fn(&State, &rune::KeyEvent, &Tx) -> bool {
        shortcuts::global_blocked
    }

    pub(crate) fn sidebar_row_visible(&self, s: &State, id: &str) -> bool {
        sidebar::row_visible(s, id)
    }

    pub(crate) fn sidebar_row_has_compact_desktop_trigger(&self, s: &State, id: &str) -> bool {
        sidebar::row_has_compact_desktop_trigger(s, id)
    }

    pub(crate) fn reader(
        &self,
        s: &State,
        cx: &Cx<State>,
        layout: rune_theme_codenomad::interruption::SessionLayout,
        compact_preview: bool,
        history: impl FnOnce() -> El,
    ) -> El {
        if crate::preview::has_active_preview(s) {
            rune_theme_codenomad::web_preview::in_session(
                crate::preview::view::view_with_toolbar(s, compact_preview),
                layout,
                compact_preview,
            )
        } else if crate::git::has_preview(s) {
            crate::git::reader(s, crate::workspace::draft_changed)
        } else if crate::files::has_preview(s) {
            file_reader(s)
        } else if workspace::mission_has_reader(s) {
            workspace::mission_reader(s, mission_reader_viewport(s, cx)).remaining()
        } else {
            history()
        }
    }
}

pub fn sync(s: &mut State) {
    right_panel::sync_default_script(s);
    let git_panel_mounted = right_panel_visible(s)
        && !crate::preview::is_active_sidecar(s)
        && !s.panel_scripts.covers_status()
        && right_panel::effective_active_tab(s) == workspace::RightPanelTab::Files;
    crate::git::show(s, git_panel_mounted);
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let overlay = crate::git::panel_overlay_open(s);
    let wake = s.wake.clone();
    let (mut changed, dismissed) = s.shell.poll(&wake, overlay, tx);
    changed |= s.status_services.customize.tab_strip.poll_scroll(tx);
    if dismissed == Some(1) {
        crate::git::dismiss_panel_overlays(s, tx);
    }
    changed |= directory_browser::poll(s, tx);
    changed |= new_instance_launcher::poll(s, tx);
    changed |= worktree_dialogs::poll(s, tx);
    changed |= context_inspector::poll(s, tx);
    changed |= command_palette::poll(s, tx);
    changed
}

fn connection(s: &State) -> &'static str {
    t(match s.phase {
        Phase::Loading if s.loading_from_connected_workspace && !s.stream_offline => {
            "instanceShell.connection.connected"
        }
        Phase::Loading | Phase::Reconnecting | Phase::StreamDisconnected { .. } => {
            "instanceShell.connection.connecting"
        }
        Phase::Ready | Phase::Streaming => "instanceShell.connection.connected",
        Phase::Failed => "instanceShell.connection.disconnected",
        #[cfg(target_arch = "wasm32")]
        Phase::WorkspaceMissing => "instanceShell.connection.connecting",
        #[cfg(target_arch = "wasm32")]
        Phase::RestoreFailed => "rune.restore_error",
    })
}

fn dismiss_status_hint(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    event.key == rune::Key::Escape
        && event.mods == rune::Mods::default()
        && !tx.key_repeat()
        && s.shell.status_hints.dismiss()
}

pub(super) fn panel_keys(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::{Key, Mods};
    if shortcuts::modal_open(s) || crate::git::overlay_open(s) {
        return false;
    }
    if crate::timeline::search::close_key(s, event, tx) {
        return true;
    }
    if event.key == Key::Escape && crate::timeline::dismiss_preview(s) {
        return true;
    }
    if !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && s.status_services.dismiss_confirm(tx)
    {
        return true;
    }
    if event.key == Key::Tab && !event.mods.ctrl && !event.mods.cmd && !event.mods.alt {
        if s.shell.wrap_floating_focus(event.mods.shift, tx) {
            return true;
        }
        if !s.screen.is_launcher() && s.agent.is_some() {
            tx.wake_after(std::time::Duration::ZERO);
        }
        return false;
    }
    if event.key == Key::Function(6) && s.shell.has_floating() {
        return !event.mods.ctrl && !event.mods.cmd && !event.mods.alt;
    }
    !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && s.shell.close_floating(tx)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_zoom(s: &mut State, zoom: f32, tx: &mut Tx) {
    let clamped = rune_theme_codenomad::shell::clamp_zoom(zoom);
    if (s.ui_zoom - clamped).abs() >= 1e-4 {
        s.ui_zoom = clamped;
        crate::platform::window_placement::set_live_zoom(clamped);
        s.settings.shared.borrow_mut().set_ui_zoom(clamped);
        tx.instant();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn zoom_in(s: &mut State, tx: &mut Tx) {
    let next = ((s.ui_zoom + rune_theme_codenomad::shell::UI_ZOOM_STEP) * 10.0).round() / 10.0;
    set_zoom(s, next, tx);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn zoom_out(s: &mut State, tx: &mut Tx) {
    let next = ((s.ui_zoom - rune_theme_codenomad::shell::UI_ZOOM_STEP) * 10.0).round() / 10.0;
    set_zoom(s, next, tx);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn zoom_reset(s: &mut State, tx: &mut Tx) {
    set_zoom(s, 1.0, tx);
}

#[cfg(target_arch = "wasm32")]
fn handle_zoom_key(_s: &mut State, _event: &rune::KeyEvent, _tx: &mut Tx) -> bool {
    false
}

#[cfg(not(target_arch = "wasm32"))]
fn handle_zoom_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    let extra_platform_mod = if cfg!(target_os = "macos") {
        event.mods.ctrl
    } else {
        event.mods.logo
    };
    if !event.mods.primary() || event.mods.alt || extra_platform_mod {
        return false;
    }
    let action: Option<(fn(&mut State, &mut Tx), bool)> = match &event.key {
        Key::Command('=') | Key::Command('+') => Some((zoom_in, true)),
        Key::Text(ch) if ch == "=" || ch == "+" => Some((zoom_in, true)),
        Key::Command('-') | Key::Command('_') => Some((zoom_out, true)),
        Key::Text(ch) if ch == "-" || ch == "_" => Some((zoom_out, true)),
        Key::Command('0') if !event.mods.shift => Some((zoom_reset, false)),
        Key::Text(ch) if ch == "0" && !event.mods.shift => Some((zoom_reset, false)),
        _ => None,
    };
    let Some((run, allow_repeat)) = action else {
        return false;
    };
    if allow_repeat || !tx.key_repeat() {
        run(s, tx);
    }
    true
}

pub fn keys(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::{Key, Mods};
    if !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && s.titlebar_menu.dismiss()
    {
        tx.instant();
        return true;
    }
    if !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && crate::composer::view::model_selector_open(s)
    {
        crate::composer::view::close_model_selector(s);
        s.composer.model_picker_active = None;
        tx.focus("composer-model-selector", true);
        tx.instant();
        return true;
    }
    if blank_cleanup::handle_key(s, event, tx)
        || temporary::handle_key(s, event, tx)
        || directory_browser::handle_key(s, event, tx)
        || new_instance_launcher::handle_key(s, event, tx)
        || session_actions::handle_key(s, event, tx)
        || worktree_dialogs::handle_key(s, event, tx)
        || context_inspector::handle_key(s, event, tx)
        || tab_rename::handle_key(s, event, tx)
        || command_palette::handle_key(s, event, tx)
    {
        return true;
    }
    if dismiss_status_hint(s, event, tx) {
        return true;
    }
    if !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && s.shell.touch()
        && s.status_services.plugins.dismiss_actions(tx)
    {
        return true;
    }
    if shortcuts::modal_open(s) {
        return false;
    }
    if crate::settings::transcript_filters::handle_escape(s, event, tx) {
        return true;
    }
    if !tx.key_repeat()
        && event.mods == Mods::default()
        && event.key == Key::Escape
        && s.status_services
            .background_shells
            .output_dialog
            .take()
            .is_some()
    {
        return true;
    }
    if panel_keys(s, event, tx) {
        return true;
    }
    if crate::composer::speech::handle_escape(s, event, tx) {
        return true;
    }
    if crate::composer::btw::handle_escape(s, event, tx) {
        return true;
    }
    if !tx.key_repeat() && event.mods == Mods::default() && event.key == Key::Escape {
        if crate::git::has_preview(s) {
            crate::git::close_preview(s);
            tx.instant();
            crate::git::restore_reading_if_closed(s, true, tx);
            return true;
        }
        if !launcher_replaces_project(s)
            && crate::launcher::pending_selection(s).is_none()
            && crate::files::has_preview(s)
        {
            if let Some(files) = &mut s.files {
                files.close_reader();
            }
            crate::files::view::return_to_chat(s, tx);
            return true;
        }
        if workspace::mission_has_reader(s) {
            let back = workspace::close_mission_reader(s);
            if s.screen.is_launcher() {
                tx.instant();
            } else {
                crate::chat::reading::restore_position(s, tx);
            }
            workspace::restore_mission_reader_focus(s, back, tx);
            return true;
        }
    }
    if !shortcuts::global_blocked(s, event, tx) && crate::timeline::search::open_key(s, event, tx) {
        return true;
    }
    let window_accelerators_blocked = shortcuts::accelerators_blocked(s);
    #[cfg(windows)]
    if !window_accelerators_blocked
        && crate::platform::titlebar::handle_new_window_key(s, event, tx)
    {
        return true;
    }
    if shortcuts::dispatch(s, event, tx, tx.key_repeat()) {
        return true;
    }
    if !window_accelerators_blocked && handle_zoom_key(s, event, tx) {
        return true;
    }
    if !window_accelerators_blocked && crate::platform::titlebar::handle_key(s, event, tx) {
        return true;
    }
    if shortcuts::type_to_focus(s, event, tx) {
        return true;
    }
    crate::chat::reading::history_paging_key(s, event, tx)
}

#[cfg(test)]
mod mobile_drawer_tests;
#[cfg(test)]
mod shortcuts_tests;
#[cfg(test)]
mod tests;
