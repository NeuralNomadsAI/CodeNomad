//! Right-panel Status tab visual primitives:
//! - Session automations block (live rows, pause/resume/delete actions, collapsible done group)
//! - Plugin rows (display name, state subtitle, compact menu, activation switches,
//!   uppercase GLOBAL/PROJECT columns, compact + icon button)
//! - Customize trigger beside right-panel tabs, customization popover, section drag handles
//! - Compact small-caps token metric chips

use crate::{
    Space,
    chip::{Chip, ChipTone},
    layout, tokens,
};
use rune::{El, Icon, TextStyle};

mod automations;
mod customize;
mod extensions;
mod goal;
mod jobs;
pub(crate) mod overlays;
mod plugins;
mod saved_permissions;
mod section_drag;
mod sections;
#[cfg(test)]
mod tests;

pub use crate::icons::{MORE_HORIZONTAL, PAUSE, PLAY, TRASH_2};
pub use automations::{
    AutomationBadgeTone, automation_row, automations_block, automations_done_toggle_with_clear,
};
pub use customize::{
    Move, Offer, Press, customization_disclosure, customization_divider, customization_item_row,
    customization_popover, customization_status_parent_row,
    customization_status_parent_row_movable, customize_trigger, detach_trigger,
    detached_panel_window, reattach_trigger, right_panel_header, right_panel_header_with_action,
};
pub use extensions::{
    extension_note, extension_removal, extension_review, extension_row, extension_toolbar,
};
pub use goal::{GoalLine, goal_collapsed_summary, goal_line_with_prefix, goal_section_row};
pub use jobs::{
    JobRow, JobRowTone, job_row, job_stop_button, jobs_empty, jobs_error_row, jobs_list,
    jobs_loading, jobs_pagination,
};
pub use overlays::{Hints, collect_overlays};
pub use plugins::{
    PluginMenuTrigger, PluginStateTone, compact_icon_action, plugin_action, plugin_actions,
    plugin_confirmation, plugin_control_row, plugin_dialog, plugins_header_row,
};
use plugins::{compact_ghost_button, compact_ghost_danger_button};
pub use saved_permissions::{SavedRuleRow, saved_permissions_disclosure, saved_permissions_list};
pub use section_drag::{STATUS_SECTIONS_SCROLL_KEY, SectionDragState, status_sections_viewport};
pub use sections::{
    SectionDrag, mcp_server_card, mcp_status_note, permissions_toggle, status_section_header,
    status_section_header_with_extra, status_section_item,
};
#[cfg(test)]
use sections::{token_metric_chip, token_metrics_row};

const SCOPE_COL_WIDTH: f32 = 48.0;

/// The small status pill of job, automation and Goal rows.
pub(crate) fn compact_badge(label: &str, tone: ChipTone) -> El {
    let t = tokens(layout::dark());
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    Chip::new(label)
        .tone(tone)
        .padding(t.space(Space::Xs).px() + 2.0, 2.0)
        .font(badge_font)
        .build()
}

pub static SETTINGS_2: Icon = Icon {
    name: "lucide-settings-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 7h-9"/><path d="M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/></g>"#,
};

pub static PLUS: Icon = crate::icons::lucide_24("lucide-plus-compact", crate::icons::svg::PLUS);

pub use crate::icons::{CHEVRON_DOWN as ARROW_DOWN, CHEVRON_UP as ARROW_UP};

pub static GRIP_VERTICAL: Icon = Icon {
    name: "lucide-grip-vertical",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="12" r="1"/><circle cx="9" cy="5" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="19" r="1"/></g>"#,
};

pub static PLUGIN_BLOCKS: Icon = Icon {
    name: "lucide-blocks",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></g>"#,
};

pub static PLUGIN_PACKAGE: Icon = Icon {
    name: "lucide-package",
    view: 24.0,
    body: r#"<path d="m12 3 9 5v8l-9 5-9-5V8l9-5Zm0 10 9-5m-9 5L3 8m9 5v8m-4.5-15.5 9 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub use crate::icons::APP_WINDOW as PLUGIN_APP_WINDOW;

pub static ZAP: Icon = Icon {
    name: "lucide-zap",
    view: 24.0,
    body: r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SHIELD: Icon = Icon {
    name: "lucide-shield",
    view: 24.0,
    body: r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static DETACH_WINDOW: Icon = Icon {
    name: "lucide-picture-in-picture-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4"/><rect width="10" height="7" x="12" y="13" rx="1"/></g>"#,
};

pub static DOCK_BACK: Icon = Icon {
    name: "lucide-panel-right-open",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="1"/><path d="M15 3v18"/><path d="m10 15-3-3 3-3"/></g>"#,
};
