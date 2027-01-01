//! Typed commands and authoritative display events, independent of a UI runtime.
use crate::{Message, Wake, history::Page};
use crate::{Receiver, Sender};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryChange {
    pub directory: String,
    pub path: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceEvent {
    StatsChanged {
        workspace_id: String,
        urgent: bool,
    },
    SessionCompacted {
        id: String,
    },
    OpenCodeNotice {
        id: String,
        title: Option<String>,
        body: String,
        error: bool,
        duration_ms: Option<u32>,
    },
    SessionRequest {
        form: bool,
        id: String,
    },
    SessionRequestResolved {
        form: bool,
        id: String,
    },
    SessionExecution {
        notice: Option<String>,
    },
    PermissionModeChanged {
        root: Option<String>,
    },
    CommandsChanged,
    MentionsChanged,
    /// The agents, listed by the `@` mentions and the agent selector.
    AgentsChanged,
    ComposerCataloguesChanged,
    PluginsChanged {
        workspace_id: Option<String>,
        directory: Option<String>,
    },
    SessionGoalChanged {
        workspace_id: String,
        session_id: String,
        snapshot: crate::session_goal::Snapshot,
    },
    McpStatusChanged {
        workspace_id: Option<String>,
    },
    ServicesConfigChanged {
        workspace_id: String,
    },
    ShellExited {
        workspace_id: String,
    },
    SessionJobsChanged {
        workspace_id: String,
        session_id: String,
    },
    NativeStreamStatus {
        workspace_id: String,
        connected: bool,
    },
    MemoryChanged,
    DirectThreadUpdated {
        thread_id: String,
    },
    TelegramStatusUpdated,
    DiscordStatusUpdated,
    SlackStatusUpdated,
    PanelScriptsChanged,
    DeviceRequestsChanged,
    /// A panel script wrote a note: package `id`'s panels read their notes again.
    PanelNotesChanged {
        id: String,
    },
    /// An OpenCode plugin pushed or invalidated data for its panel scripts.
    PanelPluginDataChanged {
        id: Option<String>,
        plugin_id: String,
        scope: String,
        session_id: Option<String>,
    },
    IntegrationCatalogChanged {
        fetched_at: String,
    },
    IntegrationsChanged {
        workspace_id: String,
        session_id: Option<String>,
        directory: Option<String>,
    },
    ProvidersChanged {
        workspace_id: String,
    },
    MissionCatalogChanged {
        workspace_id: String,
    },
    ProviderUsageRefresh(Option<String>),
    UiPreferencesChanged,
    MissionChanged {
        workspace_id: String,
        mission_id: String,
        revision: u64,
    },
    MissionsReconnected {
        workspace_id: String,
    },
    MissionActivityChanged {
        workspace_id: String,
        session_id: Option<String>,
        settled_request: Option<crate::missions::RequestIdentity>,
    },
    PermissionReceiptsChanged {
        message: Option<String>,
    },
    NativeFilesystemChanged {
        workspace_id: String,
    },
    FilesChanged {
        workspace_id: String,
        changes: Vec<DirectoryChange>,
    },
    WorktreesChanged {
        workspace_id: String,
    },
    SessionMoved {
        workspace_id: String,
        session_id: String,
    },
    TemporaryChanged {
        folders: Vec<String>,
    },
    SidecarUpdated(crate::sidecars::SideCar),
    SidecarRemoved {
        id: String,
    },
    Stopped {
        workspace_id: String,
        deleted: bool,
        temporary_retained: bool,
    },
}
#[derive(Debug)]
pub enum Command {
    Prompt(crate::prompt::Prompt),
    Slash {
        attempt: String,
        name: String,
        text: String,
        instructions: Option<crate::session_instructions::SessionInstructions>,
    },
    Goal {
        action: crate::session_goal::Action,
        instructions: crate::session_instructions::SessionInstructions,
        settled: Sender<Result<(), crate::session_goal::CommandError>>,
    },
    Shell {
        attempt: String,
        command: String,
        instructions: Option<crate::session_instructions::SessionInstructions>,
    },
    Older,
    Page(HistoryEdge, Receiver<()>),
    BackfillOlder(Receiver<()>),
    Anchor(crate::timeline::Jump),
    SyncInbox(u64),
    Latest,
    Retry,
    Close,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryEdge {
    Before,
    After,
    Oldest,
}
#[derive(Debug)]
pub enum PromptOutcome {
    Confirmed(String),
    Rejected,
    Unconfirmed,
}
#[derive(Debug)]
pub struct Authentication {
    pub backend: crate::backend::Backend,
    pub confirmed: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentLane {
    Session,
    Permissions,
    Forms,
    ExternalRequests,
}
#[derive(Debug)]
pub enum Event {
    Connected(crate::backend::Backend),
    ProviderUsageWatch(crate::provider_usage::Watch),
    Workspace(WorkspaceEvent),
    Preferences(crate::settings::Owner),
    AgentHint(bool),
    UpstreamReady,
    AgentControl(AgentLane),
    ExternalRequestResolved {
        form: bool,
        id: String,
    },
    SessionUsage(crate::content::Usage),
    FamilyUsage(crate::content::FamilyChange),
    ObservedRunning {
        running: bool,
        version: u64,
    },
    History(Vec<crate::history::Row>),
    Sync(Page),
    ReaderSync {
        page: Page,
        version: u64,
    },
    /// A page read after a lost connection, with the proof of its history.
    Proven(crate::backend::HistoryFence, String, Box<Event>),
    ReaderNavigation {
        page: Page,
        version: u64,
        fence: crate::backend::HistoryFence,
        preview: bool,
    },
    GuardedReaderSync {
        page: Page,
        version: u64,
        fence: crate::backend::WindowFence,
    },
    InitialWindowPreview {
        rows: Vec<crate::history::Row>,
        can_older: bool,
        boundary: crate::backend::HistoryFence,
    },
    Older(Page),
    PageOffered {
        page: Page,
        admit: crate::timeline::Admission,
        cancelled: Receiver<()>,
    },
    PageFailed(Receiver<()>),
    OlderBackfillOffered {
        page: Page,
        admit: crate::timeline::Admission,
        cancelled: Receiver<()>,
    },
    OlderBackfillFailed(Receiver<()>),
    Anchor {
        ticket: u64,
        page: Page,
        admit: crate::timeline::Admission,
    },
    AnchorFailed(u64),
    Message(Message),
    /// Exact shell message identity confirmed by a scoped history read.
    ShellObserved {
        id: String,
    },
    Inbox {
        items: Vec<crate::inbox::QueuedPrompt>,
        authoritative: bool,
        fence: Option<crate::inbox::InboxFence>,
    },
    InboxDelta(crate::inbox::InboxDelta),
    InboxFailed,
    PromptAcknowledged {
        attempted: String,
        outcome: PromptOutcome,
    },
    Text(String, crate::content::TextEvent),
    Reasoning(String, crate::content::ReasoningEvent),
    StepUsage(String, crate::content::Usage),
    Tool(String, std::sync::Arc<crate::content::Tool>),
    Done,
    AuthenticationRequired(Authentication),
    /// `true` when the cause is lasting: the history can never be read, and nothing waits for it.
    Failed(bool),
    ConnectionLost,
    WorkspaceMissing,
    Reconnecting,
    HistoryInvalidated,
    SessionDeleted,
    RevertChanged,
    PagingFailed,
}

impl Event {
    pub fn authentication_required(backend: crate::backend::Backend) -> Self {
        Self::AuthenticationRequired(Authentication {
            backend,
            confirmed: false,
        })
    }
}

pub async fn publish(out: &Sender<Event>, wake: &Wake, event: Event) -> bool {
    if out.send(event).await.is_err() {
        return false;
    }
    wake();
    true
}
/// Bind a scoped connection and run its existing recovery/pagination loop.
pub async fn run_backend(
    backend: crate::backend::Backend,
    out: Sender<Event>,
    input: Receiver<Command>,
    wake: Wake,
) -> crate::history::Result<()> {
    if !publish(&out, &wake, Event::Connected(backend.clone())).await {
        return Ok(());
    }
    Box::pin(crate::recovery::run(backend, out, input, wake)).await
}

pub async fn run_backend_reading(
    backend: crate::backend::Backend,
    out: Sender<Event>,
    input: Receiver<Command>,
    wake: Wake,
    reading: crate::recovery::ReadingLane,
) -> crate::history::Result<()> {
    run_backend_reading_fenced(backend, out, input, wake, reading, None, None).await
}

pub async fn run_backend_reading_fenced(
    backend: crate::backend::Backend,
    out: Sender<Event>,
    input: Receiver<Command>,
    wake: Wake,
    reading: crate::recovery::ReadingLane,
    placement: Option<crate::backend::HistoryFence>,
    initial_window: Option<crate::recovery::InitialWindow>,
) -> crate::history::Result<()> {
    if !publish(&out, &wake, Event::Connected(backend.clone())).await {
        return Ok(());
    }
    Box::pin(crate::recovery::run_with_reading_fenced(
        backend,
        out,
        input,
        wake,
        Some(reading),
        placement,
        initial_window,
    ))
    .await
}
