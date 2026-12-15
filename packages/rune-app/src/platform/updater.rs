//! Native update checks and desktop install controller for CodeNomad Rune.
//!
//! All manifest parsing, SemVer downgrade checks, minisign Ed25519 verification,
//! atomic staging, and silent installer handoff live in `codenomad-desktop-updater`.

use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use crate::backend::Backend;
use codenomad_client::{Receiver, Sender, bounded, settings::info::metadata};
use std::time::Duration;

pub use codenomad_desktop_updater::{
    DEFAULT_GITHUB_API_BASE, DEFAULT_GITHUB_REPOSITORY, PreparedInstall, PreviewOrdering,
    UpdateCheckOutcome, UpdateError, UpdateFeed, UpdateInfo, UpdateLease, UpdaterConfig,
    acquire_update_lease, check_for_update, cleanup_staged, download_and_verify,
    execute_prepared_install, fetch_release_candidate, parse_public_key,
};
#[cfg(not(mobile))]
pub use codenomad_desktop_updater::{
    InstallLaunchOptions, default_staging_root, in_place_update_supported, prepare_install,
};
#[cfg(all(test, not(mobile)))]
pub use codenomad_desktop_updater::{RUNE_TARGET_SUFFIX, current_target, is_rune_target};

struct PendingInstall {
    prepared: PreparedInstall,
    _lease: UpdateLease,
    _reservation: InstallReservation,
}

static HAS_VALID_PUBKEY: OnceLock<bool> = OnceLock::new();
#[cfg(not(mobile))]
static IN_PLACE_SUPPORTED: OnceLock<bool> = OnceLock::new();
static MAIN_WAKER: OnceLock<Mutex<Option<rune::Waker>>> = OnceLock::new();
static PENDING_INSTALL: OnceLock<Mutex<Option<PendingInstall>>> = OnceLock::new();
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

fn main_waker_slot() -> &'static Mutex<Option<rune::Waker>> {
    MAIN_WAKER.get_or_init(|| Mutex::new(None))
}

fn pending_install_slot() -> &'static Mutex<Option<PendingInstall>> {
    PENDING_INSTALL.get_or_init(|| Mutex::new(None))
}

/// Registers the main window's waker so an install triggered from the Preferences window
/// can wake the main event loop for a graceful shutdown.
pub(crate) fn register_main_waker(wake: rune::Waker) {
    if let Ok(mut slot) = main_waker_slot().lock() {
        *slot = Some(wake);
    }
    #[cfg(target_os = "windows")]
    if !cfg!(test) && !rune_theme_codenomad::shell::is_headless() {
        static CLEANUP: std::sync::Once = std::sync::Once::new();
        CLEANUP.call_once(|| {
            let _ = std::thread::Builder::new().spawn(cleanup_stale_stages);
        });
    }
}

#[cfg(target_os = "windows")]
fn cleanup_stale_stages() {
    codenomad_desktop_updater::cleanup_stale_stages(&default_staging_root());
}

#[cfg(not(mobile))]
fn wake_main_window() {
    if let Ok(slot) = main_waker_slot().lock()
        && let Some(wake) = slot.as_ref()
    {
        wake();
    }
}

/// Consumes a pending graceful shutdown request armed by [`install_and_restart_async`].
pub(crate) fn take_shutdown_request() -> bool {
    SHUTDOWN_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Reports whether a verified, prepared update is waiting to execute on exit.
pub(crate) fn has_pending_install() -> bool {
    pending_install_slot()
        .lock()
        .is_ok_and(|slot| slot.is_some())
}

/// Cancels a pending update install (for example when the user aborts closing Preferences),
/// cleaning up all staged files and releasing the update lease.
#[cfg(not(mobile))]
pub(crate) fn cancel_pending_install() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    let pending = pending_install_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if let Some(pending) = pending {
        let stage_dir = pending.prepared.stage_directory().to_path_buf();
        drop(pending);
        let _ = std::fs::remove_dir_all(stage_dir);
        wake_main_window();
    }
}

/// Executes any armed post-shutdown update handoff after windows, file drafts, and the
/// owned embedded `codenomad-rs` backend have closed cleanly (never touching OpenCode).
pub(crate) fn finish_pending_install() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    let Some(pending) = pending_install_slot()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
    else {
        return;
    };
    let stage_dir = pending.prepared.stage_directory().to_path_buf();
    let PendingInstall {
        prepared,
        _lease,
        _reservation,
    } = pending;
    if let Err(err) = execute_prepared_install(prepared) {
        let _ = std::fs::remove_dir_all(stage_dir);
        eprintln!("[rune-updater] {err}");
    }
    drop(_lease);
}

/// Returns the application's release version label used for update checks.
pub fn current_app_version() -> &'static str {
    option_env!("CODENOMAD_RUNE_VERSION")
        .filter(|value| !value.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// Compile-time embedded minisign public key (`CODENOMAD_UPDATER_PUBKEY` or
/// `TAURI_UPDATER_PUBKEY`). Empty means unsigned build (in-place install disabled).
pub fn embedded_public_key() -> Option<&'static str> {
    option_env!("CODENOMAD_UPDATER_PUBKEY")
        .or(option_env!("TAURI_UPDATER_PUBKEY"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Reports whether a syntactically valid minisign public key was embedded at build time.
pub fn has_valid_embedded_public_key() -> bool {
    *HAS_VALID_PUBKEY
        .get_or_init(|| embedded_public_key().is_some_and(|key| parse_public_key(key).is_ok()))
}

/// Reports whether this running executable is an installed bundle with a valid embedded
/// public key and therefore eligible for signed in-place replacement.
pub fn in_place_ready() -> bool {
    has_valid_embedded_public_key() && supported_for_current_install()
}

/// Builds a fail-closed production `UpdaterConfig` targeting this Rune build.
#[cfg(all(test, not(mobile)))]
pub fn default_config(
    manifest_url: impl Into<String>,
    public_key: impl Into<String>,
) -> Result<UpdaterConfig, UpdateError> {
    UpdaterConfig::new(current_app_version(), manifest_url, public_key)
}

/// Reports whether the running executable is a registered install eligible for
/// silent in-place update replacement. Result is cached for the process lifetime so
/// render passes never probe the filesystem or Windows registry.
pub fn supported_for_current_install() -> bool {
    // The activity attaches Android's installer after the app starts, so it is asked each time.
    #[cfg(mobile)]
    return super::mobile_install::ready();
    #[cfg(not(mobile))]
    *IN_PLACE_SUPPORTED.get_or_init(|| in_place_update_supported(current_app_version()))
}

/// GitHub `owner/repo` queried for Rune release manifests.
pub fn repository() -> String {
    std::env::var("CODENOMAD_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|repo| {
            let mut parts = repo.split('/');
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(owner), Some(name), None)
                    if !owner.is_empty()
                        && !name.is_empty()
                        && !owner.chars().any(char::is_whitespace)
                        && !name.chars().any(char::is_whitespace)
            )
        })
        .unwrap_or_else(|| DEFAULT_GITHUB_REPOSITORY.to_string())
}

/// Resolves the effective update feed from the saved preference or the installed build label.
pub fn resolve_feed(saved_feed: Option<&str>) -> UpdateFeed {
    UpdateFeed::resolve(
        saved_feed.and_then(UpdateFeed::parse),
        current_app_version(),
    )
}

pub(crate) fn install_source_allowed(
    base: &str,
    relayed: bool,
    local_request: Option<bool>,
) -> bool {
    if cfg!(mobile) {
        return true;
    }
    // Backend bases are normalized. The link helper also accepts HTTPS and wildcard hosts.
    !relayed
        && local_request != Some(false)
        && base.starts_with("http://")
        && !base.starts_with("http://0.0.0.0")
        && codenomad_client::http::is_loopback_http_url(base)
}

pub(crate) async fn reported_feed(backend: &Backend) -> Result<Option<UpdateFeed>, String> {
    let meta = tokio::time::timeout(Duration::from_secs(5), metadata(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let local_request = meta.get("localRequest").map(|v| v.as_bool() == Some(true));
    if !install_source_allowed(&backend.base, backend.client.relayed(), local_request) {
        return Err("Desktop update requires a local request".into());
    }
    let Some(feed) = meta.get("updateFeed") else {
        return Ok(None);
    };
    feed.as_str()
        .and_then(UpdateFeed::parse)
        .map(Some)
        .ok_or_else(|| "Unknown update feed".into())
}

pub(crate) async fn offer_feed_matches(
    offer: UpdateFeed,
    backend: Option<&Backend>,
) -> Result<bool, String> {
    let reported = match backend {
        Some(backend) => reported_feed(backend).await?,
        None => None,
    };
    Ok(reported.unwrap_or_else(|| resolve_feed(None)) == offer)
}

/// Repository-bound fallback when the check has no verified Rune release URL.
pub fn release_fallback_url() -> String {
    let repo = repository();
    format!("https://github.com/{repo}/releases")
}

/// Verified update payload ready for download + minisign verification + installer handoff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallableUpdate {
    pub manifest_url: String,
    pub expected_version: String,
    pub preview_ordering: Option<PreviewOrdering>,
    pub info: UpdateInfo,
}

/// Outcome of inspecting GitHub Releases for a Rune update on the resolved feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedOffer {
    pub version: String,
    pub release_url: String,
    pub apk_url: Option<String>,
    pub feed: UpdateFeed,
    pub installable: Option<InstallableUpdate>,
}

impl VerifiedOffer {
    pub fn download_url(&self) -> &str {
        self.apk_url.as_deref().unwrap_or(&self.release_url)
    }
}

/// Asynchronous check result sent back to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate,
    Available(VerifiedOffer),
    Busy,
    Failed(String),
}

/// Asynchronous installation progress reported back to the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallProgress {
    Downloading,
    Restarting,
    OfferChanged,
    Busy,
    Failed { reason: String, release_url: String },
}

#[derive(Default)]
struct Checks {
    flights: Vec<CheckFlight>,
    offers: Vec<VerifiedOffer>,
    installing: bool,
}

struct CheckFlight {
    feed: UpdateFeed,
    cancel: Sender<()>,
    subscribers: Vec<CheckSubscriber>,
}

struct CheckSubscriber {
    result: Sender<CheckResult>,
    wake: rune::Waker,
}

impl Checks {
    fn subscribe(
        &mut self,
        feed: UpdateFeed,
        subscriber: CheckSubscriber,
    ) -> Result<Option<(Sender<()>, Receiver<()>)>, CheckSubscriber> {
        if self.installing {
            return Err(subscriber);
        }
        if let Some(flight) = self
            .flights
            .iter_mut()
            .find(|flight| flight.feed == feed && !flight.cancel.is_closed())
        {
            flight.subscribers.push(subscriber);
            return Ok(None);
        }
        let (cancel, cancelled) = bounded(1);
        self.flights.push(CheckFlight {
            feed,
            cancel: cancel.clone(),
            subscribers: vec![subscriber],
        });
        Ok(Some((cancel, cancelled)))
    }

    fn finish(
        &mut self,
        cancel: &Sender<()>,
        outcome: CheckResult,
    ) -> (CheckResult, Vec<CheckSubscriber>) {
        let index = self
            .flights
            .iter()
            .position(|flight| flight.cancel.same_channel(cancel))
            .unwrap();
        let flight = self.flights.swap_remove(index);
        let feed = flight.feed;
        let outcome = if cancel.is_closed() {
            CheckResult::Busy
        } else {
            outcome
        };
        match &outcome {
            CheckResult::UpToDate => self.offers.retain(|offer| offer.feed != feed),
            CheckResult::Available(offer) => {
                self.offers.retain(|old| old.feed != feed);
                self.offers.push(offer.clone());
            }
            CheckResult::Busy | CheckResult::Failed(_) => {}
        }
        (outcome, flight.subscribers)
    }

    fn reserve_install(&mut self, offer: &VerifiedOffer) -> Option<bool> {
        if !self.offers.contains(offer) {
            return None;
        }
        if self.installing {
            return Some(false);
        }
        self.installing = true;
        for flight in &self.flights {
            flight.cancel.close();
        }
        Some(true)
    }
}

struct InstallReservation;

impl Drop for InstallReservation {
    fn drop(&mut self) {
        checks().lock().unwrap().installing = false;
    }
}

impl CheckSubscriber {
    fn deliver(self, outcome: CheckResult) {
        let _ = self.result.try_send(outcome);
        (self.wake)();
    }
}

fn checks() -> &'static Mutex<Checks> {
    static CHECKS: OnceLock<Mutex<Checks>> = OnceLock::new();
    CHECKS.get_or_init(|| Mutex::new(Checks::default()))
}

// Different feeds must take turns. Same-feed callers subscribe to one result.
static CHECK_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn known_offer(feed: UpdateFeed) -> Option<VerifiedOffer> {
    checks()
        .lock()
        .unwrap()
        .offers
        .iter()
        .find(|offer| offer.feed == feed)
        .cloned()
}

/// Shares a non-blocking check of `latest-rune.json` among same-feed callers.
pub fn check_async(saved_feed: Option<String>, wake: rune::Waker) -> Receiver<CheckResult> {
    let (tx, rx) = bounded(1);
    let feed = resolve_feed(saved_feed.as_deref());
    let job = checks()
        .lock()
        .unwrap()
        .subscribe(feed, CheckSubscriber { result: tx, wake });
    match job {
        Ok(Some((cancel, cancelled))) => super::spawn(async move {
            let outcome = super::reads::cancellable(&cancelled, async {
                let _serial = CHECK_SERIAL.lock().await;
                run_check(
                    DEFAULT_GITHUB_API_BASE,
                    &repository(),
                    current_app_version(),
                    feed,
                )
                .await
            })
            .await
            .unwrap_or(CheckResult::Busy);
            let (outcome, subscribers) = checks().lock().unwrap().finish(&cancel, outcome);
            for subscriber in subscribers {
                subscriber.deliver(outcome.clone());
            }
        }),
        Err(subscriber) => subscriber.deliver(CheckResult::Busy),
        Ok(None) => {}
    }
    rx
}

async fn run_check(
    api_base: &str,
    repo: &str,
    current_version: &str,
    feed: UpdateFeed,
) -> CheckResult {
    #[cfg(not(mobile))]
    let Ok(_lease) = acquire_update_lease() else {
        return CheckResult::Busy;
    };
    // Shortcut: iOS installs come from outside the app (Sideloadly, later the App Store), so it
    // checks no feed; an iOS check comes with a signed distribution channel.
    if cfg!(target_os = "ios") {
        return CheckResult::UpToDate;
    }
    let result = if cfg!(target_os = "android") {
        codenomad_desktop_updater::fetch_android_release_candidate(
            api_base,
            repo,
            current_version,
            feed,
        )
        .await
    } else {
        fetch_release_candidate(api_base, repo, current_version, feed).await
    };
    let discovered = match result {
        Ok(Some(release)) => release,
        Ok(None) => return CheckResult::UpToDate,
        Err(err) => return CheckResult::Failed(err.to_string()),
    };
    let mut offer = VerifiedOffer {
        version: discovered.candidate.version.clone(),
        release_url: discovered.release_url,
        apk_url: None,
        feed,
        installable: None,
    };

    let config = embedded_public_key()
        .filter(|key| parse_public_key(key).is_ok())
        .and_then(|key| UpdaterConfig::new(current_version, &discovered.manifest_url, key).ok());
    let Some(cfg) = config else {
        return if cfg!(target_os = "android") {
            CheckResult::Failed("Android update verification unavailable".into())
        } else {
            CheckResult::Available(offer)
        };
    };
    let cfg = cfg.with_release_candidate(&discovered.candidate);

    match check_for_update(&cfg).await {
        Ok(UpdateCheckOutcome::Available(info)) => {
            if cfg!(target_os = "android") {
                match discovered.candidate.android_apk_urls(repo) {
                    Ok(urls) if urls.iter().any(|url| url.as_str() == info.url) => {
                        offer.apk_url = Some(info.url.clone())
                    }
                    _ => {
                        return CheckResult::Failed(
                            "Android APK does not match the selected release".into(),
                        );
                    }
                }
            }
            offer.installable = supported_for_current_install().then_some(InstallableUpdate {
                manifest_url: discovered.manifest_url,
                expected_version: discovered.candidate.version,
                preview_ordering: discovered.candidate.preview_ordering,
                info,
            });
            CheckResult::Available(offer)
        }
        Ok(UpdateCheckOutcome::UpToDate { .. }) => CheckResult::UpToDate,
        Err(UpdateError::TargetUnavailable { .. }) if !cfg!(target_os = "android") => {
            CheckResult::Available(offer)
        }
        Err(err) => CheckResult::Failed(err.to_string()),
    }
}

#[cfg(not(mobile))]
fn install_launch_options(current_version: &str) -> InstallLaunchOptions {
    let config_file = super::data_profiles::active()
        .ok()
        .map(|profile| profile.config_file.as_path());
    let profile = super::setting("CODENOMAD_PROFILE");
    let channel = super::setting("CODENOMAD_UPDATE_CHANNEL");
    install_launch_options_for(
        current_version,
        config_file,
        profile.as_deref(),
        channel.as_deref(),
    )
}

#[cfg(not(mobile))]
fn install_launch_options_for(
    current_version: &str,
    config_file: Option<&std::path::Path>,
    profile_env: Option<&str>,
    channel_env: Option<&str>,
) -> InstallLaunchOptions {
    let mut options = InstallLaunchOptions::silent_update(current_version);
    if let Some(config_file) = config_file {
        options
            .relaunch_env
            .push(("CLI_CONFIG".into(), config_file.as_os_str().to_os_string()));
    }
    if let Some(profile) = profile_env {
        options
            .relaunch_env
            .push(("CODENOMAD_PROFILE".into(), profile.into()));
    } else if let Some(channel) = channel_env {
        options
            .relaunch_env
            .push(("CODENOMAD_UPDATE_CHANNEL".into(), channel.into()));
    }
    options.relaunch_env_remove.extend([
        "RUNE_RESTORE_PROFILE".into(),
        "RUNE_AUTOMATION_PROFILE".into(),
        "CODENOMAD_AUTOMATION_RELAUNCH".into(),
    ]);
    options
}

async fn finish_install(
    lease: Option<UpdateLease>,
    reservation: InstallReservation,
    tx: Sender<InstallProgress>,
    progress: InstallProgress,
    wake: rune::Waker,
) {
    drop(lease);
    drop(reservation);
    let _ = tx.send(progress).await;
    wake();
}

/// Downloads, cryptographically verifies (minisign Ed25519 + SHA-256 + `version:<v>`),
/// and pre-stages the platform install BEFORE requesting a normal graceful window close.
///
/// The main window's close handler saves tabs, unsaved file drafts, and Preferences, then
/// `platform::finish()` stops only the owned embedded `codenomad-rs` server (never touching
/// the shared OpenCode daemon), and [`finish_pending_install`] executes the final handoff.
pub fn install_and_restart_async(
    offer: VerifiedOffer,
    backend: Option<Backend>,
    wake: rune::Waker,
) -> Option<Receiver<InstallProgress>> {
    let (tx, rx) = bounded(4);
    if !checks().lock().unwrap().reserve_install(&offer)? {
        let _ = tx.try_send(InstallProgress::Busy);
        wake();
        return Some(rx);
    }
    let reservation = InstallReservation;
    let current = current_app_version();
    super::spawn(async move {
        let serial = CHECK_SERIAL.lock().await;
        let Ok(lease) = acquire_update_lease() else {
            drop(serial);
            finish_install(None, reservation, tx, InstallProgress::Busy, wake).await;
            return;
        };
        drop(serial);
        match offer_feed_matches(offer.feed, backend.as_ref()).await {
            Ok(true) => {}
            Ok(false) => {
                finish_install(
                    Some(lease),
                    reservation,
                    tx,
                    InstallProgress::OfferChanged,
                    wake,
                )
                .await;
                return;
            }
            Err(reason) => {
                finish_install(
                    Some(lease),
                    reservation,
                    tx,
                    InstallProgress::Failed {
                        reason,
                        release_url: release_fallback_url(),
                    },
                    wake,
                )
                .await;
                return;
            }
        }
        let release_url = offer.release_url.clone();
        let (Some(pubkey), Some(installable)) = (
            embedded_public_key().filter(|key| parse_public_key(key).is_ok()),
            offer
                .installable
                .filter(|_| supported_for_current_install()),
        ) else {
            finish_install(
                Some(lease),
                reservation,
                tx,
                InstallProgress::Failed {
                    reason: "In-place update is unavailable for this build".into(),
                    release_url,
                },
                wake,
            )
            .await;
            return;
        };

        let Ok(mut cfg) = UpdaterConfig::new(current, &installable.manifest_url, pubkey) else {
            finish_install(
                Some(lease),
                reservation,
                tx,
                InstallProgress::Failed {
                    reason: "Unsupported desktop platform for in-place update".into(),
                    release_url,
                },
                wake,
            )
            .await;
            return;
        };
        cfg = match installable.preview_ordering {
            Some(ordering) => cfg.with_preview_ordering(&installable.expected_version, ordering),
            None => cfg.with_expected_version(&installable.expected_version),
        };

        let _ = tx.send(InstallProgress::Downloading).await;
        wake();

        // Android's installer reads the APK from the app's own cache folder.
        #[cfg(mobile)]
        let Some(staging_root) = super::mobile_install::staging_root() else {
            finish_install(
                Some(lease),
                reservation,
                tx,
                InstallProgress::Failed {
                    reason: "Android installer unavailable".into(),
                    release_url,
                },
                wake,
            )
            .await;
            return;
        };
        #[cfg(not(mobile))]
        let staging_root = default_staging_root();
        let staged = match download_and_verify(&cfg, &installable.info, &staging_root).await {
            Ok(staged) => staged,
            Err(err) => {
                finish_install(
                    Some(lease),
                    reservation,
                    tx,
                    InstallProgress::Failed {
                        reason: err.to_string(),
                        release_url,
                    },
                    wake,
                )
                .await;
                return;
            }
        };

        // Android replaces the app and ends this process; only a failure comes back.
        #[cfg(mobile)]
        {
            let _ = tx.send(InstallProgress::Restarting).await;
            wake();
            let (failed, reason) = codenomad_client::bounded(1);
            let on_failed = Box::new(move |reason: String| {
                let _ = failed.try_send(reason);
            });
            let reason = match super::mobile_install::install(
                &staged.artifact_path,
                &staged.sha256,
                on_failed,
            ) {
                Ok(()) => reason
                    .recv()
                    .await
                    .unwrap_or_else(|_| "Android installer closed".into()),
                Err(reason) => reason,
            };
            let _ = cleanup_staged(&staged);
            finish_install(
                Some(lease),
                reservation,
                tx,
                InstallProgress::Failed {
                    reason,
                    release_url,
                },
                wake,
            )
            .await;
        }
        #[cfg(not(mobile))]
        {
            let launch_options = install_launch_options(current);
            let prepared =
                tokio::task::spawn_blocking(move || -> Result<PreparedInstall, UpdateError> {
                    let result = prepare_install(&staged, &launch_options);
                    if result.is_err() {
                        let _ = cleanup_staged(&staged);
                    }
                    result
                })
                .await;

            match prepared {
                Ok(Ok(prepared)) => {
                    if let Ok(mut slot) = pending_install_slot().lock() {
                        *slot = Some(PendingInstall {
                            prepared,
                            _lease: lease,
                            _reservation: reservation,
                        });
                    } else {
                        let stage_dir = prepared.stage_directory().to_path_buf();
                        drop(prepared);
                        let _ = std::fs::remove_dir_all(stage_dir);
                        finish_install(
                            Some(lease),
                            reservation,
                            tx,
                            InstallProgress::Failed {
                                reason: "Failed to arm pending update handoff".into(),
                                release_url,
                            },
                            wake,
                        )
                        .await;
                        return;
                    }
                    SHUTDOWN_REQUESTED.store(true, Ordering::Release);
                    let _ = tx.send(InstallProgress::Restarting).await;
                    wake();
                    wake_main_window();
                }
                Ok(Err(err)) => {
                    finish_install(
                        Some(lease),
                        reservation,
                        tx,
                        InstallProgress::Failed {
                            reason: err.to_string(),
                            release_url,
                        },
                        wake,
                    )
                    .await;
                }
                Err(join_err) => {
                    finish_install(
                        Some(lease),
                        reservation,
                        tx,
                        InstallProgress::Failed {
                            reason: join_err.to_string(),
                            release_url,
                        },
                        wake,
                    )
                    .await;
                }
            }
        }
    });
    Some(rx)
}

#[cfg(test)]
pub(crate) fn lock_for_test() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
pub(crate) fn fixture_offer(version: &str, feed: UpdateFeed) -> VerifiedOffer {
    let release_url =
        format!("https://github.com/{DEFAULT_GITHUB_REPOSITORY}/releases/tag/v{version}");
    VerifiedOffer {
        version: version.into(),
        release_url: release_url.clone(),
        apk_url: None,
        feed,
        installable: Some(InstallableUpdate {
            manifest_url: format!("{release_url}/latest-rune.json"),
            expected_version: version.into(),
            preview_ordering: None,
            info: UpdateInfo {
                version: version.into(),
                target: "windows-x86_64-rune".into(),
                url: format!("{release_url}/setup.exe"),
                signature: String::new(),
                notes: None,
                pub_date: None,
                sha256: None,
            },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_feed_subscribers_share_one_check_and_transient_errors_keep_its_offer() {
        let feed = UpdateFeed::Alpha;
        let offer = fixture_offer("2.0.0-alpha.1", feed);
        let result = CheckResult::Available(offer.clone());
        let mut checks = Checks::default();
        let subscribe = |checks: &mut Checks| {
            let (tx, rx) = bounded(1);
            let started = checks.subscribe(
                feed,
                CheckSubscriber {
                    result: tx,
                    wake: std::sync::Arc::new(|| {}),
                },
            );
            (started.ok().flatten(), rx)
        };
        let (first, launcher) = subscribe(&mut checks);
        let (second, info) = subscribe(&mut checks);
        let (cancel, _cancelled) = first.unwrap();
        assert!(second.is_none());
        let (outcome, subscribers) = checks.finish(&cancel, result.clone());
        for subscriber in subscribers {
            subscriber.deliver(outcome.clone());
        }
        assert_eq!(launcher.try_recv().unwrap(), result);
        assert_eq!(info.try_recv().unwrap(), result);

        for transient in [CheckResult::Busy, CheckResult::Failed("offline".into())] {
            let (started, _) = subscribe(&mut checks);
            let (cancel, _cancelled) = started.unwrap();
            checks.finish(&cancel, transient);
            assert_eq!(checks.offers, [offer.clone()]);
        }
        let (job, _) = subscribe(&mut checks);
        let (cancel, _cancelled) = job.unwrap();
        assert_eq!(checks.reserve_install(&offer), Some(true));
        assert!(cancel.is_closed());
        assert_eq!(
            checks.finish(&cancel, CheckResult::UpToDate).0,
            CheckResult::Busy
        );
        assert_eq!(checks.offers, [offer.clone()]);
        checks.installing = false;
        let (job, _) = subscribe(&mut checks);
        let (cancel, _cancelled) = job.unwrap();
        checks.finish(&cancel, CheckResult::UpToDate);
        assert!(checks.offers.is_empty());
        assert_eq!(checks.reserve_install(&offer), None);
    }

    #[test]
    fn missing_local_request_requires_direct_loopback_on_desktop() {
        for base in [
            "http://127.0.0.1:4123/",
            "http://localhost/",
            "http://[::1]/",
        ] {
            assert!(install_source_allowed(base, false, None));
            assert!(install_source_allowed(base, false, Some(true)));
        }
        for base in ["https://remote.invalid/", "https://127.0.0.1:9898/"] {
            assert_eq!(
                install_source_allowed(base, false, None),
                cfg!(mobile),
                "{base}"
            );
        }
    }

    #[test]
    fn local_request_cannot_override_the_desktop_transport() {
        for base in [
            "https://remote.invalid/",
            "https://127.0.0.1:9898/",
            "http://remote.invalid/",
            "http://0.0.0.0:4123/",
        ] {
            assert_eq!(
                install_source_allowed(base, false, Some(true)),
                cfg!(mobile),
                "{base}"
            );
        }
    }

    #[test]
    fn relay_cannot_confirm_desktop_install_even_from_a_local_listener() {
        let relay = "http://127.0.0.1:4123/api/backends/test/";
        for local in [None, Some(true), Some(false)] {
            assert_eq!(
                install_source_allowed(relay, true, local),
                cfg!(mobile),
                "{local:?}"
            );
        }
    }

    #[test]
    fn installer_revalidates_the_feed_of_a_retained_offer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn check(body: &'static str, offer: UpdateFeed) -> Result<bool, String> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let backend =
                Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
                    .unwrap();
            let server = tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let size = client.read(&mut request).await.unwrap();
                assert!(request[..size].starts_with(b"GET /api/meta "));
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                client.write_all(response.as_bytes()).await.unwrap();
            });
            let result = offer_feed_matches(offer, Some(&backend)).await;
            server.await.unwrap();
            result
        }
        super::super::block_on(async {
            let stable = r#"{"updateFeed":"stable"}"#;
            assert_eq!(check(stable, UpdateFeed::Alpha).await, Ok(false));
            assert_eq!(check(stable, UpdateFeed::Stable).await, Ok(true));
            let default = resolve_feed(None);
            assert_eq!(check("{}", default).await, Ok(true));
            assert!(check(r#"{"updateFeed":"nightly"}"#, default).await.is_err());
            let remote = r#"{"localRequest":false,"updateFeed":"stable"}"#;
            let malformed = r#"{"localRequest":"true","updateFeed":"stable"}"#;
            for body in [remote, malformed] {
                let result = check(body, UpdateFeed::Stable).await;
                if cfg!(mobile) {
                    assert_eq!(result, Ok(true));
                } else {
                    assert!(result.is_err());
                }
            }
        });
    }

    #[cfg(not(mobile))]
    #[test]
    fn adapter_builds_fail_closed_config_for_current_desktop_target() {
        let cfg = default_config(
            "https://github.com/NeuralNomadsAI/CodeNomad/releases/download/v1.2.1/latest-rune.json",
            "placeholder-pubkey",
        )
        .expect("desktop target supported");
        assert_eq!(cfg.current_version, current_app_version());
        assert_eq!(Some(cfg.target.as_str()), current_target());
        assert!(cfg.target.ends_with(RUNE_TARGET_SUFFIX));
        assert!(is_rune_target(&cfg.target));
        // Test binaries are unsigned and run outside an install directory.
        assert!(!in_place_ready());
    }

    #[test]
    fn feed_resolution_and_manual_release_fallback() {
        assert_eq!(resolve_feed(Some("alpha")), UpdateFeed::Alpha);
        assert_eq!(resolve_feed(Some("preview")), UpdateFeed::Preview);
        assert_eq!(resolve_feed(Some("stable")), UpdateFeed::Stable);
        assert!(release_fallback_url().ends_with("/releases"));
    }

    #[test]
    fn terminal_install_outcomes_release_lease_and_reservation_before_waking_ui() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct OfferGuard(UpdateFeed);
        impl Drop for OfferGuard {
            fn drop(&mut self) {
                checks()
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .offers
                    .retain(|old| old.feed != self.0);
            }
        }

        let _serial = lock_for_test();
        let run_case = |offer: VerifiedOffer, backend: Option<Backend>| {
            let _guard = OfferGuard(offer.feed);
            {
                let mut guard = checks().lock().unwrap();
                guard.offers.retain(|old| old.feed != offer.feed);
                guard.offers.push(offer.clone());
            }
            let (wake_tx, wake_rx) = bounded(1);
            let wake: rune::Waker = std::sync::Arc::new(move || {
                let not_installing = !checks().lock().unwrap().installing;
                let lease_free = acquire_update_lease().is_ok();
                let _ = wake_tx.try_send((not_installing, lease_free));
            });
            let rx = install_and_restart_async(offer, backend, wake).expect("install reserved");
            super::super::block_on(async move {
                let progress = rx.recv().await.unwrap();
                let observed = wake_rx.recv().await.unwrap();
                assert!(rx.recv().await.is_err());
                (progress, observed)
            })
        };

        // 1. Failed path (unsigned test binary outside an install directory).
        let default_feed = resolve_feed(None);
        let (progress, (not_installing, lease_free)) =
            run_case(fixture_offer("2.0.0", default_feed), None);
        assert!(matches!(progress, InstallProgress::Failed { .. }));
        assert!(
            not_installing,
            "InstallReservation must be dropped before waking UI on Failed"
        );
        assert!(
            lease_free,
            "UpdateLease must be dropped before waking UI on Failed"
        );

        // 2. OfferChanged path (backend reports a different feed than the retained offer).
        let (progress, (not_installing, lease_free)) = super::super::block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let backend =
                Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
                    .unwrap();
            let server = tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = client.read(&mut request).await.unwrap();
                let body = r#"{"updateFeed":"stable"}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                client.write_all(response.as_bytes()).await.unwrap();
            });
            let offer = fixture_offer("2.0.0-alpha.1", UpdateFeed::Alpha);
            let _guard = OfferGuard(offer.feed);
            {
                let mut guard = checks().lock().unwrap();
                guard.offers.retain(|old| old.feed != offer.feed);
                guard.offers.push(offer.clone());
            }
            let (wake_tx, wake_rx) = bounded(1);
            let wake: rune::Waker = std::sync::Arc::new(move || {
                let not_installing = !checks().lock().unwrap().installing;
                let lease_free = acquire_update_lease().is_ok();
                let _ = wake_tx.try_send((not_installing, lease_free));
            });
            let rx =
                install_and_restart_async(offer, Some(backend), wake).expect("install reserved");
            let progress = rx.recv().await.unwrap();
            let observed = wake_rx.recv().await.unwrap();
            assert!(rx.recv().await.is_err());
            server.await.unwrap();
            (progress, observed)
        });
        assert_eq!(progress, InstallProgress::OfferChanged);
        assert!(
            not_installing,
            "InstallReservation must be dropped before waking UI on OfferChanged"
        );
        assert!(
            lease_free,
            "UpdateLease must be dropped before waking UI on OfferChanged"
        );

        // 3. Busy path (external UpdateLease already held).
        let held_lease = acquire_update_lease().expect("acquire external update lease");
        let (progress, (not_installing, lease_free)) =
            run_case(fixture_offer("2.0.1", default_feed), None);
        drop(held_lease);
        assert_eq!(progress, InstallProgress::Busy);
        assert!(
            not_installing,
            "InstallReservation must be dropped before waking UI on Busy"
        );
        assert!(!lease_free);
    }

    #[cfg(not(mobile))]
    #[test]
    fn install_launch_options_preserve_config_and_pinned_profile_while_clearing_handoffs() {
        use std::{ffi::OsString, path::Path};

        let cfg = Path::new("/opt/codenomad/custom/config.yaml");
        let pinned = install_launch_options_for("1.2.0", Some(cfg), Some("work"), Some("legacy"));
        assert_eq!(
            pinned.relaunch_env,
            vec![
                (OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string()),
                (OsString::from("CODENOMAD_PROFILE"), OsString::from("work")),
            ]
        );
        assert_eq!(
            pinned.relaunch_env_remove,
            vec![
                OsString::from("RUNE_RESTORE_PROFILE"),
                OsString::from("RUNE_AUTOMATION_PROFILE"),
                OsString::from("CODENOMAD_AUTOMATION_RELAUNCH"),
            ]
        );

        let legacy = install_launch_options_for("1.2.0", Some(cfg), None, Some("dev-v2"));
        assert_eq!(
            legacy.relaunch_env,
            vec![
                (OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string()),
                (
                    OsString::from("CODENOMAD_UPDATE_CHANNEL"),
                    OsString::from("dev-v2"),
                ),
            ]
        );

        let unpinned = install_launch_options_for("1.2.0", Some(cfg), None, None);
        assert_eq!(
            unpinned.relaunch_env,
            vec![(OsString::from("CLI_CONFIG"), cfg.as_os_str().to_os_string())]
        );
    }

    #[test]
    fn graceful_shutdown_handoff_flags_and_cleanup_are_idempotent() {
        assert!(!super::has_pending_install());
        assert!(!super::take_shutdown_request());
        super::SHUTDOWN_REQUESTED.store(true, super::Ordering::Release);
        assert!(super::take_shutdown_request());
        assert!(!super::take_shutdown_request());
        super::cancel_pending_install();
        super::finish_pending_install();
        assert!(!super::has_pending_install());
    }
}
