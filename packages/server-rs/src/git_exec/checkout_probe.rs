//! Share queued, read-only checkout discovery commands.
use super::{Output, run_probe_after_slot};
use crate::Error;
use futures_util::future::{BoxFuture, FutureExt, WeakShared};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub(crate) enum CheckoutProbe {
    TopLevel,
    CommonDirectory,
}

type Key = (PathBuf, CheckoutProbe);
type Work = BoxFuture<'static, Result<Output, Error>>;
type Flights = Mutex<HashMap<Key, (Arc<()>, WeakShared<Work>)>>;
static FLIGHTS: LazyLock<Flights> = LazyLock::new(|| Mutex::new(HashMap::new()));

struct Registration {
    key: Key,
    identity: Arc<()>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut flights = FLIGHTS.lock().unwrap();
        if flights.get(&self.key).is_some_and(|(current, _)| Arc::ptr_eq(current, &self.identity)) {
            flights.remove(&self.key);
        }
    }
}

impl CheckoutProbe {
    pub(crate) async fn read(self, directory: &Path) -> Result<Output, Error> {
        let flight = {
            let key = (directory.to_path_buf(), self);
            let mut flights = FLIGHTS.lock().unwrap();
            if let Some(active) = flights.get(&key).and_then(|(_, weak)| weak.upgrade()) {
                active
            } else {
                let identity = Arc::new(());
                let registration = Registration { key: key.clone(), identity: identity.clone() };
                let directory = key.0.clone();
                let read = async move {
                    let args: &[&str] = match self {
                        Self::TopLevel => &["rev-parse", "--show-toplevel"],
                        Self::CommonDirectory => &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                    };
                    // A joiner must arrive before Git can observe the repository.
                    run_probe_after_slot(&directory, args, 16 * 1024, || drop(registration)).await
                }
                .boxed()
                .shared();
                flights.insert(key, (identity, read.downgrade().unwrap()));
                read
            }
        };
        flight.await
    }
}

#[cfg(test)]
tokio::task_local! {
    static AFTER_SPAWN: Arc<crate::worktrees::fence_test_trace::Pause>;
}

#[cfg(test)]
pub(super) async fn after_spawn() {
    if let Ok(pause) = AFTER_SPAWN.try_with(Arc::clone) {
        pause.reached.add_permits(1);
        pause.release.acquire().await.unwrap().forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        git_exec::run,
        worktrees::fence_test_trace::{Pause, REQUEST},
    };
    use std::task::Poll;

    #[tokio::test]
    async fn concurrent_checkout_reads_share_one_queued_command() {
        let _serial = crate::git_exec::test_git_serial().await;
        let directory = crate::shared::test_dir("git-checkout-probe");
        run(&directory, &["init", "--quiet"], 4096).await.unwrap().ok().unwrap();
        let trace = Arc::new(Mutex::new(Vec::new()));
        REQUEST
            .scope(("probe", trace.clone()), async {
                let workers = super::super::PROBE_SLOTS.acquire_many(4).await.unwrap();
                let mut first = Box::pin(CheckoutProbe::TopLevel.read(&directory));
                let mut second = Box::pin(CheckoutProbe::TopLevel.read(&directory));
                assert!(matches!(futures_util::poll!(&mut first), Poll::Pending));
                assert!(matches!(futures_util::poll!(&mut second), Poll::Pending));
                drop(workers);
                let (first, second) = tokio::join!(first, second);
                assert_eq!(first.unwrap().code, 0);
                assert_eq!(second.unwrap().code, 0);
                assert_eq!(
                    trace.lock().unwrap().iter().filter(|line| *line == "probe git command rev-parse").count(),
                    1
                );
            })
            .await;
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn dropping_the_last_waiter_withdraws_the_queued_probe() {
        let _serial = crate::git_exec::test_git_serial().await;
        let directory = crate::shared::test_dir("git-checkout-abandoned");
        let key = (directory.clone(), CheckoutProbe::CommonDirectory);
        let workers = super::super::PROBE_SLOTS.acquire_many(4).await.unwrap();
        let mut read = Box::pin(CheckoutProbe::CommonDirectory.read(&directory));
        assert!(matches!(futures_util::poll!(&mut read), Poll::Pending));
        assert!(FLIGHTS.lock().unwrap().contains_key(&key));
        drop(read);
        assert!(!FLIGHTS.lock().unwrap().contains_key(&key));
        drop(workers);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn a_caller_arriving_after_spawn_gets_a_fresh_git_observation() {
        let _serial = crate::git_exec::test_git_serial().await;
        let directory = crate::shared::test_dir("git-checkout-fresh-after-spawn");
        let pause =
            Arc::new(Pause { reached: tokio::sync::Semaphore::new(0), release: tokio::sync::Semaphore::new(0) });
        let first = tokio::spawn(AFTER_SPAWN.scope(pause.clone(), {
            let directory = directory.clone();
            async move { CheckoutProbe::TopLevel.read(&directory).await }
        }));
        // The first request remains outstanding even after its command has started.
        pause.reached.acquire().await.unwrap().forget();
        run(&directory, &["init", "--quiet"], 4096).await.unwrap().ok().unwrap();
        let later =
            tokio::time::timeout(std::time::Duration::from_secs(5), CheckoutProbe::TopLevel.read(&directory)).await;
        pause.release.add_permits(1);
        first.await.unwrap().unwrap();
        assert_eq!(later.expect("late caller must not wait for the first probe").unwrap().code, 0);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn worktree_probe_is_not_starved_when_general_git_slots_are_full() {
        let _serial = crate::git_exec::test_git_serial().await;
        let directory = crate::shared::test_dir("git-probe-no-starve");
        run(&directory, &["init", "--quiet"], 4096).await.unwrap().ok().unwrap();
        let saturated = super::super::SLOTS.acquire_many(4).await.unwrap();
        let probe = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::super::run_probe(&directory, &["rev-parse", "--show-toplevel"], 4096),
        )
        .await;
        drop(saturated);
        assert_eq!(probe.expect("probe lane must not block behind general SLOTS").unwrap().code, 0);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
