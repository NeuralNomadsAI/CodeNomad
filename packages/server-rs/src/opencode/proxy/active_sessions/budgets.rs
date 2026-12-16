//! Shared end-to-end deadlines, batching thresholds, query parsing, and test hooks for
//! `GET /api/session/active`.
use std::time::Duration;
#[cfg(test)]
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
};

pub(super) const MAX_PROXY_JSON_BYTES: usize = 8 * 1024 * 1024;
/// Total end-to-end budget for `/api/session/active`, strictly below Rune client's 45s traversal
/// timeout (`crates/codenomad-client/src/catalog.rs`) while strictly exceeding worktree
/// `SCAN_TIMEOUT` (30s) so cold 200+ worktree inventories finish and publish a verified first page.
const ACTIVE_TOTAL_BUDGET: Duration = Duration::from_secs(38);
/// Tail reserve inside `ACTIVE_TOTAL_BUDGET` dedicated to placement recheck and final proof guards.
const ACTIVE_PUBLICATION_RESERVE: Duration = Duration::from_secs(5);
/// Sub-reserve inside `ACTIVE_PUBLICATION_RESERVE` for the final physical proof pass.
const ACTIVE_FINAL_PROOF_RESERVE: Duration = Duration::from_secs(1);
pub(super) const ACTIVE_SCOPED_FALLBACK_RESERVE: Duration = Duration::from_secs(3);
/// Shared across the project and all its directory scopes, including cursor continuations.
pub(super) const ACTIVE_FALLBACK_PAGES: usize = 8;
const PAGINATED_PAGE_BUDGET: Duration = Duration::from_secs(3);
pub(super) const PAGINATED_PAGE_LIMIT: usize = 128;
/// Minimum target session count in non-paginated mode before switching from parallel per-ID
/// `GET /api/session/{id}` lookups to scoped catalogue batching.
const NON_PAGINATED_BATCH_MIN_SESSIONS: usize = 24;
/// Maximum concurrent per-ID `GET /api/session/{id}` lookups across classification, recheck, and
/// final placement confirmation.
pub(super) const POINT_READ_CONCURRENCY: usize = 16;

pub(super) fn should_batch(active_paginated: bool, target_count: usize) -> bool {
    active_paginated || target_count >= NON_PAGINATED_BATCH_MIN_SESSIONS
}

#[derive(Clone, Copy)]
pub(crate) struct ActiveBudgets {
    pub total: Duration,
    pub publication_reserve: Duration,
    pub final_proof_reserve: Duration,
    pub page: Duration,
}

impl Default for ActiveBudgets {
    fn default() -> Self {
        Self {
            total: ACTIVE_TOTAL_BUDGET,
            publication_reserve: ACTIVE_PUBLICATION_RESERVE,
            final_proof_reserve: ACTIVE_FINAL_PROOF_RESERVE,
            page: PAGINATED_PAGE_BUDGET,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::opencode::proxy) struct ActiveDeadline {
    pub(super) started: tokio::time::Instant,
    pub total: tokio::time::Instant,
    pub filter: tokio::time::Instant,
    pub placement: tokio::time::Instant,
    pub page_budget: Duration,
}

pub(in crate::opencode::proxy) fn start_deadline(workspace_id: uuid::Uuid) -> ActiveDeadline {
    let budgets = current_budgets(workspace_id);
    let now = tokio::time::Instant::now();
    let total = now + budgets.total;
    let filter = total.checked_sub(budgets.publication_reserve).unwrap_or(now);
    let placement = total.checked_sub(budgets.final_proof_reserve).unwrap_or(filter);
    ActiveDeadline { started: now, total, filter, placement, page_budget: budgets.page }
}

pub(in crate::opencode::proxy) fn page_query(query: Option<&str>) -> (Option<String>, bool) {
    let pairs = || url::form_urlencoded::parse(query.unwrap_or_default().as_bytes());
    let after =
        pairs().find(|(k, _)| k == "after").map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty() && v.len() <= 256);
    let paginated =
        after.is_some() || pairs().any(|(k, v)| k == "paginated" && (v == "1" || v.eq_ignore_ascii_case("true")));
    (after, paginated)
}

#[cfg(test)]
static TEST_BUDGETS: LazyLock<Mutex<HashMap<uuid::Uuid, ActiveBudgets>>> = LazyLock::new(Default::default);
#[cfg(test)]
type ProofHook = Arc<dyn Fn(&str) + Send + Sync>;
#[cfg(test)]
static TEST_PROOF_HOOK: LazyLock<Mutex<HashMap<uuid::Uuid, ProofHook>>> = LazyLock::new(Default::default);
#[cfg(test)]
static TEST_AFTER_BATCH_PAST_FILTER_POINTS: LazyLock<Mutex<HashSet<uuid::Uuid>>> = LazyLock::new(Default::default);

#[cfg(test)]
pub(crate) fn set_test_budgets(workspace_id: uuid::Uuid, override_budgets: Option<ActiveBudgets>) {
    let mut map = TEST_BUDGETS.lock().unwrap();
    match override_budgets {
        Some(b) => {
            map.insert(workspace_id, b);
        }
        None => {
            map.remove(&workspace_id);
        }
    }
}

#[cfg(test)]
pub(crate) fn set_test_proof_hook(workspace_id: uuid::Uuid, hook: Option<ProofHook>) {
    let mut map = TEST_PROOF_HOOK.lock().unwrap();
    match hook {
        Some(h) => {
            map.insert(workspace_id, h);
        }
        None => {
            map.remove(&workspace_id);
        }
    }
}

#[cfg(test)]
pub(crate) fn set_test_after_batch_past_filter_points(workspace_id: uuid::Uuid, enabled: bool) {
    let mut set = TEST_AFTER_BATCH_PAST_FILTER_POINTS.lock().unwrap();
    if enabled {
        set.insert(workspace_id);
    } else {
        set.remove(&workspace_id);
    }
}

#[cfg(test)]
pub(super) fn after_batch_past_filter_points(workspace_id: uuid::Uuid) -> bool {
    TEST_AFTER_BATCH_PAST_FILTER_POINTS.lock().unwrap().contains(&workspace_id)
}

fn current_budgets(workspace_id: uuid::Uuid) -> ActiveBudgets {
    #[cfg(test)]
    if let Some(&custom) = TEST_BUDGETS.lock().unwrap().get(&workspace_id) {
        return custom;
    }
    #[cfg(not(test))]
    let _ = workspace_id;
    ActiveBudgets::default()
}

pub(super) fn run_proof_hook(workspace_id: uuid::Uuid, directory: &str) {
    #[cfg(test)]
    {
        let hook = TEST_PROOF_HOOK.lock().unwrap().get(&workspace_id).cloned();
        if let Some(hook) = hook {
            hook(directory);
        }
    }
    #[cfg(not(test))]
    let _ = (workspace_id, directory);
}
