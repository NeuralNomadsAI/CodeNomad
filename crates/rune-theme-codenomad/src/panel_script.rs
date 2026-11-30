//! What a panel script names instead of style values.

use rune::Color;

use crate::tokens;

/// A script's colour role (`fill = "surface"`, `color = "muted"`) in the active palette.
pub fn color(role: &str, dark: bool) -> Option<Color> {
    let token = match role {
        "background" => "surface-secondary",
        "surface" => "surface-canvas",
        "inset" => "surface-inset",
        "control" => "surface-control",
        "hover" => "surface-hover",
        "text" => "text-primary",
        "muted" => "text-muted",
        "border" => "border-base",
        "accent" => "accent-primary",
        "danger" => "status-error",
        "success" => "status-success",
        "warning" => "status-warning",
        _ => return None,
    };
    Some(tokens(dark).color(token))
}
