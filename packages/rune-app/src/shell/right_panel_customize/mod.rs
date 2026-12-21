//! Right-panel customization: tab and Status section order/visibility,
//! drag-reorder and keyboard-reorder state, Solid-compatible JSON persistence,
//! Missions activation orchestration, and popover presentation.

mod extensions_view;
mod model;
mod persistence;
mod state;
mod view;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use model::RightPanelCustomization;
pub(crate) use model::{
    CORE_STATUS_SECTION_IDS, SECTION_AUTOMATIONS, SECTION_BACKGROUND_PROCESSES, SECTION_GOAL,
    SECTION_JOBS, SECTION_MCP, SECTION_PERMISSIONS, SECTION_PLUGINS, SECTION_PROVIDER_USAGE,
    SECTION_TOKENS, tab_id,
};
pub(crate) use persistence::{current, mutate};
#[cfg(test)]
pub(crate) use persistence::{reset, set_for_test};
pub(crate) use state::CustomizationState;
pub(super) use state::poll;
pub(super) use view::popover_view;
pub(crate) use view::tab_label;
