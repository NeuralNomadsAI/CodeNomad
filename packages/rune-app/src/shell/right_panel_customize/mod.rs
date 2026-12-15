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

pub(crate) use model::{
    CORE_STATUS_SECTION_IDS, RightPanelCustomization, SECTION_AUTOMATIONS,
    SECTION_BACKGROUND_PROCESSES, SECTION_GOAL, SECTION_MCP, SECTION_PERMISSIONS, SECTION_PLUGINS,
    SECTION_PROVIDER_USAGE, SECTION_TOKENS, tab_id,
};
#[cfg(test)]
pub(crate) use persistence::set_for_test;
pub(crate) use persistence::{current, mutate, reset};
pub(crate) use state::CustomizationState;
pub(super) use state::poll;
pub(super) use view::popover_view;
pub(crate) use view::tab_label;
