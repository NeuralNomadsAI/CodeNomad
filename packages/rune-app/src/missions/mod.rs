//! Read-only Mission views owned by a project occurrence.
mod briefing;
mod briefing_view;
mod briefs;
mod briefs_panel;
mod briefs_view;
mod calendars;
mod child_activity;
mod control_fields;
mod detail;
mod directory;
mod graph;
#[cfg(test)]
mod graph_tests;
mod lifecycle;
mod lifecycle_view;
mod observation;
mod one_time;
mod one_time_view;
mod questions;
mod reader;
mod recovery;
mod relative_time;
mod task_rows;
pub(crate) mod task_seen;
mod view;

#[cfg(test)]
pub(crate) use briefing::BriefingPhase;
pub(crate) use briefing::{ActiveBriefing, BriefingGesture, BriefingKey, BriefingRequests};
pub(crate) use briefing_view::{
    confirmation as briefing_confirmation, controls as briefing_controls,
};
pub(crate) use calendars::delete_confirmation as calendar_delete_confirmation;
pub(crate) use directory::Panel;
pub(crate) use lifecycle::{Gesture, Lifecycle, Source};
pub(crate) use lifecycle_view::{confirmation, controls};
pub(crate) use one_time_view::delete_confirmation as mission_delete_confirmation;
#[cfg(test)]
pub(crate) use reader::view::view as reader_view;
pub(crate) use reader::view::view_with_open as reader_view_with_open;
pub(crate) use recovery::{Recovery, controls as recovery_controls};
pub(crate) use task_seen::TaskSeen;
#[cfg(test)]
pub(crate) use view::panel;
#[cfg(test)]
pub(crate) use view::panel_body;
pub(crate) use view::panel_body_with_model_prefs;
