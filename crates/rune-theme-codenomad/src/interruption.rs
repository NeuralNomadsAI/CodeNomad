//! Session dock bounds follow interruption-dock.css and its measured usable minimum.
mod bounds;
mod dock;
#[cfg(test)]
mod tests;

pub(crate) use bounds::history_minimum;
pub use bounds::{
    SessionLayout, clamp_composer_height, composer_height_bounds, composer_height_ratio,
    default_composer_height, history, reference_viewport_height, scroll_region, session_layout,
    session_layout_with_height, session_surface, session_viewport,
};
pub use dock::{
    DockCollapsedPill, DockExternalPreview, DockHeader, DockHeading, DockKind, DockOriginActions,
    dock_body, dock_header, panel, panel_host, pending_content_max_height,
};
