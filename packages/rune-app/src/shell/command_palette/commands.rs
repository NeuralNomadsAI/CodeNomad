use super::{
    actions,
    search::{self, FieldRole, MatchRank, PreparedQuery, SearchScratch},
};
use crate::{
    State, launcher,
    platform::workspace_open::{Editor, WorkspaceTarget},
    settings,
    shell::{
        directory_browser, host_supports_remote_control, launcher_replaces_project, notifications,
        shortcuts, sidebar, temporary, workspace_open, worktree_dialogs,
    },
    strings::{locale, t},
    workspace,
};
use rune::Tx;
use rune_theme_codenomad::catalogue;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Category {
    Instance,
    Session,
    AgentModel,
    InputFocus,
    System,
}

impl Category {
    pub(super) fn label(self) -> &'static str {
        t(match self {
            Self::Instance => "commandPalette.category.instance",
            Self::Session => "commandPalette.category.session",
            Self::AgentModel => "commandPalette.category.agentModel",
            Self::InputFocus => "commandPalette.category.inputFocus",
            Self::System => "commandPalette.category.system",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CommandItem {
    pub id: &'static str,
    pub label: Cow<'static, str>,
    pub description: Option<Cow<'static, str>>,
    pub keywords: Cow<'static, str>,
    pub context: Option<&'static str>,
    pub category: Category,
    pub shortcut_id: Option<&'static str>,
    pub disabled: bool,
    pub exact_match: bool,
}

impl CommandItem {
    pub(super) fn shortcut(&self, s: &State) -> Option<String> {
        let id = self.shortcut_id?;
        let label = settings::shortcut_label(s, id);
        (!label.is_empty()).then_some(label)
    }

    pub(super) fn rank(
        &self,
        query: &PreparedQuery,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRank> {
        let mut fields = Vec::with_capacity(8);
        fields.push((FieldRole::Primary, self.label.as_ref()));
        for kw in self
            .keywords
            .split(',')
            .map(str::trim)
            .filter(|kw| !kw.is_empty())
        {
            fields.push((FieldRole::Alias, kw));
        }
        if let Some(desc) = self.description.as_deref().filter(|d| !d.is_empty()) {
            fields.push((FieldRole::Secondary, desc));
        }
        fields.push((FieldRole::Context, self.category.label()));
        if let Some(context) = self.context.filter(|c| !c.is_empty()) {
            fields.push((FieldRole::Context, context));
        }
        query.score_fields(&fields, scratch)
    }
}

fn static_item(
    id: &'static str,
    label: &'static str,
    description: Option<&'static str>,
    keywords: &'static str,
    category: Category,
    shortcut_id: Option<&'static str>,
    disabled: bool,
) -> CommandItem {
    CommandItem {
        id,
        label: Cow::Borrowed(label),
        description: description.map(Cow::Borrowed),
        keywords: Cow::Borrowed(keywords),
        context: None,
        category,
        shortcut_id,
        disabled,
        exact_match: false,
    }
}

pub(super) fn collect(s: &State) -> Vec<CommandItem> {
    let mut items = Vec::new();
    let has_workspace = s.workspace.is_some();
    let tab_count = s.workspace.as_ref().map_or(0, workspace::Ui::tab_count);
    let workspace_ready = workspace::input_ready(s);
    let project_open = shortcuts::has_project(s);
    let session_open = shortcuts::has_active_session(s);
    let launcher_pending = s.screen.launcher().is_some_and(|l| l.pending);
    let session_create_allowed = launcher::can_change_session(s) && !launcher_pending;
    let session_select_allowed = launcher::can_change_session(s)
        && s.screen.launcher().is_some_and(|l| l.can_select_session());

    // Instance commands (exact Solid order from packages/ui/src/lib/hooks/use-commands.ts)
    if has_workspace {
        items.push(static_item(
            "new-instance",
            t("commands.newInstance.label"),
            Some(t("commands.newInstance.description")),
            t("commands.newInstance.keywords"),
            Category::Instance,
            Some("new-instance"),
            !workspace::can_new(s),
        ));
        items.push(static_item(
            "new-temporary-instance",
            t("commands.newTemporaryInstance.label"),
            Some(t("commands.newTemporaryInstance.description")),
            t("commands.newTemporaryInstance.keywords"),
            Category::Instance,
            Some("new-temporary-instance"),
            !temporary::can_create(s),
        ));
        if temporary::can_keep_active(s) {
            items.push(static_item(
                "keep-temporary-instance",
                t("instanceTab.actions.keepTemporary"),
                None,
                t("commands.newTemporaryInstance.keywords"),
                Category::Instance,
                None,
                false,
            ));
        }
        items.push(static_item(
            "close-instance",
            t("commands.closeInstance.label"),
            None,
            t("commands.closeInstance.keywords"),
            Category::Instance,
            Some("close-instance"),
            !workspace::can_close_active(s),
        ));
    }
    if workspace_open::available() {
        let can_open_workspace = workspace_open::can_open(s);
        let lang = locale();
        items.push(static_item(
            "open-workspace-folder",
            t("commands.openWorkspace.folder.label"),
            Some(t("commands.openWorkspace.folder.description")),
            t("commands.openWorkspace.folder.keywords"),
            Category::Instance,
            Some("open-workspace-folder"),
            !can_open_workspace,
        ));
        items.push(static_item(
            "open-workspace-terminal",
            t("commands.openWorkspace.terminal.label"),
            Some(t("commands.openWorkspace.terminal.description")),
            t("commands.openWorkspace.terminal.keywords"),
            Category::Instance,
            Some("open-workspace-terminal"),
            !can_open_workspace,
        ));
        let editor_keywords = t("commands.openWorkspace.editor.keywords");
        for editor in Editor::ALL {
            let name = editor.display_name();
            items.push(CommandItem {
                id: editor.command_id(),
                label: Cow::Owned(catalogue::format(
                    lang,
                    "commands.openWorkspace.editor.label",
                    &[("editor", name)],
                )),
                description: Some(Cow::Owned(catalogue::format(
                    lang,
                    "commands.openWorkspace.editor.description",
                    &[("editor", name)],
                ))),
                keywords: Cow::Owned(format!("{name},{editor_keywords}")),
                context: None,
                category: Category::Instance,
                shortcut_id: Some(editor.command_id()),
                disabled: !can_open_workspace,
                exact_match: false,
            });
        }
    }
    if has_workspace {
        let can_switch = tab_count > 1 && workspace::can_switch_tabs(s);
        items.push(static_item(
            "next-instance",
            t("commands.nextInstance.label"),
            None,
            t("commands.nextInstance.keywords"),
            Category::Instance,
            Some("instance-next"),
            !can_switch,
        ));
        items.push(static_item(
            "previous-instance",
            t("commands.previousInstance.label"),
            None,
            t("commands.previousInstance.keywords"),
            Category::Instance,
            Some("instance-prev"),
            !can_switch,
        ));
    }
    if has_workspace || settings::bound_backend(s).is_some() {
        let opencode_admin = s
            .screen
            .launcher()
            .and_then(|l| l.connection.as_ref())
            .is_some_and(|backend| backend.client.supports("opencode-admin"));
        items.push(CommandItem {
            id: "switch-to-info",
            label: Cow::Borrowed(t("settings.opencode.logs.title")),
            description: Some(Cow::Borrowed(t("settings.opencode.logs.info"))),
            keywords: Cow::Owned(format!(
                "{},{}",
                t("settings.nav.opencode"),
                t("commands.instanceInfo.keywords")
            )),
            context: Some(t("settings.title")),
            category: Category::Instance,
            shortcut_id: Some("switch-to-info"),
            disabled: !opencode_admin,
            exact_match: false,
        });
    }
    if launcher_replaces_project(s)
        && s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_some() && !l.authentication_required)
    {
        items.push(static_item(
            "browse-folder",
            t("hotkeys.action.browse-folder"),
            None,
            t("commands.newInstance.keywords"),
            Category::Instance,
            Some("browse-folder"),
            !workspace_ready || launcher_pending,
        ));
    }

    // Session commands
    if project_open {
        let can_create_session = session_create_allowed
            && !crate::git::placement_unconfirmed(s)
            && s.screen.launcher().is_some_and(|l| {
                !l.creation_uncertain && l.connection.is_some() && l.project.is_some()
            });
        items.push(static_item(
            "new-session",
            t("commands.newSession.label"),
            Some(t("commands.newSession.description")),
            t("commands.newSession.keywords"),
            Category::Session,
            Some("session-new"),
            !can_create_session,
        ));
        if session_open {
            items.push(static_item(
                "close-session",
                t("commands.closeSession.label"),
                Some(t("commands.closeSession.description")),
                t("commands.closeSession.keywords"),
                Category::Session,
                Some("close-session"),
                !launcher::can_close_session(s),
            ));
        }
        items.push(static_item(
            "cleanup-blank-sessions",
            t("commands.scrubSessions.label"),
            Some(t("commands.scrubSessions.description")),
            t("commands.scrubSessions.keywords"),
            Category::Session,
            Some("cleanup-blank-sessions"),
            !super::super::blank_cleanup::can_start(s),
        ));
        if sidebar::has_multiple_visible_sessions(s) {
            items.push(static_item(
                "next-session",
                t("commands.nextSession.label"),
                None,
                t("commands.nextSession.keywords"),
                Category::Session,
                Some("session-next"),
                !session_select_allowed,
            ));
            items.push(static_item(
                "previous-session",
                t("commands.previousSession.label"),
                None,
                t("commands.previousSession.keywords"),
                Category::Session,
                Some("session-prev"),
                !session_select_allowed,
            ));
        }
    }
    if crate::timeline::search::available(s) {
        items.push(static_item(
            "session-search",
            t("hotkeys.action.session-search"),
            None,
            t("messageSection.search.ariaLabel"),
            Category::Session,
            Some("session-search"),
            false,
        ));
    }
    if session_open {
        items.push(static_item(
            "user-message-prev",
            t("commands.previousUserMessage.label"),
            None,
            t("commands.previousUserMessage.keywords"),
            Category::Session,
            Some("user-message-prev"),
            !crate::chat::reading::can_jump_user(s, true),
        ));
        items.push(static_item(
            "user-message-next",
            t("commands.nextUserMessage.label"),
            None,
            t("commands.nextUserMessage.keywords"),
            Category::Session,
            Some("user-message-next"),
            !crate::chat::reading::can_jump_user(s, false),
        ));
        items.push(CommandItem {
            id: "compact",
            label: Cow::Borrowed(t("commands.compactSession.label")),
            description: Some(Cow::Borrowed(t("commands.compactSession.description"))),
            keywords: Cow::Owned(format!(
                "/compact,{}",
                t("commands.compactSession.keywords")
            )),
            context: None,
            category: Category::Session,
            shortcut_id: Some("compact"),
            disabled: !actions::can_compact(s),
            exact_match: false,
        });
        items.push(static_item(
            "export-session",
            t("commands.exportSession.label"),
            None,
            t("commands.exportSession.keywords"),
            Category::Session,
            None,
            !super::export::available(s),
        ));
        items.push(static_item(
            "remove-session-tools-and-reasoning",
            t("commands.removeSessionTechnicalParts.label"),
            Some(t("commands.removeSessionTechnicalParts.description")),
            t("commands.removeSessionTechnicalParts.keywords"),
            Category::Session,
            Some("remove-session-tools-and-reasoning"),
            !actions::can_prune(s),
        ));
        items.push(CommandItem {
            id: "undo",
            label: Cow::Borrowed(t("commands.undoLastMessage.label")),
            description: Some(Cow::Borrowed(t("commands.undoLastMessage.description"))),
            keywords: Cow::Owned(format!("/undo,{}", t("commands.undoLastMessage.keywords"))),
            context: None,
            category: Category::Session,
            shortcut_id: Some("undo"),
            disabled: !actions::can_undo(s),
            exact_match: false,
        });
        items.push(CommandItem {
            id: "redo",
            label: Cow::Borrowed(t("commands.redoLastMessage.label")),
            description: Some(Cow::Borrowed(t("commands.redoLastMessage.description"))),
            keywords: Cow::Owned(format!("/redo,{}", t("commands.redoLastMessage.keywords"))),
            context: None,
            category: Category::Session,
            shortcut_id: Some("redo"),
            disabled: !actions::can_redo(s),
            exact_match: false,
        });
    }
    if project_open {
        items.push(static_item(
            "create-worktree",
            t("instanceShell.worktree.create.fromCurrentBranch"),
            Some(t("instanceShell.worktree.create.description")),
            t("instanceShell.worktree.create.action"),
            Category::Session,
            None,
            !worktree_dialogs::can_create(s),
        ));
        items.push(static_item(
            "delete-worktree",
            t("instanceShell.worktree.delete.action"),
            Some(t("instanceShell.worktree.delete.description")),
            t("instanceShell.worktree.delete.action"),
            Category::Session,
            None,
            worktree_dialogs::deletable_current(s).is_none(),
        ));
    }

    // Agent & Model commands (Solid order: Model, Variant, Agent)
    if session_open {
        items.push(static_item(
            "open-model-selector",
            t("commands.openModelSelector.label"),
            None,
            t("commands.openModelSelector.keywords"),
            Category::AgentModel,
            Some("focus-model"),
            !crate::composer::view::can_open_model_selector(s),
        ));
        items.push(static_item(
            "open-variant-selector",
            t("commands.selectModelVariant.label"),
            Some(t("commands.selectModelVariant.description")),
            t("commands.selectModelVariant.keywords"),
            Category::AgentModel,
            Some("focus-variant"),
            !crate::composer::view::can_open_thinking_selector(s),
        ));
        items.push(static_item(
            "open-agent-selector",
            t("commands.openAgentSelector.label"),
            None,
            t("commands.openAgentSelector.keywords"),
            Category::AgentModel,
            Some("open-agent-selector"),
            !crate::composer::view::can_open_agent_selector(s),
        ));
    }

    // Input & Focus commands
    if session_open {
        items.push(static_item(
            "clear-input",
            t("commands.clearInput.label"),
            None,
            t("commands.clearInput.keywords"),
            Category::InputFocus,
            Some("clear-input"),
            launcher::pending_selection(s).is_some() || !crate::composer::menu::can_clear(s),
        ));
    }

    // System commands
    if project_open {
        items.push(static_item(
            "toggle-left-panel",
            t("window.menu.leftPanel"),
            None,
            "",
            Category::System,
            None,
            false,
        ));
        items.push(static_item(
            "toggle-right-panel",
            t("window.menu.rightPanel"),
            None,
            "",
            Category::System,
            None,
            false,
        ));
    }
    items.push(static_item(
        "open-notifications",
        t("toastHistory.title"),
        None,
        "",
        Category::System,
        None,
        false,
    ));
    if crate::shell::direct::active_backend(s).is_some() {
        items.push(static_item(
            "open-direct",
            t("direct.command.open"),
            None,
            "",
            Category::System,
            None,
            false,
        ));
    }
    let has_settings_target = has_workspace || settings::bound_backend(s).is_some();
    if has_settings_target {
        let settings_context = Some(t("settings.title"));
        items.push(static_item(
            "open-settings",
            t("settings.title"),
            None,
            t("commands.openSettings.keywords"),
            Category::System,
            None,
            false,
        ));
        items.push(CommandItem {
            id: "open-notification-settings",
            label: Cow::Borrowed(t("commands.openNotificationSettings.label")),
            description: Some(Cow::Borrowed(t(
                "commands.openNotificationSettings.description",
            ))),
            keywords: Cow::Owned(format!(
                "{},{}",
                t("settings.nav.notifications"),
                t("commands.openNotificationSettings.keywords")
            )),
            context: settings_context,
            category: Category::System,
            shortcut_id: None,
            disabled: false,
            exact_match: false,
        });
        items.push(CommandItem {
            id: "open-voice-settings",
            label: Cow::Borrowed(t("voice.live.settings")),
            description: Some(Cow::Borrowed(t("commands.openVoiceSettings.description"))),
            keywords: Cow::Owned(format!(
                "{},{}",
                t("settings.nav.voice"),
                t("commands.openVoiceSettings.keywords")
            )),
            context: settings_context,
            category: Category::System,
            shortcut_id: None,
            disabled: false,
            exact_match: false,
        });
        if host_supports_remote_control(s) {
            items.push(CommandItem {
                id: "open-remote",
                label: Cow::Borrowed(t("settings.nav.remote")),
                description: Some(Cow::Borrowed(t("remoteAccess.title"))),
                keywords: Cow::Owned(format!(
                    "{},{}",
                    t("instanceTabs.remote.title"),
                    t("commands.openRemote.keywords")
                )),
                context: settings_context,
                category: Category::System,
                shortcut_id: None,
                disabled: false,
                exact_match: false,
            });
        }
        items.push(CommandItem {
            id: "open-providers",
            label: Cow::Borrowed(t("settings.nav.providers")),
            description: Some(Cow::Borrowed(t("settings.providers.title"))),
            keywords: Cow::Borrowed(t("commands.openProviders.keywords")),
            context: settings_context,
            category: Category::System,
            shortcut_id: None,
            disabled: false,
            exact_match: false,
        });
    }
    if crate::platform::titlebar::available() {
        items.push(static_item(
            "toggle-fullscreen",
            t("window.menu.native.fullScreen"),
            None,
            "",
            Category::System,
            None,
            false,
        ));
    }
    items.extend(super::behavior::collect(s));
    items.push(static_item(
        "open-help",
        t("commands.openHelp.label"),
        Some(t("commands.openHelp.description")),
        t("commands.openHelp.keywords"),
        Category::System,
        Some("open-help"),
        false,
    ));
    items.push(static_item(
        "open-sponsor",
        t("commands.openSponsor.label"),
        Some(t("commands.openSponsor.description")),
        t("commands.openSponsor.keywords"),
        Category::System,
        Some("open-sponsor"),
        false,
    ));
    if crate::preview::active_session_id(s).is_some() {
        let showing = crate::preview::is_showing_for_active_session(s);
        items.push(static_item(
            "open-web-preview",
            t(if showing {
                "sessionPreview.chat.button"
            } else {
                "sessionPreview.open.button"
            }),
            Some(t("sessionPreview.title")),
            t("commands.openWebPreview.keywords"),
            Category::Session,
            None,
            false,
        ));
    }
    if has_settings_target {
        items.push(CommandItem {
            id: "open-sidecars",
            label: Cow::Borrowed(t("settings.nav.sidecars")),
            description: Some(Cow::Borrowed(t("sidecars.settings.listTitle"))),
            keywords: Cow::Borrowed(t("commands.openSidecars.keywords")),
            context: Some(t("settings.title")),
            category: Category::System,
            shortcut_id: None,
            disabled: false,
            exact_match: false,
        });
    }
    items.push(CommandItem {
        id: "open-about",
        label: Cow::Borrowed(t("commands.openAbout.label")),
        description: Some(Cow::Borrowed(t("commands.openAbout.description"))),
        keywords: Cow::Owned(format!(
            "{},{}",
            t("settings.nav.info"),
            t("commands.openAbout.keywords")
        )),
        context: Some(t("settings.title")),
        category: Category::System,
        shortcut_id: Some("open-about"),
        disabled: false,
        exact_match: false,
    });

    items
}

pub(super) fn filter(query: &str, mut items: Vec<CommandItem>) -> Vec<CommandItem> {
    items.sort_by_key(|item| item.category);
    let Some(scored) = search::rank_scored(locale(), query, &items, |prepared, scratch, item| {
        item.rank(prepared, scratch)
    }) else {
        return items;
    };
    let mut category_order = Vec::with_capacity(5);
    for &(index, _) in &scored {
        let cat = items[index].category;
        if !category_order.contains(&cat) {
            category_order.push(cat);
        }
    }
    let mut slots: Vec<Option<CommandItem>> = items.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(scored.len());
    for cat in category_order {
        for &(index, rank) in &scored {
            if slots[index]
                .as_ref()
                .is_some_and(|item| item.category == cat)
                && let Some(mut item) = slots[index].take()
            {
                item.exact_match = rank.is_exact();
                ordered.push(item);
            }
        }
    }
    ordered
}

pub(super) fn execute(s: &mut State, id: &str, tx: &mut Tx) {
    match id {
        "new-instance" => {
            if workspace::can_new(s) {
                workspace::new_tab(s, tx);
            }
        }
        "new-temporary-instance" => {
            temporary::create(s, tx);
        }
        "keep-temporary-instance" => {
            temporary::keep_active(s, tx);
        }
        "close-instance" => {
            if let Some(key) = s.workspace.as_ref().map(|ui| ui.active_key().to_owned()) {
                workspace::close(s, &key, tx);
            }
        }
        "next-instance" => workspace::select_relative(s, true, tx),
        "previous-instance" => workspace::select_relative(s, false, tx),
        "switch-to-info" => settings::open_opencode(s),
        "open-workspace-folder" => {
            workspace_open::open(s, WorkspaceTarget::Folder);
        }
        "open-workspace-terminal" => {
            workspace_open::open(s, WorkspaceTarget::Terminal);
        }
        "open-workspace-editor-vscode" => {
            workspace_open::open(s, WorkspaceTarget::Editor(Editor::VsCode));
        }
        "open-workspace-editor-cursor" => {
            workspace_open::open(s, WorkspaceTarget::Editor(Editor::Cursor));
        }
        "open-workspace-editor-zed" => {
            workspace_open::open(s, WorkspaceTarget::Editor(Editor::Zed));
        }
        "open-workspace-editor-vscodium" => {
            workspace_open::open(s, WorkspaceTarget::Editor(Editor::VsCodium));
        }
        "open-web-preview" => {
            crate::preview::toggle_active_session(s, tx);
        }
        "open-sidecars" => {
            settings::open_sidecars(s);
        }
        "browse-folder" => {
            if workspace::input_ready(s) && s.screen.launcher().is_some_and(|l| !l.pending) {
                if crate::launcher::local_picker(s) {
                    crate::launcher::browse_local(s, tx);
                } else {
                    directory_browser::open(s, None, tx);
                }
            }
        }
        "new-session" => launcher::create_blank(s),
        "close-session" => {
            launcher::close_session(s, tx);
        }
        "cleanup-blank-sessions" => {
            super::super::blank_cleanup::open_confirm(s, None, tx);
        }
        "next-session" => shortcuts::select_relative_session(s, true, tx),
        "previous-session" => shortcuts::select_relative_session(s, false, tx),
        "session-search" => crate::timeline::search::open(s, tx),
        "user-message-prev" => {
            crate::chat::reading::jump_user(s, true, tx);
        }
        "user-message-next" => {
            crate::chat::reading::jump_user(s, false, tx);
        }
        "compact" => actions::run_compact(s, tx),
        "remove-session-tools-and-reasoning" => {
            actions::run_remove_technical_parts(s, None, tx);
        }
        "undo" => actions::run_undo(s, tx),
        "redo" => actions::run_redo(s, tx),
        "create-worktree" => {
            let _ = worktree_dialogs::open_create(s, None, tx);
        }
        "open-agent-selector" | "open-model-selector" | "open-variant-selector" => {
            let _ = shortcuts::open_selector(s, id, tx);
        }
        "clear-input" => crate::composer::menu::clear(s, tx),
        "toggle-left-panel" => crate::shell::toggle_panel(s, 0, tx),
        "toggle-right-panel" => crate::shell::toggle_panel(s, 1, tx),
        "open-notifications" => notifications::open_history(s, tx),
        "open-direct" => crate::shell::direct::open_inbox(s, tx),
        "open-settings" => settings::open_preferences(s),
        "open-notification-settings" => settings::open_notifications(s),
        "open-voice-settings" => settings::open_voice(s),
        "open-remote" => {
            if host_supports_remote_control(s) {
                settings::open_remote(s);
            }
        }
        "open-providers" => settings::open_providers(s),
        "open-help" => shortcuts::open_help_home(s, tx),
        "open-sponsor" => shortcuts::open_sponsor_page(s, tx),
        "open-about" => shortcuts::open_about(s),
        "toggle-fullscreen" if crate::platform::titlebar::available() => {
            crate::platform::titlebar::toggle_full_screen(tx);
        }
        _ => super::behavior::execute(s, id),
    }
}
