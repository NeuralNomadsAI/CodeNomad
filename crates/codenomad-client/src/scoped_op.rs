//! Reusable concurrency and monotonicity primitives for async UI and client operations.
//!
//! - [`ScopeGate`] / [`ScopeTicket`] bind an in-flight async operation to a `(scope, generation)`
//!   pair so late responses after a scope switch or cancellation are rejected structurally.
//! - [`PartialBatch`] preserves confirmed successes alongside failures and explicit truncation
//!   instead of collapsing a partial batch into an all-or-nothing error.
//! - [`MonotonicSlot`] prevents an older revision from overwriting a newer persisted or cached
//!   state (for example across slow readbacks or multiple windows).

/// Immutable identity captured when an async operation starts or a UI control is armed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopeTicket<K> {
    scope: K,
    generation: u64,
}

impl<K> ScopeTicket<K> {
    pub fn scope(&self) -> &K {
        &self.scope
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// Monotonic generation guard scoped to a key `K` (such as `(project_id, session_id)` or `()`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeGate<K> {
    scope: K,
    generation: u64,
}

impl<K: Default> Default for ScopeGate<K> {
    fn default() -> Self {
        Self::new(K::default())
    }
}

impl<K> ScopeGate<K> {
    pub fn new(scope: K) -> Self {
        Self {
            scope,
            generation: 1,
        }
    }

    pub fn scope(&self) -> &K {
        &self.scope
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn bump(&mut self) -> u64 {
        let next = self.generation.wrapping_add(1);
        self.generation = if next == 0 { 1 } else { next };
        self.generation
    }

    /// Invalidates all previously issued tickets without changing the scope key.
    pub fn invalidate(&mut self) -> u64 {
        self.bump()
    }

    /// Switches to a new scope key and invalidates all previously issued tickets.
    pub fn reset_scope(&mut self, scope: K) -> u64 {
        self.scope = scope;
        self.bump()
    }

    /// Captures the current `(scope, generation)` without invalidating in-flight tickets.
    pub fn current(&self) -> ScopeTicket<K>
    where
        K: Clone,
    {
        ScopeTicket {
            scope: self.scope.clone(),
            generation: self.generation,
        }
    }

    /// Advances the generation and issues a fresh ticket, superseding all prior tickets.
    pub fn begin(&mut self) -> ScopeTicket<K>
    where
        K: Clone,
    {
        self.bump();
        self.current()
    }

    /// Returns `true` only if `ticket` matches both the current scope key and generation.
    pub fn accepts(&self, ticket: &ScopeTicket<K>) -> bool
    where
        K: PartialEq,
    {
        self.generation == ticket.generation && self.scope == ticket.scope
    }
}

/// Outcome of a batched or bounded operation that preserves confirmed successes even when later
/// items fail or the backend truncates the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialBatch<T, E> {
    pub succeeded: Vec<T>,
    pub failed: Vec<E>,
    pub truncated: bool,
}

impl<T, E> Default for PartialBatch<T, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, E> PartialBatch<T, E> {
    pub fn new() -> Self {
        Self {
            succeeded: Vec::new(),
            failed: Vec::new(),
            truncated: false,
        }
    }

    pub fn record_ok(&mut self, item: T) {
        self.succeeded.push(item);
    }

    pub fn record_err(&mut self, error: E) {
        self.failed.push(error);
    }

    pub fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    pub fn is_complete_success(&self) -> bool {
        self.failed.is_empty() && !self.truncated
    }

    pub fn has_successes(&self) -> bool {
        !self.succeeded.is_empty()
    }

    pub fn has_failures(&self) -> bool {
        !self.failed.is_empty()
    }
}

/// Monotonic revision container that refuses to replace a value with an older revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonotonicSlot<V> {
    revision: u64,
    value: V,
}

impl<V> MonotonicSlot<V> {
    pub fn new(revision: u64, value: V) -> Self {
        Self { revision, value }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn get(&self) -> &V {
        &self.value
    }

    pub fn into_inner(self) -> V {
        self.value
    }

    /// Replaces the stored value only when `revision > self.revision`.
    pub fn try_apply(&mut self, revision: u64, value: V) -> bool {
        if revision <= self.revision {
            return false;
        }
        self.revision = revision;
        self.value = value;
        true
    }

    /// Replaces the stored value when `revision >= self.revision`.
    pub fn try_apply_at_least(&mut self, revision: u64, value: V) -> bool {
        if revision < self.revision {
            return false;
        }
        self.revision = revision;
        self.value = value;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{MonotonicSlot, PartialBatch, ScopeGate};

    #[test]
    fn scope_gate_rejects_stale_generation_and_cross_scope_tickets() {
        let mut gate = ScopeGate::new(("proj-a".to_string(), "ses-1".to_string()));
        let t1 = gate.begin();
        assert!(gate.accepts(&t1));

        let t2 = gate.begin();
        assert!(!gate.accepts(&t1));
        assert!(gate.accepts(&t2));

        gate.reset_scope(("proj-a".to_string(), "ses-2".to_string()));
        assert!(!gate.accepts(&t2));

        let t3 = gate.current();
        assert!(gate.accepts(&t3));
        gate.invalidate();
        assert!(!gate.accepts(&t3));
    }

    #[test]
    fn scope_gate_skips_zero_on_wraparound() {
        let mut gate = ScopeGate::new(());
        gate.generation = u64::MAX;
        let ticket = gate.begin();
        assert_eq!(ticket.generation(), 1);
        assert!(gate.accepts(&ticket));
    }

    #[test]
    fn partial_batch_preserves_successes_and_tracks_truncation() {
        let mut batch: PartialBatch<&str, &str> = PartialBatch::new();
        batch.record_ok("a");
        batch.record_ok("b");
        assert!(batch.is_complete_success());

        batch.mark_truncated();
        assert!(!batch.is_complete_success());
        assert!(batch.has_successes());
        assert!(!batch.has_failures());

        batch.record_err("c failed");
        assert_eq!(batch.succeeded, vec!["a", "b"]);
        assert_eq!(batch.failed, vec!["c failed"]);
        assert!(batch.has_failures());
    }

    #[test]
    fn monotonic_slot_refuses_older_revisions() {
        let mut slot = MonotonicSlot::new(5, "draft-v5");
        assert!(!slot.try_apply(4, "stale-v4"));
        assert!(!slot.try_apply(5, "same-v5"));
        assert_eq!(*slot.get(), "draft-v5");

        assert!(slot.try_apply_at_least(5, "idempotent-v5"));
        assert_eq!(*slot.get(), "idempotent-v5");

        assert!(slot.try_apply(6, "draft-v6"));
        assert_eq!(slot.revision(), 6);
        assert_eq!(*slot.get(), "draft-v6");
    }
}
