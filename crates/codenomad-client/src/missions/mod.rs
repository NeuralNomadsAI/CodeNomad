//! Display, lifecycle, and programmed-mission contracts for Missions on the workspace's owning backend.
mod activity;
mod attention;
mod briefing;
mod calendars;
mod codec;
mod compare;
mod content;
mod control_fields;
mod detail;
mod directory;
mod launch;
mod lifecycle;
mod model;
mod one_time;
mod playbooks;
mod recovery;
mod task_marks;
pub mod v3;
pub use activity::{
    Activity, Actor, ActorState, Coverage, MissionQuestion, NativeChild, RequestIdentity,
};
pub use attention::Attention;
pub use briefing::{
    BriefingAdmissionOutcome, BriefingSendOutcome, BriefingSendState, BriefingTarget,
    accepts_coordinator_message_value, briefing_request_text,
};
pub use calendars::{
    CalendarAction, CalendarConfiguration, CalendarLast, CalendarLastOutcome, CalendarLaunch,
    CalendarLaunchHistoryEntry, CalendarMission, CalendarOutcome, CalendarRule,
    CalendarSaveRequest, CalendarTrigger, CalendarView, calendar_id_valid,
};
pub use codec::RevisionChanged;
pub use compare::{
    CompareArtifact, CompareEvidence, CompareResult, CompareVerdict, compare_model_names,
};
pub use content::{
    BodyDescriptor, BriefingDoc, BriefingItem, ContentOutcome, ContentRefusal, ContentSelector,
    ContentSlice, FullTaskReport, MarkdownPage, READER_PAGE_SIZE, body_covers, body_need,
    content_digest, markdown_page, page_count, utf16_len,
};
pub use control_fields::{ControlPage, ControlPart, ControlRow, ReceiptContent};
pub use detail::{
    DetailRead, Header, MapHeader, Report, ReportOutcome, Task, TaskPage, TaskStatus, TaskWindow,
};
pub use directory::{DirectoryChanged, DirectoryRead, is_auth_expired, never_sent};
pub use launch::{
    CalendarUnsupportedReason, CriteriaStructure, CriterionConnector, CriterionRole,
    LaunchCriterion, LaunchPolicy, MISSION_CALENDAR_LIMIT, MISSION_FILES_CHANGED_MAX,
    MISSION_LAUNCH_CRITERIA_MAX, RepositoryEvent, RepositoryProvider,
};
pub use lifecycle::{
    ControlReceipt, LifecycleAction, LifecycleOutcome, LifecycleRequest, LifecycleTarget,
    request_id,
};
pub use model::{
    Cleanup, DirectoryPage, DirectoryRows, ExecutionProfile, ModelRef, Profiles, RunState, Status,
    Summary, TaskMode, Template, Window,
};
pub use one_time::{
    CreateMissionOutcome, CreateMissionRequest, CreatedMission, CreationReceipt,
    DeleteMissionOutcome, DeleteMissionRequest, MISSION_NOTES_MAX, MISSION_OBJECTIVE_MAX,
    MISSION_TITLE_MAX, MissionPreferencesSnapshot, UpdateMissionOutcome, UpdateMissionRequest,
};
pub use playbooks::{
    CoordinatorPrompts, PlaybookDetails, PlaybookEntry, PlaybookPrompts, PlaybookRole, RolePrompts,
};
pub use recovery::{RecoveryOutcome, RecoveryTarget};
pub use task_marks::{TaskMark, TaskMarks};
mod watched;
pub use watched::{
    MAX_WATCHED_CONVERSATIONS, WATCHED_INPUT_LIMIT, WatchedSourcePage, WatchedSourceScope,
};
