use super::{markdown_view::markdown_style, mermaid_limit};
use crate::{Space, TextRole, layout::Layout, tokens};
use rune::El;
use rune_kit::MarkdownStyle;

pub fn mermaid_frame(content: El) -> El {
    rune::col()
        .w_full()
        .fill(tokens(crate::layout::dark()).color("surface-inset"))
        .pad(Space::Md)
        .child(content)
}

pub fn mermaid_fallback(message: Option<&str>, source: &str) -> El {
    let dark = crate::layout::dark();
    let t = tokens(dark);
    rune::col()
        .children(message.map(|message| {
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Info, message)
                .role("alert")
                .build_for(dark)
        }))
        .child(
            rune::text(source)
                .key("file-source-text")
                .selectable(true)
                .literal_direction()
                .font(t.text(TextRole::Mono)),
        )
}

/// Kit's independent combined layout budget (`nodes + edges + subgraphs`).
pub(crate) const MERMAID_MAX_ITEMS: usize = 1_500;

pub enum MermaidFallback {
    Loading,
    Failed,
}

pub(crate) fn fit_diagram(style: MarkdownStyle, width: Option<f32>) -> MarkdownStyle {
    // Let Kit turn wide flowcharts first, then fit even the widest remaining branch.
    match width {
        Some(w) if w.is_finite() && w > 0.0 => style.diagram_max_width(w).diagram_min_scale(0.0),
        _ => style,
    }
}

fn mermaid_style(dark: bool, key: &str) -> MarkdownStyle {
    let t = tokens(dark);
    let style = (*markdown_style(dark)).diagram_surface(
        t.color("surface-inset"),
        rune::Color::TRANSPARENT,
        t.color("surface-inset"),
    );
    // Measure the stable body, including while the web worker is drawing and source is shown.
    let width = rune::memo::layout_with(key, |rect| rect[2]);
    fit_diagram(style, width.map(|w| w - 2.0 * t.space(Space::Md).px()))
}

/// Keep the outer code frame's source, copy action and search highlights. Kit
/// owns the live drawing and retains the last valid frame for this fence only.
#[inline(never)]
pub fn streaming_mermaid(text: &str, key: &str, line_ended: bool) -> Result<El, MermaidFallback> {
    let src = if line_ended {
        text
    } else {
        text.rfind('\n').map_or("", |i| &text[..i])
    };
    if src.is_empty() || mermaid_limit::over_limit(text) || !rune_kit::mermaid::may_draw(src) {
        return Err(MermaidFallback::Loading);
    }
    let dark = crate::layout::dark();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(key, &mut hasher);
    let fence = rune_kit::mermaid::FenceId {
        document: std::hash::Hasher::finish(&hasher),
        index: 0,
        offset: 0,
    };
    rune_kit::mermaid::diagram(
        src,
        &mermaid_style(dark, key),
        rune_kit::mermaid::FenceState::new(true, true),
        Some(fence),
    )
    .map(|el| el.instant_changes().instant_entrances())
    .ok_or(MermaidFallback::Loading)
}

pub fn mermaid(text: &str, key: &str) -> Result<El, MermaidFallback> {
    if mermaid_limit::over_limit(text) {
        return Err(MermaidFallback::Failed);
    }
    let dark = crate::layout::dark();
    rune_kit::mermaid::try_render(text, &mermaid_style(dark, key)).map_err(|error| match error {
        rune_kit::mermaid::MermaidError::ModuleUnavailable => MermaidFallback::Loading,
        _ => MermaidFallback::Failed,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MermaidSvgError {
    Loading,
    TooLarge,
    Failed,
}

pub fn mermaid_svg(source: &str) -> Result<String, MermaidSvgError> {
    if mermaid_limit::over_limit(source) {
        return Err(MermaidSvgError::TooLarge);
    }
    // `may_draw` checks `wasm_host::is_failed()` on `wasm32`, so permanent load failures map to
    // `Failed` instead of looping on `ModuleUnavailable`.
    if !rune_kit::mermaid::may_draw(source) {
        return Err(MermaidSvgError::Failed);
    }
    let dark = crate::layout::dark();
    let t = tokens(dark);
    let style = (*markdown_style(dark)).diagram_surface(
        t.color("surface-inset"),
        rune::Color::TRANSPARENT,
        t.color("surface-inset"),
    );
    rune_kit::mermaid::try_svg(source, &style).map_err(|error| match error {
        rune_kit::mermaid::MermaidError::ModuleUnavailable => MermaidSvgError::Loading,
        rune_kit::mermaid::MermaidError::ItemLimitExceeded { .. }
        | rune_kit::mermaid::MermaidError::DepthLimitExceeded { .. }
        | rune_kit::mermaid::MermaidError::LayoutLimitExceeded { .. } => MermaidSvgError::TooLarge,
        _ => MermaidSvgError::Failed,
    })
}

pub fn mermaid_web_ready_generation() -> u64 {
    rune_kit::mermaid::web_ready_generation()
}
