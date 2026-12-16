//! Manifest permissions and `@codenomad` host method catalogue.

/// One capability of the application, by the name a manifest's `permissions` gives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    SessionContext,
    SessionImagesRead,
    SessionImagesPrompts,
    ComposerPrefill,
    ImagesConversation,
    OpenCodeAgents,
    PanelPreferences,
    RepositoryWorkItemsRead,
    RepositoryWorktreesRead,
    RepositoryWorktreesWrite,
    PanelNotes,
    IntegrationViewport,
    PluginData,
    PluginActions,
    PanelClipboard,
    PanelLinks,
}

impl Permission {
    pub const ALL: [Permission; 16] = [
        Permission::SessionContext,
        Permission::SessionImagesRead,
        Permission::SessionImagesPrompts,
        Permission::ComposerPrefill,
        Permission::ImagesConversation,
        Permission::OpenCodeAgents,
        Permission::PanelPreferences,
        Permission::RepositoryWorkItemsRead,
        Permission::RepositoryWorktreesRead,
        Permission::RepositoryWorktreesWrite,
        Permission::PanelNotes,
        Permission::IntegrationViewport,
        Permission::PluginData,
        Permission::PluginActions,
        Permission::PanelClipboard,
        Permission::PanelLinks,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Permission::SessionContext => "session.context",
            Permission::SessionImagesRead => "session.images.read",
            Permission::SessionImagesPrompts => "session.images.prompts",
            Permission::ComposerPrefill => "composer.prefill",
            Permission::ImagesConversation => "images.conversation",
            Permission::OpenCodeAgents => "opencode.agents",
            Permission::PanelPreferences => "panel.preferences",
            Permission::RepositoryWorkItemsRead => "repository.workItems.read",
            Permission::RepositoryWorktreesRead => "repository.worktrees.read",
            Permission::RepositoryWorktreesWrite => "repository.worktrees.write",
            Permission::PanelNotes => "panel.notes",
            Permission::IntegrationViewport => "integration.viewport",
            Permission::PluginData => "plugin.data",
            Permission::PluginActions => "plugin.actions",
            Permission::PanelClipboard => "panel.clipboard",
            Permission::PanelLinks => "panel.links",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Permission::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// One call a script makes through `@codenomad`, as `codenomad.<namespace>.<function>(input)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    ImagesStatus,
    ImagesList,
    ComposerPrefill,
    ConversationStatus,
    ConversationOpen,
    ConversationStartNew,
    PreferencesGet,
    PreferencesSet,
    WorkItemsList,
    WorkItemsOpen,
    WorktreesList,
    WorktreesOpen,
    ViewportState,
    ViewportFrame,
    ViewportInput,
    NotesGet,
    NotesSet,
    NotesList,
    NotesDelete,
    NotesOpen,
    PluginGetData,
    PluginAction,
    ClipboardWriteText,
    LinksOpen,
}

/// Where each method lives in `@codenomad` and the permission that puts it there.
pub(crate) const METHODS: [(Permission, &str, &str, Method); 24] = [
    (
        Permission::SessionImagesRead,
        "images",
        "status",
        Method::ImagesStatus,
    ),
    (
        Permission::SessionImagesRead,
        "images",
        "list",
        Method::ImagesList,
    ),
    (
        Permission::ComposerPrefill,
        "composer",
        "prefill",
        Method::ComposerPrefill,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "status",
        Method::ConversationStatus,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "open",
        Method::ConversationOpen,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "startNew",
        Method::ConversationStartNew,
    ),
    (
        Permission::PanelPreferences,
        "preferences",
        "get",
        Method::PreferencesGet,
    ),
    (
        Permission::PanelPreferences,
        "preferences",
        "set",
        Method::PreferencesSet,
    ),
    (
        Permission::RepositoryWorkItemsRead,
        "workItems",
        "list",
        Method::WorkItemsList,
    ),
    (
        Permission::RepositoryWorkItemsRead,
        "workItems",
        "open",
        Method::WorkItemsOpen,
    ),
    (
        Permission::RepositoryWorktreesRead,
        "worktrees",
        "list",
        Method::WorktreesList,
    ),
    (
        Permission::RepositoryWorktreesWrite,
        "worktrees",
        "open",
        Method::WorktreesOpen,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "state",
        Method::ViewportState,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "frame",
        Method::ViewportFrame,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "input",
        Method::ViewportInput,
    ),
    (Permission::PanelNotes, "notes", "get", Method::NotesGet),
    (Permission::PanelNotes, "notes", "set", Method::NotesSet),
    (Permission::PanelNotes, "notes", "list", Method::NotesList),
    (
        Permission::PanelNotes,
        "notes",
        "delete",
        Method::NotesDelete,
    ),
    (Permission::PanelNotes, "notes", "open", Method::NotesOpen),
    (
        Permission::PluginData,
        "plugin",
        "getData",
        Method::PluginGetData,
    ),
    (
        Permission::PluginActions,
        "plugin",
        "action",
        Method::PluginAction,
    ),
    (
        Permission::PanelClipboard,
        "clipboard",
        "writeText",
        Method::ClipboardWriteText,
    ),
    (Permission::PanelLinks, "links", "open", Method::LinksOpen),
];
