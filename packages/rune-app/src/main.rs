#![deny(unsafe_code)]
mod agent;
pub(crate) use agent::{forms as agent_forms, view as agent_view};
mod breakpoints;
mod clipboard_epoch;
pub(crate) use codenomad_client::{agent_api, backend, catalog, content, history};
mod chat;
use chat::connection::retry_connection;
#[cfg(any(test, target_arch = "wasm32"))]
use chat::events::poll_chat;
pub(crate) use chat::{actions as transcript_state, transcript, transport};
mod composer;
mod files;
#[cfg(any(test, feature = "test-support"))]
mod gallery;
mod git;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use platform::host;
mod launcher;
mod links;
mod mission_seen;
mod missions;
mod panel_layout;
mod panel_scripts;
pub(crate) use launcher::view as launcher_view;
mod platform;
mod preview;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
#[path = "../tests/probes/mod.rs"]
mod probes;
mod screen;
mod scroll_hover;
mod session_snapshot;
mod settings;
mod shell;
use shell::render::view;
mod strings;
mod timeline;
type Screen = screen::Screen<launcher::Launcher>;
mod workspace;
#[cfg(test)]
use codenomad_client::bounded;
use codenomad_client::{Receiver, Sender};
use rune::{AppSpec, Tx, edit::TextEdit};
use rune_theme_codenomad::{attachment::StageZoom, layout};
use transport::{Command, Event};

#[cfg(any(test, feature = "test-support"))]
pub const CODE: &str = "fn main() {\n    println!(\"Rune · Code Nomad\");\n}";
pub use codenomad_client::Message;
struct State {
    wake: codenomad_client::Wake,
    agent: Option<agent::Ui>,
    files: Option<files::Ui>,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    document_window: files::detached::Window,
    html_preview: Box<files::html_preview::Host>,
    git: Box<git::Binding>,
    documents: files::document::store::Store,
    reads: platform::reads::Reads,
    attachments: Box<chat::attachments::Reader>,
    #[cfg(target_arch = "wasm32")]
    pairing: platform::pairing::Recovery,
    transcript_display: Box<transcript_state::Display>,
    rail_excerpts: Box<timeline::ExcerptCache>,
    saved_outlines: Box<workspace::outlines::Cache>,
    rail_filter_revision: u64,
    window_size: [f32; 2],
    ui_zoom: f32,
    titlebar_menu: Box<platform::titlebar::MenuState>,
    tool_diff_preferences: Box<chat::ToolDiffPreferences>,
    screen: Screen,
    settings: Box<settings::Host>,
    notifications: Box<shell::notifications::Host>,
    version_refresh: Box<launcher::meta::Refresh>,
    #[cfg(not(target_arch = "wasm32"))]
    desktop_updates: Box<launcher::desktop_updates::DesktopUpdates>,
    wake_lock: Box<platform::wake_lock::Controller>,
    #[cfg(not(target_arch = "wasm32"))]
    launch: Box<platform::launch::Host>,
    #[cfg(not(target_arch = "wasm32"))]
    direct_authentication: Box<chat::authentication::Recovery>,
    input_scope: std::rc::Rc<()>,
    #[cfg(target_arch = "wasm32")]
    web_composer_input_epoch: u64,
    rejected_edit: Box<TextEdit>,
    rejected_zoom: Option<Box<StageZoom>>,
    workspace: Option<workspace::Ui>,
    workspace_hooks: &'static workspace::ShellHooks,
    shell: Box<shell::Panels>,
    command_palette: Box<shell::command_palette::Palette>,
    tab_rename: Box<shell::tab_rename::Rename>,
    session_actions: Box<shell::session_actions::Host>,
    temporary: Box<shell::temporary::Host>,
    blank_cleanup: Box<shell::blank_cleanup::Host>,
    workspace_open: Box<shell::workspace_open::Host>,
    status_permissions: Box<shell::status_permissions::Permissions>,
    status_services: Box<shell::status_services::Services>,
    goal_commands: Box<shell::status_goal::Commands>,
    goal_read_drain: shell::status_goal::ReadDrain,
    status_usage: Box<shell::status_usage::Panel>,
    panel_scripts: Box<panel_scripts::Host>,
    preview: Box<preview::Host>,
    chat_title: String,
    messages: Vec<history::Row>,
    session_snapshots: Box<chat::session_cache::Cache>,
    saved_form_drafts: Box<agent::SavedDrafts>,
    loading_from_connected_workspace: bool,
    draft: TextEdit,
    composer: Box<composer::Owner>,
    pending_auto_session: Option<Box<composer::AutoSession>>,
    prompt_history: Box<composer::recall::History>,
    command_receipts: Box<composer::command_receipts::CommandReceipts>,
    incoming: Option<Receiver<Event>>,
    conversation_client_id: Option<String>,
    pending_mission_question:
        Option<Box<(String, u64, codenomad_client::missions::RequestIdentity)>>,
    conversation_stream_connected: bool,
    reader: Option<chat::reader::Reader>,
    commands: Option<Sender<Command>>,
    phase: Phase,
    revision: u64,
    can_older: bool,
    paging: bool,
    history_error: bool,
    history_detached: bool,
    stream_offline: bool,
    /// A pop-up or text-field menu this platform cannot open natively, drawn in the window.
    popup_fallback: Option<Box<rune_theme_codenomad::shell::PopupMenuRequest>>,
    /// The shell's last measured frame, without a phone keyboard's share.
    shell_frame: Option<[f32; 4]>,
    /// `shell_frame` when the in-window menu opened; `None` before the first measure.
    popup_fallback_frame: Option<[f32; 4]>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Loading,
    Ready,
    Streaming,
    Failed,
    Reconnecting,
    StreamDisconnected {
        running: bool,
    },
    #[cfg(target_arch = "wasm32")]
    WorkspaceMissing,
    #[cfg(target_arch = "wasm32")]
    RestoreFailed,
}
impl Phase {
    fn reconnecting(&self) -> bool {
        matches!(self, Self::Reconnecting | Self::StreamDisconnected { .. })
    }

    fn workspace_dead(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            matches!(self, Self::WorkspaceMissing | Self::RestoreFailed)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            false
        }
    }

    fn unavailable_or_stopped(&self) -> bool {
        self.workspace_dead() || *self == Self::Failed || self.reconnecting()
    }

    fn running(&self) -> bool {
        matches!(
            self,
            Self::Streaming | Self::StreamDisconnected { running: true }
        )
    }
}
impl State {
    pub(crate) fn placement_pending(&self) -> bool {
        self.pending_selection().is_some()
            || self
                .reader
                .as_ref()
                .is_some_and(|reader| reader.pending_placement)
    }

    pub(crate) fn close_timeline_search(&mut self) {
        timeline::search::close(self);
    }

    pub(crate) fn shell_occludes_preview(&self) -> bool {
        shell::occludes_preview(self)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_local_window(s: &State) -> bool {
    let local = s.screen.launcher().is_some_and(|l| l.local_connection());
    platform::wake_lock::is_local_window(local, settings::bound_backend(s).as_ref())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sync_wake_lock(s: &mut State) {
    let keep = settings::keep_computer_awake(s);
    let work = workspace::has_wake_lock_eligible_work(s)
        || s.status_services.background_shells.keeps_awake();
    let local = is_local_window(s);
    platform::wake_lock::sync(&mut s.wake_lock, keep, work, local);
}

#[cfg(all(not(target_arch = "wasm32"), any(not(mobile), test)))]
pub(crate) fn should_focus_existing(s: &State) -> bool {
    let focus = settings::focus_existing_window_on_second_launch(s);
    platform::launch::should_focus_existing(s, is_local_window(s), focus)
}

fn titlebar_hooks() -> platform::titlebar::Hooks {
    platform::titlebar::Hooks {
        close_request: settings::close_request,
        #[cfg(not(target_arch = "wasm32"))]
        on_main_window_ready: |s, window| {
            #[cfg(not(mobile))]
            {
                settings::register_opener(s, window.clone());
                let focus = should_focus_existing(s);
                platform::launch::attach(s, window.clone(), focus);
            }
            preview::attach_window(s, window);
        },
        #[cfg(not(target_arch = "wasm32"))]
        open_url: launcher::open_url,
        #[cfg(not(target_arch = "wasm32"))]
        shell: shell::titlebar_hooks(),
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        launcher: launcher::titlebar_hooks(),
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        apply_composer_edit: composer::clipboard::apply_edit_action,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        menu: settings::titlebar_menu_hooks(),
    }
}

fn init() -> State {
    State {
        wake: std::sync::Arc::new(|| {}),
        agent: None,
        files: None,
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        document_window: Default::default(),
        git: Box::new(git::Binding::new(shell::git_hooks())),
        documents: Default::default(),
        reads: Default::default(),
        attachments: Default::default(),
        #[cfg(target_arch = "wasm32")]
        pairing: Default::default(),
        transcript_display: Default::default(),
        rail_excerpts: Default::default(),
        saved_outlines: Default::default(),
        rail_filter_revision: 0,
        window_size: [0.0; 2],
        ui_zoom: platform::titlebar::initial_zoom(),
        titlebar_menu: Box::new(platform::titlebar::MenuState::new(titlebar_hooks())),
        tool_diff_preferences: Default::default(),
        screen: Screen::Chat { launcher: None },
        settings: Box::new(settings::Host::new(shell::settings_hooks())),
        notifications: Default::default(),
        version_refresh: Default::default(),
        #[cfg(not(target_arch = "wasm32"))]
        desktop_updates: Default::default(),
        wake_lock: Default::default(),
        #[cfg(not(target_arch = "wasm32"))]
        launch: Default::default(),
        #[cfg(not(target_arch = "wasm32"))]
        direct_authentication: Default::default(),
        input_scope: std::rc::Rc::new(()),
        #[cfg(target_arch = "wasm32")]
        web_composer_input_epoch: 0,
        rejected_edit: Box::new(TextEdit::new("")),
        rejected_zoom: None,
        workspace: None,
        workspace_hooks: shell::workspace_hooks(),
        shell: Default::default(),
        command_palette: Default::default(),
        tab_rename: Default::default(),
        session_actions: Default::default(),
        temporary: Default::default(),
        blank_cleanup: Default::default(),
        workspace_open: Default::default(),
        status_permissions: Default::default(),
        status_services: Default::default(),
        goal_commands: Default::default(),
        goal_read_drain: Default::default(),
        status_usage: Default::default(),
        panel_scripts: Default::default(),
        chat_title: String::new(),
        messages: vec![],
        session_snapshots: Default::default(),
        saved_form_drafts: Default::default(),
        loading_from_connected_workspace: false,
        draft: TextEdit::new(""),
        composer: Default::default(),
        preview: Box::new(preview::Host::new(workspace::preview_hooks())),
        html_preview: Default::default(),
        pending_auto_session: None,
        prompt_history: Default::default(),
        command_receipts: Default::default(),
        incoming: None,
        conversation_client_id: None,
        pending_mission_question: None,
        conversation_stream_connected: false,
        reader: None,
        commands: None,
        phase: Phase::Loading,
        revision: 0,
        can_older: false,
        paging: false,
        history_error: false,
        history_detached: false,
        stream_offline: false,
        popup_fallback: None,
        shell_frame: None,
        popup_fallback_frame: None,
    }
}
fn setup(s: &mut State, wake: rune::Waker) {
    platform::web_form_cap::install();
    #[cfg(target_arch = "wasm32")]
    let wake = shell::notifications::with_background_wake(s, wake);
    #[cfg(target_arch = "wasm32")]
    rune_theme_codenomad::markdown::wake_on_web_renderer_load(wake.clone());
    #[cfg(not(target_arch = "wasm32"))]
    platform::updater::register_main_waker(wake.clone());
    s.wake = wake.clone();
    #[cfg(all(feature = "test-support", target_arch = "wasm32"))]
    if platform::scene_is("transcript-images") {
        chat::images_fixture::load(s);
        return;
    }
    #[cfg(feature = "test-support")]
    if platform::scene_is("transcript-loopback") {
        #[cfg(target_arch = "wasm32")]
        transcript::load_loopback_scene(s);
        return;
    }
    #[cfg(feature = "test-support")]
    if platform::scene_is("transcript") {
        #[cfg(target_arch = "wasm32")]
        transcript::load_scene(s);
        return;
    }
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    if s.git.scene {
        return;
    }
    let scoped = ["RUNE_BACKEND", "RUNE_WORKSPACE", "RUNE_SESSION"]
        .iter()
        .all(|key| platform::setting(key).is_some());
    if !scoped && !local_stress() {
        s.screen = Screen::Launcher(Box::new(launcher::Launcher::new(wake)));
        s.workspace = Some(workspace::Ui::new());
        s.renew_scope();
        workspace::connected(s);
        return;
    }
    transport::start(s, true);
}
fn local_stress() -> bool {
    #[cfg(feature = "test-support")]
    {
        platform::synthetic_scene()
    }
    #[cfg(not(feature = "test-support"))]
    {
        false
    }
}

#[cfg(any(test, feature = "test-support"))]
fn send(s: &mut State, tx: &mut Tx) {
    composer::send(s, tx, false);
}
fn request_older(s: &mut State, tx: &mut Tx) {
    if chat::reader::older(s) {
        chat::reader::announce_paging(tx);
    }
}
fn latest(s: &mut State, tx: &mut Tx) {
    if s.stream_offline || s.phase.reconnecting() {
        chat::reader::latest_local(s, tx);
        return;
    }
    if s.reader.is_none() && s.history_detached {
        timeline::cancel_jump(s);
        s.transcript_display.reading_mut().discard_passage();
        if s.commands
            .as_ref()
            .is_some_and(|c| c.try_send(Command::Latest).is_ok())
        {
            s.phase = Phase::Reconnecting;
            s.can_older = false;
        }
        return;
    }
    chat::reader::latest(s, tx);
}
pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    strings::with_locale(settings::app_locale(s), || poll_window(s, now, tx))
}

fn poll_window(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if platform::updater::take_shutdown_request() {
        platform::close_reason::arm(platform::close_reason::CloseCause::Updater);
        if matches!(
            settings::close_request(s, tx),
            rune_theme_codenomad::shell::CloseResponse::Close
        ) {
            tx.close_window();
        }
        return true;
    }
    chat::reader::expire_sync_undo(s, tx.clock());
    git::defer_panel_reads(s);
    let gesture = timeline::poll_edge(s, tx);
    let conversation_visible = timeline::conversation_shown(s);
    let defer_reader_sync = conversation_visible
        && (!s.messages.is_empty()
            || s.reader
                .as_ref()
                .is_some_and(|reader| reader.awaiting_first_draw().is_some()));
    let loading_or_provisional = s.phase == Phase::Loading
        || s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::provisional);
    let chat_poll = if timeline::input_precedes_admission(s, tx) {
        chat::events::ChatPoll::default()
    } else {
        chat::events::poll_chat_for_window(s, 64, defer_reader_sync, tx.clock())
    };
    let chat = chat_poll.changed;
    if chat
        && (loading_or_provisional
            || s.phase == Phase::Loading
            || s.reader
                .as_ref()
                .is_some_and(chat::reader::Reader::provisional))
    {
        tx.instant();
    }
    if std::mem::take(&mut s.composer.announce_unconfirmed) {
        rune_theme_codenomad::layout::announce_alert(
            tx,
            strings::t("missionsPanel.action.requestUpdateUncertain"),
        );
    }
    shell::notifications::collect(s, workspace::notification_target);
    if chat_poll.has_more
        || s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::has_deferred_sync)
    {
        tx.wake_after(std::time::Duration::ZERO);
    }
    let wait_manual_probe = conversation_visible && chat::reader::take_manual_probe_wait(s, tx);
    if wait_manual_probe {
        tx.wake_after(std::time::Duration::ZERO);
    }
    let history_width = s.tool_diff_preferences.history_width();
    let wait_rail_layout = !wait_manual_probe
        && conversation_visible
        && s.reader
            .as_ref()
            .is_some_and(chat::reader::Reader::has_pending_scroll)
        && timeline::rail_layout_pending(s, history_width);
    if wait_rail_layout {
        tx.wake_after(std::time::Duration::ZERO);
    }
    let input_changed = composer::poll_queued_input(s, tx);
    if input_changed {
        workspace::capture(s);
    }
    let queue_changed = chat::queue::poll(s, tx);
    let flushed_replay = conversation_visible && chat::reading::flush_wheel_replay(s, tx);
    let rearmed_replay =
        conversation_visible && chat::reading::rearm_replay_on_layout_change(s, tx);
    let restored = !wait_manual_probe
        && !wait_rail_layout
        && !flushed_replay
        && !rearmed_replay
        && conversation_visible
        && (!s
            .reader
            .as_ref()
            .is_some_and(chat::reader::Reader::awaits_history_width)
            || history_width > 0.0)
        && chat::reader::renderer_ready(s, tx);
    let mut changed = gesture
        | platform::keyboard::poll(false, tx)
        | chat
        | input_changed
        | queue_changed
        | flushed_replay
        | rearmed_replay
        | restored
        | transcript_state::Display::poll(s, chat, now, tx);
    workspace::outlines::poll(s, timeline::conversation_shown(s));
    #[cfg(not(target_arch = "wasm32"))]
    chat::session_cache::poll(s);
    changed |= chat::ToolDiffPreferences::sync_focused_agent_control(s, tx.focused());
    platform::web_form_cap::sync(agent::focused_form_editor_utf16(s));
    #[cfg(target_arch = "wasm32")]
    {
        changed |= chat::events::connection::poll_pairing(s, tx);
    }
    changed |= launcher::poll(s, tx);
    git::defer_panel_reads(s);
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= launcher::desktop_updates::poll(s, tx);
    }
    changed |= workspace::sync_no_session_draft(s);
    changed |= s.composer.picker.poll(&s.reads, &s.wake, tx);
    changed |= composer::poll_auto_session(s, tx);
    changed |= composer::recall::poll(s);
    changed |= composer::menu::poll(s, tx);
    changed |= composer::device::poll(s, tx);
    changed |= chat::attachments::poll(s, tx);
    changed |= chat::message_actions::poll(s, tx);
    changed |= shell::poll(s, tx);
    shell::sync(s);
    changed |= workspace::poll(s, now, tx) | timeline::sync_outline_mutation(s);
    changed |= composer::poll_draft_check(s, tx);
    if s.goal_read_drain.poll_resume() {
        chat::resume(s, tx);
        changed = true;
    }
    let transcript_revision = s.revision;
    changed |= settings::poll(s, tx) | settings::poll_window_actions(s, tx);
    shell::notifications::publish_icon_status(s);
    // After Settings drained the host's SideCar events, so a queued update counts.
    changed |= workspace::close_unlisted_sidecar_tabs(s, tx);
    if conversation_visible && !restored && !flushed_replay && !rearmed_replay {
        changed |= chat::reading::poll_long_reply(s, tx);
    }
    if matches!(s.phase, Phase::Ready | Phase::Streaming)
        && let Some(agent) = s.agent.as_mut()
        && agent.known
        && agent.online
        && agent.current_agent.is_none()
        && agent.agents.is_empty()
    {
        agent.request_agents_once(now, tx);
    }
    if let Some(agent) = s.agent.as_mut()
        && agent.online
    {
        agent.poll_forms_followup(now, tx);
        agent.poll_recovery_reads(now, tx);
    }
    if s.revision != transcript_revision {
        timeline::filters_changed(s);
    }
    changed |= timeline::search::settle_destination_with(s, tx, launcher::bind_search);
    #[cfg(any(target_arch = "wasm32", mobile))]
    {
        changed |= settings::poll_stats(s, now, tx);
    }
    let panel_ready = !shell::panel_reads_deferred(s);
    if panel_ready || s.status_permissions.settling() {
        changed |= shell::status_permissions::poll(s, tx);
    }
    if panel_ready {
        changed |= shell::status_services::poll(s, now, tx);
        changed |= panel_scripts::poll(s, now, tx);
        changed |= shell::status_usage::poll(s, now, tx);
    }
    changed |= shell::temporary::poll(s, tx);
    changed |= shell::blank_cleanup::poll(s, tx);
    changed |= shell::session_actions::poll(s, tx);
    changed |= shell::workspace_open::poll(s);
    #[cfg(target_arch = "wasm32")]
    if s.phase == Phase::WorkspaceMissing && !platform::pairing::required(s) {
        changed |= launcher::reopen(s);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= chat::authentication::poll(s);
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        changed |= files::detached::sync(s, tx);
    }
    changed |= files::poll_shell(s, now, shell::panel_reads_deferred(s), tx);
    changed |= git::poll(s, now, tx);
    // After workspace, session_actions, auth and git have settled badges, archive/delete state
    // and projected rows so orphaned or hidden session menus close on the same tick.
    changed |= launcher::poll_session_menu(s, tx);
    changed |= workspace::poll_file_drafts(s, now, tx);
    changed |= shell::notifications::poll(s, tx);
    changed |= shell::notifications::poll_app_notices(s, now, tx);
    changed |= shell::direct::poll(s, tx);
    if let Some((sidecar, backend)) = settings::take_pending_sidecar_open(s) {
        let opened = if backend.client.relayed() {
            launcher::open_remote_sidecar(s, sidecar, backend, tx)
        } else {
            workspace::open_sidecar_in_tab(s, sidecar, Some(backend), tx)
        };
        if opened {
            settings::finish_sidecar_open(s);
        }
        changed = true;
    }
    changed |= preview::poll(s, tx);
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    preview::native_browser_hold::sync(s);
    #[cfg(not(target_arch = "wasm32"))]
    sync_wake_lock(s);
    #[cfg(all(not(target_arch = "wasm32"), not(mobile)))]
    {
        let focus = should_focus_existing(s);
        platform::launch::sync(s, focus);
    }
    #[cfg(all(not(target_arch = "wasm32"), mobile))]
    platform::launch::sync(s, false);
    workspace::poll_surface_capture(s, now, tx);
    changed |= chat::reconcile_preview(s);
    // Last, so the native menu bar reflects every dialog and state this poll settled.
    changed |= platform::titlebar::poll(s);
    if changed {
        workspace::enforce_memory_budget_for_poll(s, Some(now));
    }
    timeline::poll_reveal(s, tx, changed);
    if changed {
        tx.instant();
    }
    changed
}
rune::android_main!(main);
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    #[cfg(all(unix, not(any(target_os = "macos", mobile)), not(test)))]
    platform::speech::capture::unix::dispatch_worker();
    #[cfg(target_os = "windows")]
    {
        #[cfg(not(feature = "test-support"))]
        codenomad_windows_install::attach_parent_console();
        let version = option_env!("CODENOMAD_RUNE_VERSION").filter(|v| !v.is_empty());
        codenomad_windows_install::run_uninstall_if_asked(
            &codenomad_windows_install::Product::release(
                version.unwrap_or(env!("CARGO_PKG_VERSION")),
            ),
        );
        rune::set_app_icon_resource(1);
    }
    #[cfg(feature = "test-support")]
    if probes::dispatch() {
        return;
    }
    #[cfg(not(feature = "test-support"))]
    if std::env::args().any(|arg| {
        arg.starts_with("--probe-")
            || arg == "--test-support-info"
            || arg.starts_with("--gallery-")
            || arg == "--scene"
            || arg.starts_with("--scene=")
    }) {
        eprintln!("Qualification commands require the test-support feature");
        std::process::exit(2);
    }
    #[cfg(feature = "test-support")]
    if platform::has_flag("--gallery-action-menu") {
        gallery::action_menu::run();
        return;
    }
    #[cfg(feature = "test-support")]
    if platform::has_flag("--gallery-reader") {
        gallery::reader::run();
        return;
    }
    #[cfg(feature = "test-support")]
    if platform::has_flag("--gallery-window-close") {
        gallery::run();
        return;
    }
    #[cfg(feature = "test-support")]
    if platform::has_flag("--gallery-shell") {
        gallery::shell::run();
        return;
    }
    #[cfg(all(feature = "test-support", not(mobile)))]
    if platform::has_flag("--gallery-preferences") {
        settings::gallery();
        return;
    }
    platform::automation::init_startup_handoff();
    #[cfg(not(mobile))]
    if let Err(error) = platform::data_profiles::active() {
        eprintln!("{error}");
        std::process::exit(2);
    }
    if !platform::launch::enter() {
        return;
    }
    #[cfg(not(mobile))]
    if !platform::window_restore::enter() {
        return;
    }
    #[cfg(not(mobile))]
    if !rune_theme_codenomad::shell::is_headless() {
        platform::data_profiles::presence::start();
    }
    rune_theme_codenomad::automation::register_fast_exit(on_fast_exit);
    run_app();
    platform::updater::finish_pending_install();
    #[cfg(not(mobile))]
    platform::data_profiles::presence::finish();
    platform::automation::finish_pending_relaunch();
}
#[cfg(not(target_arch = "wasm32"))]
fn on_fast_exit() {
    platform::window_placement::save();
    #[cfg(not(mobile))]
    platform::window_restore::finish();
    platform::data_profiles::finish_relaunch();
    platform::finish();
    platform::updater::finish_pending_install();
    #[cfg(not(mobile))]
    platform::data_profiles::presence::finish();
    platform::automation::finish_pending_relaunch();
}
#[cfg(target_arch = "wasm32")]
fn main() {
    platform::apply_web_tab_title();
    run_app();
}
fn run_app() {
    platform::titlebar::run(
        AppSpec {
            setup: Some(setup),
            poll: Some(poll),
            on_key: Some(|s, event, tx| {
                strings::with_locale(settings::app_locale(s), || shell::keys(s, event, tx))
            }),
            #[cfg(feature = "test-support")]
            scenes: &[
                ("synthetic", |s| {
                    s.messages = transport::synthetic();
                    s.phase = Phase::Ready;
                }),
                #[cfg(not(target_arch = "wasm32"))]
                ("transcript", transcript::load_scene),
                #[cfg(not(target_arch = "wasm32"))]
                ("transcript-loopback", transcript::load_loopback_scene),
                #[cfg(not(target_arch = "wasm32"))]
                ("git-changes", probes::git_scene::changes),
                #[cfg(not(target_arch = "wasm32"))]
                ("git-commits", probes::git_scene::commits),
            ],
            ..layout::app_spec(platform::desktop_window_title(), init, view)
        },
        |s, tx| {
            #[cfg(not(target_arch = "wasm32"))]
            platform::close_reason::log_close();
            s.notifications.clear_badge();
            #[cfg(any(windows, target_os = "linux"))]
            s.titlebar_menu.close_devtools();
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            s.preview.native_browser_hold.close();
            #[cfg(not(target_arch = "wasm32"))]
            platform::window_placement::save();
            #[cfg(not(target_arch = "wasm32"))]
            platform::automation::on_close();
            #[cfg(not(target_arch = "wasm32"))]
            platform::launch::release(s);
            platform::wake_lock::release(&mut s.wake_lock);
            files::html_preview::close(s);
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            files::detached::shutdown(s);
            preview::close_all(s);
            settings::close(s);
            workspace::finish(s, tx);
            #[cfg(not(target_arch = "wasm32"))]
            workspace::release_window_store(s);
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            platform::window_restore::close(
                rune_theme_codenomad::shell::application_quitting()
                    || platform::updater::has_pending_install(),
            );
        },
    );
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    platform::window_restore::finish();
    #[cfg(not(target_arch = "wasm32"))]
    platform::data_profiles::finish_relaunch();
    platform::finish();
}

#[cfg(test)]
mod state_layout_tests;
#[cfg(test)]
mod test_ui;
