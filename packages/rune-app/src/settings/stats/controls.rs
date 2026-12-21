use super::{
    Dashboard,
    state::{self, LIST_PAGE_SIZE, PageNav},
};
use codenomad_client::settings::stats::{self, StatsQuery, StatsScope, ToolMode};

impl Dashboard {
    pub(super) fn is_default_view(&self) -> bool {
        self.scope_filter == StatsScope::Service
            && self.tools == ToolMode::None
            && self.window_offset == 0
            && self.window_anchor_to.is_none()
    }

    pub(super) fn active_days(&self) -> u32 {
        if self.is_default_view() {
            self.days.unwrap_or(7)
        } else {
            self.filtered_days.or(self.days).unwrap_or(7)
        }
    }

    pub(super) fn reset_pages(&mut self) {
        self.models_page = 0;
        self.tools_page = 0;
    }

    pub(super) fn clamp_pages_to_snapshot(&mut self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let models_total = snapshot.stats.models.len();
        self.models_page = state::page_slice(models_total, self.models_page, LIST_PAGE_SIZE).page;
        let tools_total = snapshot
            .stats
            .tools
            .as_ref()
            .and_then(|tools| tools.usage())
            .map_or(0, <[codenomad_client::settings::stats::ToolUsage]>::len);
        self.tools_page = state::page_slice(tools_total, self.tools_page, LIST_PAGE_SIZE).page;
    }

    pub(super) fn navigate_models_page(&mut self, nav: PageNav) -> (usize, usize) {
        let total = self
            .snapshot
            .as_ref()
            .map_or(0, |snap| snap.stats.models.len());
        self.models_page = state::navigate_page(self.models_page, total, LIST_PAGE_SIZE, nav);
        let slice = state::page_slice(total, self.models_page, LIST_PAGE_SIZE);
        (slice.page, slice.total_pages)
    }

    pub(super) fn navigate_tools_page(&mut self, nav: PageNav) -> (usize, usize) {
        let total = self
            .snapshot
            .as_ref()
            .and_then(|snap| snap.stats.tools.as_ref())
            .and_then(|tools| tools.usage())
            .map_or(0, <[codenomad_client::settings::stats::ToolUsage]>::len);
        self.tools_page = state::navigate_page(self.tools_page, total, LIST_PAGE_SIZE, nav);
        let slice = state::page_slice(total, self.tools_page, LIST_PAGE_SIZE);
        (slice.page, slice.total_pages)
    }

    pub(super) fn effective_anchor(&self, now_ms: u64) -> u64 {
        self.window_anchor_to
            .or_else(|| self.snapshot.as_ref().map(|snap| snap.stats.range.to))
            .unwrap_or(now_ms)
    }

    pub(super) fn can_step_older(&self, now_ms: u64) -> bool {
        let Some(next_offset) = self.window_offset.checked_add(1) else {
            return false;
        };
        state::window_bounds(
            self.effective_anchor(now_ms),
            self.active_days(),
            next_offset,
        )
        .is_some()
    }

    pub(super) fn anchored_range(&self) -> Option<(u64, u64)> {
        state::window_bounds(
            self.window_anchor_to?,
            self.active_days(),
            self.window_offset,
        )
    }

    pub(super) fn active_range_preview(&self) -> Option<(u64, u64)> {
        if let Some(snapshot) = &self.snapshot {
            return Some((snapshot.stats.range.from, snapshot.stats.range.to));
        }
        self.anchored_range()
    }

    pub(super) fn build_filtered_query(&self, now_ms: u64) -> Option<StatsQuery> {
        let days = self.active_days();
        let (from, to) = if let Some(anchor) = self.window_anchor_to {
            state::window_bounds(anchor, days, self.window_offset)?
        } else {
            state::window_bounds(now_ms, days, 0)?
        };
        let query = StatsQuery {
            from,
            to,
            scope: self.scope_filter,
            tools: self.tools,
        };
        query.validate().ok()?;
        Some(query)
    }

    pub(super) fn matches_filtered_query(&self, query: StatsQuery) -> bool {
        if self.is_default_view() || self.scope_filter != query.scope || self.tools != query.tools {
            return false;
        }
        let expected_span = u64::from(self.active_days()) * stats::DAY;
        if query.to.checked_sub(query.from) != Some(expected_span) {
            return false;
        }
        if let Some(expected) = self.anchored_range() {
            expected == (query.from, query.to)
        } else {
            true
        }
    }

    fn begin_filter_transition(&mut self, was_default: bool, previous_days: u32) {
        self.picker = false;
        self.stop();
        self.snapshot = None;
        self.failure = None;
        self.reset_pages();
        if self.is_default_view() {
            self.filtered_days = None;
            self.window_anchor_to = None;
            self.explicit = None;
            self.restore = true;
        } else if was_default {
            self.filtered_days = Some(previous_days);
            self.explicit = None;
            self.restore = false;
        }
        self.invalidate(0.0);
    }

    pub(super) fn select_scope(&mut self, scope: StatsScope) {
        if self.scope_filter == scope {
            self.picker = false;
            return;
        }
        let was_default = self.is_default_view();
        let previous_days = self.active_days();
        self.scope_filter = scope;
        self.begin_filter_transition(was_default, previous_days);
    }

    pub(super) fn select_tools(&mut self, tools: ToolMode) {
        if self.tools == tools {
            self.picker = false;
            return;
        }
        let was_default = self.is_default_view();
        let previous_days = self.active_days();
        self.tools = tools;
        self.begin_filter_transition(was_default, previous_days);
    }

    pub(super) fn select(&mut self, days: u32) {
        self.picker = false;
        if !stats::PERIODS.contains(&days) {
            return;
        }
        if self.scope_filter == StatsScope::Service && self.tools == ToolMode::None {
            if self.window_offset > 0 || self.window_anchor_to.is_some() || self.days != Some(days)
            {
                self.stop();
                self.snapshot = None;
                self.failure = None;
                self.reset_pages();
                self.window_offset = 0;
                self.window_anchor_to = None;
                self.filtered_days = None;
                self.explicit = Some(days);
                self.days = Some(days);
                self.restore = true;
                self.invalidate(0.0);
            }
        } else if self.window_offset > 0
            || self.window_anchor_to.is_some()
            || self.active_days() != days
        {
            self.stop();
            self.snapshot = None;
            self.failure = None;
            self.reset_pages();
            self.window_offset = 0;
            self.window_anchor_to = None;
            self.filtered_days = Some(days);
            self.explicit = None;
            self.restore = false;
            self.invalidate(0.0);
        }
    }

    pub(super) fn step_older(&mut self, now_ms: u64) {
        self.picker = false;
        let days = self.active_days();
        let Some(next_offset) = self.window_offset.checked_add(1) else {
            return;
        };
        let anchor = self.effective_anchor(now_ms);
        if state::window_bounds(anchor, days, next_offset).is_none() {
            return;
        }
        let was_default = self.is_default_view();
        self.window_anchor_to = Some(anchor);
        self.window_offset = next_offset;
        self.begin_filter_transition(was_default, days);
    }

    /// Steps one contiguous window forward while retaining `window_anchor_to` so returning from
    /// offset `1` to `0` revisits the exact initial `[anchor - span, anchor)` window without
    /// drifting via `Date.now()` or rewriting the service cache.
    pub(super) fn step_newer(&mut self) -> u32 {
        self.picker = false;
        if self.window_offset == 0 {
            return 0;
        }
        let previous_days = self.active_days();
        self.window_offset -= 1;
        self.begin_filter_transition(false, previous_days);
        self.window_offset
    }

    /// Releases the temporal anchor and returns to the live rolling window (restoring the default
    /// service view when no scope or tool filter is active).
    pub(super) fn jump_latest(&mut self) {
        self.picker = false;
        if self.window_offset == 0 && self.window_anchor_to.is_none() {
            return;
        }
        let previous_days = self.active_days();
        self.window_offset = 0;
        self.window_anchor_to = None;
        self.begin_filter_transition(false, previous_days);
    }
}
