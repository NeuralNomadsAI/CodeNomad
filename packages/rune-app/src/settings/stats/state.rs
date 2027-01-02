use codenomad_client::{
    history::Error as ClientError,
    http::is_unauthorized,
    settings::stats::{
        DAY, MAX_EPOCH_MS, MAX_SPAN_DAYS, PERIODS, Snapshot, StatsError, StatsQuery, StatsScope,
        ToolMode, Tools,
    },
};
use rune_theme_codenomad::{catalogue, usage::numbers};

pub(super) const LIST_PAGE_SIZE: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PageSlice {
    pub page: usize,
    pub total_pages: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageNav {
    First,
    Prev,
    Next,
    Last,
}

/// Computes a clamped zero-indexed page slice of at most `page_size` items over `total` items.
pub(super) fn page_slice(total: usize, page: usize, page_size: usize) -> PageSlice {
    if total == 0 || page_size == 0 {
        return PageSlice {
            page: 0,
            total_pages: 0,
            start: 0,
            end: 0,
        };
    }
    let total_pages = total.div_ceil(page_size);
    let clamped = page.min(total_pages - 1);
    let start = clamped * page_size;
    let end = (start + page_size).min(total);
    PageSlice {
        page: clamped,
        total_pages,
        start,
        end,
    }
}

pub(super) fn navigate_page(current: usize, total: usize, page_size: usize, nav: PageNav) -> usize {
    let slice = page_slice(total, current, page_size);
    if slice.total_pages <= 1 {
        return 0;
    }
    match nav {
        PageNav::First => 0,
        PageNav::Prev => slice.page.saturating_sub(1),
        PageNav::Next => (slice.page + 1).min(slice.total_pages - 1),
        PageNav::Last => slice.total_pages - 1,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Refresh,
    Unauthorized,
    GlobalScopeNotAllowed,
    Forbidden,
    WorkspaceUnavailable,
    Unavailable,
    TooLarge,
    InvalidRequest,
    UnexpectedResponse,
}

impl Failure {
    pub(super) fn clears_snapshot(self) -> bool {
        !matches!(self, Self::Refresh)
    }

    pub(super) fn blocks_passive_retry(self) -> bool {
        matches!(
            self,
            Self::Unauthorized
                | Self::GlobalScopeNotAllowed
                | Self::Forbidden
                | Self::WorkspaceUnavailable
                | Self::Unavailable
                | Self::TooLarge
                | Self::InvalidRequest
        )
    }

    pub(super) fn message_key(self) -> &'static str {
        match self {
            Self::Refresh | Self::UnexpectedResponse => "settings.usage.error",
            Self::Unauthorized => "settings.usage.errorAuth",
            Self::GlobalScopeNotAllowed => "settings.usage.errorGlobalScope",
            Self::Forbidden => "settings.usage.errorForbidden",
            Self::WorkspaceUnavailable => "settings.usage.errorWorkspace",
            Self::Unavailable => "settings.usage.errorUnavailable",
            Self::TooLarge => "settings.usage.errorTooLarge",
            Self::InvalidRequest => "settings.usage.errorInvalidRange",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FlightKind {
    Default,
    Filtered(StatsQuery),
}

pub(super) fn classify_error(err: &ClientError) -> Failure {
    if is_unauthorized(err) {
        return Failure::Unauthorized;
    }
    if let Some(stats_err) = err.downcast_ref::<StatsError>() {
        return match stats_err {
            StatsError::Unauthorized => Failure::Unauthorized,
            StatsError::GlobalScopeNotAllowed => Failure::GlobalScopeNotAllowed,
            StatsError::Forbidden(_) => Failure::Forbidden,
            StatsError::WorkspaceUnavailable => Failure::WorkspaceUnavailable,
            StatsError::Unavailable => Failure::Unavailable,
            StatsError::TooLarge => Failure::TooLarge,
            StatsError::InvalidRequest(_) => Failure::InvalidRequest,
            StatsError::UnexpectedResponse => Failure::UnexpectedResponse,
            StatsError::TemporaryUnavailable | StatsError::Transport(_) => Failure::Refresh,
        };
    }
    Failure::Refresh
}

/// Computes a bounded, non-overlapping half-open `[from, to)` window for `days` at `offset`
/// windows before `anchor_to` (`offset == 0` is `[anchor_to - days, anchor_to)`).
pub(super) fn window_bounds(anchor_to: u64, days: u32, offset: u32) -> Option<(u64, u64)> {
    if !PERIODS.contains(&days) || anchor_to == 0 || anchor_to > MAX_EPOCH_MS {
        return None;
    }
    let span = u64::from(days).checked_mul(DAY)?;
    if span == 0 || span > MAX_SPAN_DAYS * DAY {
        return None;
    }
    let shift = u64::from(offset).checked_mul(span)?;
    let to = anchor_to.checked_sub(shift)?;
    let from = to.checked_sub(span)?;
    (from < to && to <= MAX_EPOCH_MS).then_some((from, to))
}

pub(super) fn snapshot_matches_default(snapshot: &Snapshot) -> bool {
    snapshot.scope == StatsScope::Service
        && snapshot.project_id.is_none()
        && matches!(snapshot.stats.tools, None | Some(Tools::None))
}

pub(super) fn snapshot_matches_query(snapshot: &Snapshot, query: StatsQuery) -> bool {
    if snapshot.scope != query.scope
        || snapshot.stats.range.from != query.from
        || snapshot.stats.range.to != query.to
    {
        return false;
    }
    match query.scope {
        StatsScope::Service => {
            if snapshot.project_id.is_some() {
                return false;
            }
        }
        StatsScope::Project => {
            if !snapshot
                .project_id
                .as_deref()
                .is_some_and(|id| !id.is_empty() && id == id.trim() && id != "global")
            {
                return false;
            }
        }
    }
    snapshot
        .stats
        .tools
        .as_ref()
        .is_some_and(|tools| tools.mode() == query.tools)
}

pub(super) fn scope_index(scope: StatsScope) -> usize {
    match scope {
        StatsScope::Service => 0,
        StatsScope::Project => 1,
    }
}

pub(super) fn scope_from_index(index: usize) -> Option<StatsScope> {
    match index {
        0 => Some(StatsScope::Service),
        1 => Some(StatsScope::Project),
        _ => None,
    }
}

pub(super) fn tool_mode_index(mode: ToolMode) -> usize {
    match mode {
        ToolMode::None => 0,
        ToolMode::Summary => 1,
        ToolMode::Detail => 2,
    }
}

pub(super) fn tool_mode_from_index(index: usize) -> Option<ToolMode> {
    match index {
        0 => Some(ToolMode::None),
        1 => Some(ToolMode::Summary),
        2 => Some(ToolMode::Detail),
        _ => None,
    }
}

/// Formats a tool median duration (`duration_p50_ms`), distinguishing `Some(0.0)` (`0 ms`)
/// from `None` (`–` with localized `Unavailable` accessible label).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn format_duration(locale: &str, ms: Option<f64>) -> (String, Option<String>) {
    format_duration_with(locale, locale, ms)
}

pub(super) fn format_duration_with(
    ui_locale: &str,
    format_locale: &str,
    ms: Option<f64>,
) -> (String, Option<String>) {
    let Some(ms) = ms.filter(|value| value.is_finite() && *value >= 0.0) else {
        let label = catalogue::message(ui_locale, "settings.usage.durationUnavailable")
            .unwrap_or("Unavailable")
            .to_owned();
        return ("–".to_owned(), Some(label));
    };
    if ms < 10.0 {
        let rounded = (ms * 10.0).round() / 10.0;
        let value = numbers::decimal(format_locale, rounded);
        return (
            catalogue::format(ui_locale, "settings.usage.durationMs", &[("value", &value)]),
            None,
        );
    }
    if ms < 999.5 {
        let value = numbers::exact(format_locale, ms.round() as u64);
        return (
            catalogue::format(ui_locale, "settings.usage.durationMs", &[("value", &value)]),
            None,
        );
    }
    if ms < 59_950.0 {
        let secs = (ms / 100.0).round() / 10.0;
        let value = numbers::decimal(format_locale, secs);
        return (
            catalogue::format(
                ui_locale,
                "settings.usage.durationSec",
                &[("value", &value)],
            ),
            None,
        );
    }
    let total_secs = (ms / 1000.0).round() as u64;
    let min = numbers::exact(format_locale, total_secs / 60);
    let sec = numbers::exact(format_locale, total_secs % 60);
    (
        catalogue::format(
            ui_locale,
            "settings.usage.durationMinSec",
            &[("min", &min), ("sec", &sec)],
        ),
        None,
    )
}
