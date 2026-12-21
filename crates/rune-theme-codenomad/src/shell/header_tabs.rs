//! Conversation header chrome (context meter, connection indicator) and bordered right-panel tabs.
mod indicators;
mod panel_tabs;
#[cfg(test)]
mod tests;

pub use indicators::{
    CONTEXT_METER_KEY, ContextMeterDensity, connection_indicator, context_meter,
    context_meter_button,
};
pub use panel_tabs::{
    PanelTabsInteraction, RIGHT_PANEL_TABS_SCROLL_KEY, panel_tabs, panel_tabs_in_direction,
    panel_tabs_interactive, panel_tabs_interactive_with_badges, right_panel_header,
};
