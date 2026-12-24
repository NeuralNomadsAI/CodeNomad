use std::sync::Arc;
#[cfg(test)]
use std::sync::{LazyLock, Mutex};

use super::super::readiness::Owner;
use super::STATE;
use crate::Shared;

fn owner_for(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>) -> Option<Arc<Owner>> {
    if !app.native.current(endpoint) {
        return None;
    }
    #[cfg(test)]
    if let Some(owner) = test_lease_for(endpoint) {
        return Some(owner);
    }
    let state = STATE.lock().unwrap();
    if !state.active || !state.prepared.as_ref().is_some_and(|prepared| Arc::ptr_eq(prepared, endpoint)) {
        return None;
    }
    state.current.and_then(|i| state.installations[i].readiness.clone())
}

/// Fast hot-path check: returns true when `(endpoint, directory)` already passed readiness on the
/// active lease and the lease + `<incarnation>.scope` file identity still hold on disk.
pub async fn check_cached_ready(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>, directory: &str) -> bool {
    let Some(owner) = owner_for(app, endpoint) else {
        return false;
    };
    owner.check_cached(endpoint, directory).await && app.native.current(endpoint)
}

/// Evicts any cached readiness entry for `(endpoint, directory)`.
pub fn invalidate_cached_ready(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>, directory: &str) {
    if let Some(owner) = owner_for(app, endpoint) {
        owner.invalidate_cached(endpoint, directory);
    }
}

/// Returns true when the lifecycle is inactive or this exact captured endpoint already owns the
/// active session-pruning readiness lease (TS `desktop-plugin-lifecycle.ts:147-154`).
pub fn has_ready_lease(app: &Shared, endpoint: &Arc<crate::opencode::Endpoint>) -> bool {
    #[cfg(test)]
    if test_lease_for(endpoint).is_some() {
        return app.native.current(endpoint);
    }
    let state = STATE.lock().unwrap();
    if !state.active {
        return true;
    }
    app.native.current(endpoint)
        && state.prepared.as_ref().is_some_and(|prepared| Arc::ptr_eq(prepared, endpoint))
        && state.current.and_then(|i| state.installations[i].readiness.as_ref()).is_some()
}

/// Returns true when bundled plugin provisioning is active (including while cold-boot,
/// reconnect, or retry installation is still in flight), or when a test readiness lease is
/// installed for `endpoint`, so a Location's catalogue may still be loading late-provisioned
/// plugins.
pub fn provisioning_active(endpoint: &Arc<crate::opencode::Endpoint>) -> bool {
    #[cfg(test)]
    if test_lease_for(endpoint).is_some() {
        return true;
    }
    #[cfg(not(test))]
    let _ = endpoint;
    STATE.lock().unwrap().active
}

/// Runs a fresh presence challenge against the lease already bound to this exact captured
/// endpoint under the caller's deadline, without re-provisioning (TS `desktop-plugin-lifecycle.ts:147-154`).
pub async fn ready_at(
    app: &Shared,
    endpoint: &Arc<crate::opencode::Endpoint>,
    directory: &str,
    deadline: tokio::time::Instant,
    still_valid: impl Fn() -> bool,
) -> Result<(), String> {
    #[cfg(test)]
    if test_lease_for(endpoint).is_some() {
        return ready_strict_at(app, endpoint, directory, deadline, still_valid).await;
    }
    if !STATE.lock().unwrap().active {
        return Ok(());
    }
    ready_strict_at(app, endpoint, directory, deadline, still_valid).await
}

/// Strict variant requiring an active lifecycle installation bound to `endpoint` with a live
/// readiness owner, never bypassing readiness when provisioning is inactive.
pub fn has_strict_ready_lease(app: &crate::App, endpoint: &Arc<crate::opencode::Endpoint>) -> bool {
    #[cfg(test)]
    if test_lease_for(endpoint).is_some() {
        return app.native.current(endpoint);
    }
    let state = STATE.lock().unwrap();
    state.active
        && app.native.current(endpoint)
        && state.prepared.as_ref().is_some_and(|prepared| Arc::ptr_eq(prepared, endpoint))
        && state.current.and_then(|i| state.installations[i].readiness.as_ref()).is_some()
}

/// Strict variant of [`ready_at`] requiring an active lifecycle installation bound to `endpoint`.
pub async fn ready_strict_at(
    app: &Shared,
    endpoint: &Arc<crate::opencode::Endpoint>,
    directory: &str,
    deadline: tokio::time::Instant,
    still_valid: impl Fn() -> bool,
) -> Result<(), String> {
    if !still_valid() {
        return Err("Operation is no longer valid".into());
    }
    #[cfg(test)]
    if let Some(owner) = test_lease_for(endpoint) {
        if !app.native.current(endpoint) || !still_valid() {
            return Err("Pruning lease does not match captured connection".into());
        }
        return owner
            .prepare_while(Some(endpoint), directory, deadline, || app.native.current(endpoint) && still_valid())
            .await
            .map(|_| ());
    }
    let owner = {
        let state = STATE.lock().unwrap();
        if !state.active
            || !app.native.current(endpoint)
            || !still_valid()
            || !state.prepared.as_ref().is_some_and(|prepared| Arc::ptr_eq(prepared, endpoint))
        {
            return Err("Pruning lease does not match captured connection".into());
        }
        state.current.and_then(|i| state.installations[i].readiness.clone())
    };
    let owner = owner.ok_or("Pruning presence unavailable for captured connection")?;
    owner
        .prepare_while(Some(endpoint), directory, deadline, || app.native.current(endpoint) && still_valid())
        .await
        .map(|_| ())
}

#[cfg(test)]
static TEST_LEASES: LazyLock<Mutex<std::collections::HashMap<usize, Arc<Owner>>>> = LazyLock::new(Default::default);

#[cfg(test)]
fn test_lease_for(endpoint: &Arc<crate::opencode::Endpoint>) -> Option<Arc<Owner>> {
    TEST_LEASES.lock().unwrap().get(&(Arc::as_ptr(endpoint) as usize)).cloned()
}

#[cfg(test)]
pub(crate) struct TestReadinessGuard {
    endpoint: Arc<crate::opencode::Endpoint>,
}

#[cfg(test)]
impl Drop for TestReadinessGuard {
    fn drop(&mut self) {
        TEST_LEASES.lock().unwrap().remove(&(Arc::as_ptr(&self.endpoint) as usize));
    }
}

/// Registers a test-only readiness lease scoped exclusively to `endpoint`, without activating or
/// mutating the process-wide provisioning lifecycle `STATE` used by unrelated parallel tests.
#[cfg(test)]
pub(crate) fn install_test_readiness_lease(
    endpoint: Arc<crate::opencode::Endpoint>,
    lease: std::path::PathBuf,
) -> TestReadinessGuard {
    let key = Arc::as_ptr(&endpoint) as usize;
    TEST_LEASES.lock().unwrap().insert(key, Arc::new(Owner::new(lease)));
    TestReadinessGuard { endpoint }
}
