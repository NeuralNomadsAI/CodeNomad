use super::{launcher_replaces_project, notifications, sidebar};
use crate::{State, launcher, settings, workspace};
use rune::{Key, KeyEvent, Tx, edit::TextEdit};

const APP_TAB_IDS: [&str; 9] = [
    "app-tab-1",
    "app-tab-2",
    "app-tab-3",
    "app-tab-4",
    "app-tab-5",
    "app-tab-6",
    "app-tab-7",
    "app-tab-8",
    "app-tab-9",
];

const SESSION_TAB_IDS: [&str; 9] = [
    "session-tab-1",
    "session-tab-2",
    "session-tab-3",
    "session-tab-4",
    "session-tab-5",
    "session-tab-6",
    "session-tab-7",
    "session-tab-8",
    "session-tab-9",
];

pub(crate) fn modal_open(s: &State) -> bool {
    crate::preview::comment_dialog_open(s) || other_modal_open(s)
}

fn other_modal_open(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    if crate::panel_scripts::worktree_confirmation_open(s) {
        return true;
    }
    settings::blocks_shell_shortcuts(s)
        || super::blank_cleanup::is_open(s)
        || super::temporary::is_open(s)
        || super::directory_browser::is_open(s)
        || super::new_instance_launcher::is_open(s)
        || super::session_actions::is_open(s)
        || super::worktree_dialogs::is_open(s)
        || super::tab_rename::is_open(s)
        || super::command_palette::is_open(s)
        || notifications::history_open(s)
        || crate::files::modal_open(s)
        || crate::git::modal_open(s)
        || workspace::mission_confirmation(s).is_some()
        || workspace::mission_delete_open(s)
        || (s.status_services.customize.popover_open
            && s.status_services.customize.confirm_disable_missions)
        || s.status_services.confirm_open()
        || s.transcript_display
            .messages
            .error_dialog_open(&s.input_scope)
        || (!s.screen.is_launcher()
            && (s
                .transcript_display
                .messages
                .confirmation_open(&s.input_scope)
                || s.transcript_display.pictures.preview_open()))
}

pub(crate) fn overlay_open(s: &State) -> bool {
    s.titlebar_menu.is_open()
        || s.shell.has_menu_open()
        || s.status_services.customize.popover_open
        || s.composer.picker.open()
        || s.composer.agent_picker.is_some()
        || s.composer.thinking_picker.is_some()
        || s.agent.as_ref().is_some_and(|a| a.picker)
        || crate::git::overlay_open(s)
        || crate::timeline::search::overlay_open(s)
        || crate::launcher::recent_menu_open(s)
        || s.popup_fallback.is_some()
        || (!s.screen.is_launcher() && s.transcript_display.messages.menu_open())
}

pub(crate) fn occludes_preview(s: &State) -> bool {
    other_modal_open(s)
        || overlay_open(s)
        || s.composer.aside.open
        || (!crate::preview::is_active_sidecar(s)
            && crate::preview::is_showing_for_active_session(s)
            && crate::timeline::search::is_open(s))
}

pub(crate) fn any_editor_composing(s: &State) -> bool {
    s.draft.is_composing()
        || s.composer.aside.question.is_composing()
        || crate::preview::is_composing(s)
        || super::directory_browser::is_composing(s)
        || super::new_instance_launcher::is_composing(s)
        || super::session_actions::is_composing(s)
        || super::worktree_dialogs::is_composing(s)
        || super::tab_rename::is_composing(s)
        || super::command_palette::is_composing(s)
        || s.files.as_ref().is_some_and(|ui| {
            ui.document.edit().is_composing()
                || (ui.presentation.search.open && ui.presentation.search.query.is_composing())
        })
        || crate::git::is_composing(s)
        || workspace::missions_composing(s)
        || crate::timeline::search::is_composing(s)
        || s.screen.launcher().is_some_and(|l| {
            l.address.is_composing()
                || l.password.is_composing()
                || l.server_add.input.is_composing()
                || l.title.is_composing()
                || l.search.is_composing()
                || l.recent_query.is_composing()
        })
        || s.agent.as_ref().is_some_and(|a| {
            (a.picker && a.search.is_composing())
                || a.reasons.values().any(TextEdit::is_composing)
                || a.drafts
                    .values()
                    .any(|draft| draft.edit.is_composing() || draft.custom.is_composing())
        })
}

fn focused_text_field(s: &State, tx: &Tx) -> bool {
    let focused = tx.focused();
    // Every rune-kit TextInput/TextArea focuses its inner "input" leaf (file-editor included).
    if matches!(focused, Some("input" | "file-editor")) {
        return true;
    }
    #[cfg(target_arch = "wasm32")]
    if focused
        .and_then(|key| key.strip_prefix("input-"))
        .is_some_and(|epoch| epoch.parse().ok() == Some(s.web_composer_input_epoch))
    {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
    false
}

fn focused_non_composer_text_field(s: &State, tx: &Tx) -> bool {
    focused_text_field(s, tx) && !s.draft.focused && !tx.focus_within("composer")
}

fn composer_popup_open(s: &State) -> bool {
    s.shell.has_menu_open()
        || crate::composer::menu::more_open(s)
        || crate::settings::transcript_filters::is_open(s)
        || super::session_actions::sort_open(s)
        || super::session_actions::worktree_filter_open(s)
        || super::session_actions::archive_filter_open(s)
}

fn user_message_jump_allowed(s: &State, tx: &Tx) -> bool {
    if !crate::timeline::conversation_shown(s)
        || composer_popup_open(s)
        || tx.focus_within("file-editor")
        || tx.focus_within("session-sort-filter")
        || tx.focus_within("session-worktree-filter")
        || tx.focus_within("session-archive-filter")
    {
        return false;
    }
    let Some(focused) = tx.focused() else {
        return true;
    };
    !matches!(
        focused,
        "composer-more"
            | "composer-more:trigger"
            | "worktree-selector"
            | crate::shell::HEADER_MENU_TRIGGER
            | crate::shell::TAB_STRIP_MENU_TRIGGER
    ) && !focused.ends_with("-selector")
        && !focused.ends_with("-filter")
        && !focused.ends_with("-trigger")
        && !focused.ends_with(":trigger")
        && !focused.starts_with("mission-picker")
        && !focused.starts_with("mission-one-time-agent-")
        && !focused.starts_with("mission-one-time-model-")
}

pub(super) fn field_key_blocked(s: &State, event: &KeyEvent, tx: &Tx) -> bool {
    let no_command_mod = !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo;
    let is_field_nav = matches!(
        event.key,
        Key::PageUp | Key::PageDown | Key::Insert | Key::ContextMenu
    );
    let is_context_menu = event.mods.shift && event.key == Key::Function(10);
    no_command_mod && (is_field_nav || is_context_menu) && focused_text_field(s, tx)
}

pub(super) fn authentication_required(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.authentication_required)
}

pub(super) fn has_project(s: &State) -> bool {
    !launcher_replaces_project(s) && s.screen.launcher().is_some_and(|l| l.project.is_some())
}

pub(crate) fn is_session_busy(s: &State) -> bool {
    !s.screen.is_launcher()
        && !crate::chat::reader::placement_pending(s)
        && (s.phase.running() || s.agent.as_ref().is_some_and(|a| a.running))
}

pub(crate) fn confirm_escape_abort(s: &mut State, tx: &mut Tx) {
    if crate::chat::reader::placement_pending(s) {
        return;
    }
    const ESCAPE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1000);
    let now = codenomad_client::runtime::Instant::now();
    if let Some(first) = s.composer.escape_abort_at
        && now.duration_since(first) <= ESCAPE_DEBOUNCE
    {
        s.composer.escape_abort_at = None;
        crate::composer::interrupt(s, tx);
    } else {
        s.composer.escape_abort_at = Some(now);
        rune_theme_codenomad::layout::announce_polite(
            tx,
            crate::strings::t("hotkeys.action.session-abort"),
        );
    }
}

pub(super) fn has_active_session(s: &State) -> bool {
    !s.screen.is_launcher()
        && has_project(s)
        && (s.workspace.is_none() || workspace::active_session(s).is_some())
}

fn home_focus_allows_browse(tx: &Tx) -> bool {
    match tx.focused() {
        None => true,
        Some(key) if key.ends_with("/input") => false,
        Some(
            "browse" | "browse-folders" | "open-folder" | "new-temporary-tab" | "refresh-projects",
        ) => true,
        Some(key) => {
            (key.starts_with("project-") && !key.starts_with("project-tabs-"))
                || key.starts_with("recent-")
                || key.starts_with("launcher-")
        }
    }
}

fn can_browse_home(s: &State, tx: &Tx) -> bool {
    launcher_replaces_project(s)
        && !focused_text_field(s, tx)
        && home_focus_allows_browse(tx)
        && s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.authentication_required)
}

enum Action {
    OpenCommandPalette,
    BrowseFolder,
    RenameInstance(String),
    OpenWorkspace(crate::platform::workspace_open::WorkspaceTarget),
    NewInstance,
    NewTemporaryInstance,
    CloseInstance,
    InstancePrev,
    InstanceNext,
    AppTab(usize),
    SessionTab(usize),
    SessionNew,
    SessionPrev,
    SessionNext,
    SwitchToInfo,
    SessionAbort,
    PromptBlur,
    PreviousUserMessage,
    NextUserMessage,
    ClearInput,
    FocusInput,
    SessionBackground,
    CloseSession,
    CleanupBlankSessions,
    OpenAgentSelector,
    FocusModel,
    FocusVariant,
    CompactSession,
    RemoveSessionTechnicalParts,
    UndoLastMessage,
    RedoLastMessage,
    QuickPreference(settings::quick_preferences::QuickPreference),
    OpenHelp,
    OpenSponsor,
    OpenAbout,
}

#[derive(Clone, Copy)]
enum HelpPage {
    Home,
    Sponsor,
}

fn reserved_shell_key(event: &KeyEvent) -> bool {
    let no_command_mod = !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo;
    no_command_mod && event.key == Key::Function(6)
}

pub(super) fn accelerators_blocked(s: &State) -> bool {
    authentication_required(s)
        || overlay_open(s)
        || crate::preview::viewport_picker_open(s)
        || any_editor_composing(s)
}

pub(crate) fn global_blocked(s: &State, event: &KeyEvent, tx: &Tx) -> bool {
    accelerators_blocked(s) || reserved_shell_key(event) || field_key_blocked(s, event, tx)
}

pub(crate) fn dispatch(s: &mut State, event: &KeyEvent, tx: &mut Tx, repeat: bool) -> bool {
    if global_blocked(s, event, tx) {
        return false;
    }
    let browse_home = can_browse_home(s, tx);
    let rename_tab = tx
        .focused()
        .and_then(|key| key.strip_prefix("t-"))
        .filter(|tab_key| workspace::tab_rename_seed(s, tab_key).is_some())
        .map(str::to_owned);
    let can_open_workspace = super::workspace_open::can_open(s);
    let has_workspace = s.workspace.is_some();
    let project_open = has_project(s);
    let in_chat = !launcher_replaces_project(s) && !s.screen.is_launcher();
    let session_open = project_open && has_active_session(s);
    let conversation_open =
        in_chat && (s.workspace.is_none() || workspace::active_session(s).is_some());
    let cold_switching = crate::launcher::pending_selection(s).is_some();
    let composer_visible = !launcher_replaces_project(s) && s.composer_active() && !cold_switching;
    let session_busy = conversation_open && is_session_busy(s);
    let composer_focused = composer_visible && s.draft.focused;
    let opencode_admin = s
        .screen
        .launcher()
        .and_then(|l| l.connection.as_ref())
        .is_some_and(|backend| backend.client.supports("opencode-admin"));
    let can_cleanup_blank = super::blank_cleanup::can_start(s);
    let Some(action) = settings::match_shortcut(s, event, tx, |matches| {
        if matches("open-command-palette") {
            return Some(Action::OpenCommandPalette);
        }
        if browse_home && matches("browse-folder") {
            return Some(Action::BrowseFolder);
        }
        if let Some(tab_key) = rename_tab.as_ref()
            && matches("instance-rename")
        {
            return Some(Action::RenameInstance(tab_key.clone()));
        }
        if can_open_workspace {
            use crate::platform::workspace_open::{Editor, WorkspaceTarget};
            if matches("open-workspace-folder") {
                return Some(Action::OpenWorkspace(WorkspaceTarget::Folder));
            }
            if matches("open-workspace-terminal") {
                return Some(Action::OpenWorkspace(WorkspaceTarget::Terminal));
            }
            for editor in Editor::ALL {
                if matches(editor.command_id()) {
                    return Some(Action::OpenWorkspace(WorkspaceTarget::Editor(editor)));
                }
            }
        }
        // Match Solid's registration priority: setupTabKeyboardShortcuts,
        // then registerNavigationShortcuts, then commandHotkeyDefinitions.
        if project_open && matches("session-new") {
            return Some(Action::SessionNew);
        }
        if has_workspace {
            if matches("new-instance") {
                return Some(Action::NewInstance);
            }
            if matches("close-instance") {
                return Some(Action::CloseInstance);
            }
        }
        if session_open && matches("close-session") {
            return Some(Action::CloseSession);
        }
        for index in 0..9 {
            if has_workspace && matches(APP_TAB_IDS[index]) {
                return Some(Action::AppTab(index));
            }
            if project_open && matches(SESSION_TAB_IDS[index]) {
                return Some(Action::SessionTab(index));
            }
        }
        if has_workspace {
            if matches("instance-prev") {
                return Some(Action::InstancePrev);
            }
            if matches("instance-next") {
                return Some(Action::InstanceNext);
            }
        }
        if project_open {
            if matches("session-prev") {
                return Some(Action::SessionPrev);
            }
            if matches("session-next") {
                return Some(Action::SessionNext);
            }
        }
        if opencode_admin && matches("switch-to-info") {
            return Some(Action::SwitchToInfo);
        }
        if session_busy && matches("session-abort") {
            return Some(Action::SessionAbort);
        }
        if composer_focused && !session_busy && matches("prompt-blur") {
            return Some(Action::PromptBlur);
        }
        if conversation_open && !cold_switching && user_message_jump_allowed(s, tx) {
            if matches("user-message-prev") && crate::chat::reading::can_jump_user(s, true) {
                return Some(Action::PreviousUserMessage);
            }
            if matches("user-message-next") && crate::chat::reading::can_jump_user(s, false) {
                return Some(Action::NextUserMessage);
            }
        }
        if composer_visible
            && !composer_popup_open(s)
            && !s.composer.picker.open()
            && !focused_non_composer_text_field(s, tx)
            && matches("clear-input")
        {
            return Some(Action::ClearInput);
        }
        if composer_visible && matches("focus-input") {
            return Some(Action::FocusInput);
        }
        if session_busy && matches("session-background") {
            return Some(Action::SessionBackground);
        }
        if has_workspace && matches("new-temporary-instance") {
            return Some(Action::NewTemporaryInstance);
        }
        if project_open && can_cleanup_blank && matches("cleanup-blank-sessions") {
            return Some(Action::CleanupBlankSessions);
        }
        if in_chat && !cold_switching && s.agent.is_some() {
            if matches("open-agent-selector") {
                return Some(Action::OpenAgentSelector);
            }
            if matches("focus-model") {
                return Some(Action::FocusModel);
            }
            if matches("focus-variant") {
                return Some(Action::FocusVariant);
            }
        }
        if session_open {
            use super::command_palette::actions;
            if matches("compact") && actions::can_compact(s) {
                return Some(Action::CompactSession);
            }
            if matches("remove-session-tools-and-reasoning") && actions::can_prune(s) {
                return Some(Action::RemoveSessionTechnicalParts);
            }
            if matches("undo") && actions::can_undo(s) {
                return Some(Action::UndoLastMessage);
            }
            if matches("redo") && actions::can_redo(s) {
                return Some(Action::RedoLastMessage);
            }
        }
        if let Some(preference) = super::command_palette::behavior::matching_shortcut(s, matches) {
            return Some(Action::QuickPreference(preference));
        }
        if matches("open-help") {
            return Some(Action::OpenHelp);
        }
        if matches("open-sponsor") {
            return Some(Action::OpenSponsor);
        }
        if matches("open-about") {
            return Some(Action::OpenAbout);
        }
        None
    }) else {
        return false;
    };
    if repeat
        && !matches!(
            action,
            Action::InstancePrev | Action::InstanceNext | Action::SessionPrev | Action::SessionNext
        )
    {
        return true;
    }
    match action {
        Action::OpenCommandPalette => super::command_palette::open(s, tx),
        Action::BrowseFolder => {
            let ready =
                workspace::input_ready(s) && s.screen.launcher().is_some_and(|l| !l.pending);
            if ready {
                if crate::launcher::local_picker(s) {
                    crate::platform::browse(s, tx);
                } else {
                    super::directory_browser::open(s, None, tx);
                }
            }
        }
        Action::RenameInstance(tab_key) => {
            super::tab_rename::open_for_tab(s, &tab_key, tx);
        }
        Action::OpenWorkspace(target) => {
            super::workspace_open::open(s, target);
        }
        Action::NewInstance => {
            if workspace::can_new(s) {
                workspace::new_tab(s, tx);
            }
        }
        Action::NewTemporaryInstance => {
            super::temporary::create(s, tx);
        }
        Action::CloseInstance => {
            if let Some(key) = s.workspace.as_ref().map(|ui| ui.active_key().to_owned()) {
                workspace::close(s, &key, tx);
            }
        }
        Action::InstancePrev => workspace::select_relative(s, false, tx),
        Action::InstanceNext => workspace::select_relative(s, true, tx),
        Action::AppTab(index) => workspace::select_index(s, index, tx),
        Action::SessionTab(index) => select_session_index(s, index, tx),
        Action::SessionNew => launcher::create_blank(s),
        Action::SessionPrev => select_relative_session(s, false, tx),
        Action::SessionNext => select_relative_session(s, true, tx),
        Action::SwitchToInfo => settings::open_opencode(s),
        Action::SessionAbort => confirm_escape_abort(s, tx),
        Action::PromptBlur => {
            s.composer.escape_abort_at = None;
            s.draft.focused = false;
            rune_theme_codenomad::layout::clear_focus(tx);
        }
        Action::PreviousUserMessage => {
            crate::chat::reading::jump_user(s, true, tx);
        }
        Action::NextUserMessage => {
            crate::chat::reading::jump_user(s, false, tx);
        }
        Action::ClearInput => crate::composer::menu::clear(s, tx),
        Action::FocusInput => {
            // A floating panel makes the conversation column inert.
            s.shell.close_floating(tx);
            tx.focus("composer", false);
            tx.scroll_into_view("composer");
        }
        Action::SessionBackground => crate::chat::background_session(s),
        Action::CloseSession => {
            launcher::close_session(s, tx);
        }
        Action::CleanupBlankSessions => {
            super::blank_cleanup::open_confirm(s, None, tx);
        }
        Action::OpenAgentSelector => {
            crate::composer::view::open_agent_selector(s, tx);
        }
        Action::FocusModel => {
            crate::composer::view::open_model_selector(s, tx);
        }
        Action::FocusVariant => {
            crate::composer::view::open_thinking_selector(s, tx);
        }
        Action::CompactSession => super::command_palette::run_compact(s, tx),
        Action::RemoveSessionTechnicalParts => {
            super::command_palette::run_remove_technical_parts(s, None, tx);
        }
        Action::UndoLastMessage => super::command_palette::run_undo(s, tx),
        Action::RedoLastMessage => super::command_palette::run_redo(s, tx),
        Action::QuickPreference(preference) => preference.apply(s),
        Action::OpenHelp => open_help_page(s, tx, HelpPage::Home),
        Action::OpenSponsor => open_help_page(s, tx, HelpPage::Sponsor),
        Action::OpenAbout => open_about(s),
    }
    true
}

pub(crate) fn open_selector(s: &mut State, id: &str, tx: &mut Tx) -> bool {
    match id {
        "open-agent-selector" => {
            crate::composer::view::open_agent_selector(s, tx);
            s.composer.agent_picker.is_some()
        }
        "open-variant-selector" => {
            crate::composer::view::open_thinking_selector(s, tx);
            s.composer.thinking_picker.is_some()
        }
        "open-model-selector" => {
            crate::composer::view::open_model_selector(s, tx);
            s.agent.as_ref().is_some_and(|agent| agent.picker)
        }
        _ => false,
    }
}

fn printable_type_to_focus_text(event: &KeyEvent) -> Option<&str> {
    if event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo {
        return None;
    }
    let Key::Text(text) = &event.key else {
        return None;
    };
    let mut chars = text.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && ch != ' ' && !ch.is_control()).then_some(text.as_str())
}

pub(crate) fn should_type_into_composer(s: &State, event: &KeyEvent, tx: &Tx) -> bool {
    printable_type_to_focus_text(event).is_some() && composer_takes_unfocused_input(s, event, tx)
}

/// Whether a key pressed with the transcript or nothing focused goes to the composer, as the
/// composer keeps the keyboard in the Tauri app.
fn composer_takes_unfocused_input(s: &State, event: &KeyEvent, tx: &Tx) -> bool {
    if s.shell.touch()
        || !s.composer_active()
        || s.composer_editing_locked()
        || s.draft.focused
        || modal_open(s)
        || global_blocked(s, event, tx)
        || s.shell.has_floating()
        || s.shell.has_menu_open()
        || crate::settings::transcript_filters::is_open(s)
        || crate::composer::menu::more_open(s)
        || s.status_services.background_shells.output_dialog.is_some()
        || s.composer.device.busy()
        || crate::chat::reader::placement_pending(s)
    {
        return false;
    }
    matches!(tx.focused(), None | Some("history"))
}

pub(super) fn type_to_focus(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A browser pastes through its own paste event, which needs the key left alone.
    #[cfg(not(target_arch = "wasm32"))]
    if event.edit_command() == Some('v') && composer_takes_unfocused_input(s, event, tx) {
        s.draft.focused = true;
        tx.focus("composer", false);
        tx.scroll_into_view("composer");
        crate::composer::clipboard::request(s, tx);
        return true;
    }
    if !should_type_into_composer(s, event, tx) {
        return false;
    }
    let Some(text) = printable_type_to_focus_text(event) else {
        return false;
    };
    if text == "!" && !s.composer.shell_mode && s.draft.text.is_empty() {
        crate::composer::view::enter_shell_mode(s, tx);
        s.draft.focused = true;
        tx.focus("composer", false);
        tx.scroll_into_view("composer");
        return true;
    }
    s.draft.insert(text);
    crate::composer::view::changed(s, tx);
    s.draft.focused = true;
    tx.focus("composer", false);
    tx.scroll_into_view("composer");
    true
}

pub(crate) fn open_about(s: &mut State) {
    settings::open_info(s);
}

pub(crate) fn open_help_home(s: &mut State, tx: &mut Tx) {
    open_help_page(s, tx, HelpPage::Home);
}

pub(crate) fn open_sponsor_page(s: &mut State, tx: &mut Tx) {
    open_help_page(s, tx, HelpPage::Sponsor);
}

fn open_help_page(s: &mut State, tx: &mut Tx, page: HelpPage) {
    let locale = settings::app_locale(s);
    let url = match page {
        HelpPage::Home => format!("https://codenomad.neuralnomadsai.org/{locale}/"),
        HelpPage::Sponsor => {
            format!("https://codenomad.neuralnomadsai.org/{locale}/sponsor.html")
        }
    };
    let report_failure = move |s: &mut State, url: &str| {
        let locale = settings::app_locale(s);
        crate::strings::with_locale(locale, || {
            let (title, body) = match page {
                HelpPage::Sponsor => (
                    crate::strings::t("commands.openSponsor.label").into(),
                    crate::strings::t("commands.openSponsor.failed").replace("{url}", url),
                ),
                HelpPage::Home => (
                    crate::strings::t("commands.openHelp.label").into(),
                    crate::strings::t("commands.openHelp.failed").into(),
                ),
            };
            notifications::emit_outcome(
                s,
                notifications::Category::Settings,
                Some(title),
                body,
                true,
            );
        });
    };
    let failed_url = url.clone();
    let launch = tx.open_url_then(&url, move |s: &mut State, result, _| {
        if result.is_err() {
            report_failure(s, &failed_url);
        }
    });
    if launch.is_err() {
        report_failure(s, &url);
    }
}

pub(super) fn select_session_index(s: &mut State, index: usize, tx: &mut Tx) {
    if !launcher::can_change_session(s)
        || s.screen.launcher().is_none_or(|l| !l.can_select_session())
    {
        return;
    }
    let Some(target) = sidebar::visible_session_ids(s).into_iter().nth(index) else {
        return;
    };
    launcher::choose(s, target, tx);
}

pub(super) fn select_relative_session(s: &mut State, next: bool, tx: &mut Tx) {
    if !launcher::can_change_session(s)
        || s.screen.launcher().is_none_or(|l| !l.can_select_session())
    {
        return;
    }
    let ids = sidebar::visible_session_ids(s);
    if ids.is_empty() {
        return;
    }
    let current = launcher::pending_selection(s)
        .map(|(id, _)| id)
        .or_else(|| {
            (!s.screen.is_launcher())
                .then(|| {
                    workspace::active_session(s)
                        .or_else(|| s.screen.launcher().and_then(|l| l.visits.current()))
                })
                .flatten()
        });
    let current_index = current.and_then(|id| ids.iter().position(|row| row == id));
    let target = if next {
        match current_index {
            Some(index) => (index + 1) % ids.len(),
            None => 0,
        }
    } else {
        match current_index {
            Some(index) if index > 0 => index - 1,
            _ => ids.len() - 1,
        }
    };
    launcher::choose(s, ids[target].clone(), tx);
}
