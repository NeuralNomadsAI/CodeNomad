//! Background offer for the Preview feed, separate from the desktop installer.
mod counted;
mod fetch;
#[cfg(test)]
mod free_tests;
#[cfg(test)]
#[path = "regression_install.rs"]
mod regression_install;
#[cfg(test)]
mod tests;
mod version;

use std::{
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

use reqwest::{Client, Url};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) use crate::config::is_alpha_version as is_alpha;
use crate::{Shared, config::VERSION, settings::Settings};

use self::fetch::{Offers, latest, latest_stable_only};
pub(crate) use self::version::compare_versions;

const REPO: &str = "NeuralNomadsAI/CodeNomad";
const INTERVAL: Duration = Duration::from_secs(15 * 60);
static USER_AGENT: LazyLock<String> = LazyLock::new(|| format!("CodeNomad-CLI/{VERSION}"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfigStamp {
    Missing,
    Present {
        len: u64,
        modified: SystemTime,
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
    },
}

impl ConfigStamp {
    fn read(path: &Path) -> Option<Self> {
        match std::fs::metadata(path) {
            Ok(meta) => {
                let modified = meta.modified().ok()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    Some(Self::Present { len: meta.len(), modified, dev: meta.dev(), ino: meta.ino() })
                }
                #[cfg(not(unix))]
                {
                    Some(Self::Present { len: meta.len(), modified })
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(Self::Missing),
            Err(_) => None,
        }
    }
}

struct State {
    feed: &'static str,
    config_stamp: Option<ConfigStamp>,
    update: Option<Value>,
    rune_update: Option<Value>,
    latest_stable: Option<(String, String)>,
    latest_stable_generation: u64,
    latest_stable_rune: Option<Value>,
    latest_stable_rune_generation: u64,
    stable_checked: bool,
    in_flight: usize,
    /// True on initial startup in `stable` mode, on periodic poll ticks, and when switching to
    /// `stable` before any release list has been fetched (and none is in flight).
    stable_due: bool,
    generation: u64,
}

type OfferResult = Result<Option<Value>, ()>;

impl State {
    fn apply_updates(&mut self, update: OfferResult, rune_update: OfferResult) {
        // A previous unified offer belongs to Rune if the legacy client now has its own release.
        if self.update.as_ref().is_some_and(|offer| offer["rune"] == true) {
            self.rune_update = self.update.take();
        }
        if let Ok(offer) = update {
            self.update = offer;
        }
        self.update.get_or_insert(Value::Null);
        if let Ok(offer) = rune_update {
            self.rune_update = offer;
        }
    }
}

pub(crate) struct Monitor {
    state: Mutex<State>,
    changed: Notify,
}

struct InFlightGuard {
    app: Shared,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut state = self.app.releases.state.lock().unwrap_or_else(|e| e.into_inner());
        state.in_flight = state.in_flight.saturating_sub(1);
        if state.feed == "stable" && !state.stable_checked && state.in_flight == 0 && !state.stable_due {
            state.stable_due = true;
            self.app.releases.changed.notify_one();
        }
    }
}

impl Monitor {
    pub(crate) fn new(settings: &Settings) -> Self {
        let (feed, config_stamp) = settings.with_server_owner_locked(|server| {
            (super::update_feed(server), ConfigStamp::read(&settings.location.config))
        });
        Self {
            state: Mutex::new(State {
                feed,
                config_stamp,
                update: (feed == "stable").then_some(Value::Null),
                rune_update: None,
                latest_stable: None,
                latest_stable_generation: 0,
                latest_stable_rune: None,
                latest_stable_rune_generation: 0,
                stable_checked: false,
                in_flight: 0,
                stable_due: feed == "stable",
                generation: 0,
            }),
            changed: Notify::new(),
        }
    }

    pub(crate) fn snapshot(&self) -> (&'static str, Option<Value>, Option<Value>, Option<(String, String)>) {
        let state = self.state.lock().unwrap();
        (state.feed, state.update.clone(), state.rune_update.clone(), state.latest_stable.clone())
    }

    pub(crate) fn update_feed(&self, settings: &Settings) {
        if let Some(stamp) = ConfigStamp::read(&settings.location.config)
            && self.state.lock().unwrap().config_stamp == Some(stamp)
        {
            return;
        }
        settings.with_server_owner_locked(|server| {
            let stamp = ConfigStamp::read(&settings.location.config);
            let feed = super::update_feed(server);
            let mut state = self.state.lock().unwrap();
            state.config_stamp = stamp;
            apply_feed(&mut state, &self.changed, feed);
        });
    }

    pub(crate) fn record_feed(&self, feed: &'static str, config_path: &Path) {
        let stamp = ConfigStamp::read(config_path);
        let mut state = self.state.lock().unwrap();
        state.config_stamp = stamp;
        apply_feed(&mut state, &self.changed, feed);
    }

    #[cfg(test)]
    pub(crate) fn set_feed(&self, feed: &'static str) {
        let mut state = self.state.lock().unwrap();
        state.config_stamp = None;
        apply_feed(&mut state, &self.changed, feed);
    }
}

fn apply_feed(state: &mut State, changed: &Notify, feed: &'static str) {
    if state.feed != feed {
        state.feed = feed;
        state.generation = state.generation.wrapping_add(1);
        if feed == "stable" {
            state.update = Some(Value::Null);
            state.rune_update = state.latest_stable_rune.clone();
            state.stable_due = !state.stable_checked && state.in_flight == 0;
        } else {
            state.update = None;
            state.rune_update = None;
            state.stable_due = false;
        }
        changed.notify_one();
    }
}

pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
    let url = match crate::bench::releases_fixture() {
        Some(url) => url,
        None if crate::bench::isolated_opencode() => return,
        None => Url::parse("https://api.github.com/").unwrap(),
    };
    let repo = std::env::var("CODENOMAD_GITHUB_REPO").unwrap_or_else(|_| REPO.into());
    run_with_base(app, shutdown, url, repo).await;
}

/// The monitor's next sleep: the rate-limit reset hint clamped to 3900 s plus under a minute of
/// jitter, never shorter than the regular poll interval; `None` (no 403 hint) is the interval.
fn backoff_sleep(wait: Option<Duration>) -> Duration {
    let Some(wait) = wait else { return INTERVAL };
    let clamped = wait.min(Duration::from_secs(3900));
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let jitter = Duration::from_secs((now.as_secs() ^ u64::from(now.subsec_nanos())) % 60);
    (clamped + jitter).max(INTERVAL)
}

pub(crate) async fn run_with_base(app: Shared, shutdown: CancellationToken, url: Url, repo: String) {
    let monitor = &app.releases;
    let repo = repo.trim().to_owned();
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty() || p.chars().any(char::is_whitespace)) {
        return;
    }
    let mut client = Client::builder().user_agent(USER_AGENT.as_str()).timeout(Duration::from_secs(15));
    if url.scheme() == "http" {
        client = client.no_proxy().redirect(reqwest::redirect::Policy::none());
    }
    let Ok(client) = client.build() else { return };
    let mut wait_hint: Option<Duration> = None;
    loop {
        let (feed, generation, need_stable) = {
            let state = monitor.state.lock().unwrap();
            (state.feed, state.generation, state.stable_due)
        };
        if feed == "preview" || feed == "alpha" {
            // Spawn so a mid-flight feed switch detaches rather than aborting:
            // Both offers stay strictly fenced by `generation`/`feed`, while `latest_stable`
            // and `latest_stable_rune` still populate from the already-started response without
            // firing an extra request.
            monitor.state.lock().unwrap().in_flight += 1;
            let app_task = app.clone();
            let client_task = client.clone();
            let url_task = url.clone();
            let repo_task = repo.clone();
            let shutdown_task = shutdown.clone();
            let handle = tokio::spawn(async move {
                let _in_flight = InFlightGuard { app: app_task.clone() };
                let result = tokio::select! {
                    biased;
                    _ = shutdown_task.cancelled() => return None,
                    result = latest(&client_task, url_task, &repo_task, VERSION, feed) => result,
                };
                match result {
                    Ok(Offers { update, rune_update, stable, stable_rune, wait }) => {
                        let mut state = app_task.releases.state.lock().unwrap();
                        if state.generation == generation && state.feed == feed {
                            state.apply_updates(update, rune_update);
                        }
                        if !state.stable_checked || generation >= state.latest_stable_rune_generation {
                            state.latest_stable_rune = stable_rune;
                            state.latest_stable_rune_generation = generation;
                            if state.feed == "stable" {
                                state.rune_update = state.latest_stable_rune.clone();
                            }
                        }
                        state.stable_checked = true;
                        state.stable_due = false;
                        if let Some(stable) = stable
                            && (state.latest_stable.is_none() || generation >= state.latest_stable_generation)
                        {
                            state.latest_stable = Some(stable);
                            state.latest_stable_generation = generation;
                        }
                        wait
                    }
                    Err(err) => err.wait,
                }
            });
            let abort = handle.abort_handle();
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    abort.abort();
                    return;
                }
                _ = monitor.changed.notified() => continue,
                hint = handle => wait_hint = hint.ok().flatten(),
            }
        } else if need_stable {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = monitor.changed.notified() => continue,
                result = latest_stable_only(&client, url.clone(), &repo, VERSION) => {
                    wait_hint = match result {
                        Err(err) => err.wait,
                        Ok((rune_offer, stable)) => {
                            let mut state = monitor.state.lock().unwrap();
                            if state.generation == generation && state.feed == "stable" {
                                state.update = Some(Value::Null);
                                if !state.stable_checked || generation >= state.latest_stable_rune_generation {
                                    state.latest_stable_rune = rune_offer;
                                    state.latest_stable_rune_generation = generation;
                                }
                                state.rune_update = state.latest_stable_rune.clone();
                                state.stable_checked = true;
                                if let Some(stable) = stable
                                    && (state.latest_stable.is_none() || generation >= state.latest_stable_generation)
                                {
                                    state.latest_stable = Some(stable);
                                    state.latest_stable_generation = generation;
                                }
                                state.stable_due = false;
                            }
                            None
                        }
                    };
                }
            }
        }
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = monitor.changed.notified() => (),
            _ = tokio::time::sleep(backoff_sleep(wait_hint.take())) => {
                let mut state = monitor.state.lock().unwrap();
                if state.feed == "stable" {
                    state.stable_due = true;
                }
            }
        }
    }
}
