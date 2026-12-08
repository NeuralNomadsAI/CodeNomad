//! Share overlapping, read-only checkout discovery commands.
use super::{Output, run};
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
                    // Dropping the last waiter cancels the command and removes this registration.
                    let _registration = registration;
                    let args: &[&str] = match self {
                        Self::TopLevel => &["rev-parse", "--show-toplevel"],
                        Self::CommonDirectory => &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                    };
                    run(&directory, args, 16 * 1024).await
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
mod tests {
    use super::*;
    use crate::worktrees::fence_test_trace::REQUEST;
    use std::task::Poll;

    #[tokio::test]
    async fn concurrent_checkout_reads_share_only_the_pending_command() {
        let _serial = crate::git::test_git_serial().await;
        let directory = crate::shared::test_dir("git-checkout-probe");
        run(&directory, &["init", "--quiet"], 4096).await.unwrap().ok().unwrap();
        let trace = Arc::new(Mutex::new(Vec::new()));
        REQUEST
            .scope(("probe", trace.clone()), async {
                let workers = super::super::SLOTS.acquire_many(4).await.unwrap();
                let mut first = Box::pin(CheckoutProbe::TopLevel.read(&directory));
                let mut second = Box::pin(CheckoutProbe::TopLevel.read(&directory));
                assert!(matches!(futures_util::poll!(&mut first), Poll::Pending));
                assert!(matches!(futures_util::poll!(&mut second), Poll::Pending));
                drop(first);
                drop(workers);
                assert_eq!(second.await.unwrap().code, 0);
                assert_eq!(
                    trace.lock().unwrap().iter().filter(|line| *line == "probe git command rev-parse").count(),
                    1
                );
                assert!(!FLIGHTS.lock().unwrap().contains_key(&(directory.clone(), CheckoutProbe::TopLevel)));
                assert_eq!(CheckoutProbe::TopLevel.read(&directory).await.unwrap().code, 0);
                assert_eq!(
                    trace.lock().unwrap().iter().filter(|line| *line == "probe git command rev-parse").count(),
                    2
                );
            })
            .await;
        let _ = std::fs::remove_dir_all(&directory);
    }
}
