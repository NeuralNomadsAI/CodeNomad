//! Verified update download, staging, launch options, and install orchestration.

#[cfg(not(mobile))]
use std::sync::atomic::Ordering;

use crate::backend::Backend;
use codenomad_client::{Receiver, Sender, bounded};

use super::check::{CHECK_SERIAL, InstallReservation, checks};
#[cfg(not(mobile))]
use super::handoff::{PendingInstall, SHUTDOWN_REQUESTED, pending_install_slot, wake_main_window};
#[cfg(not(mobile))]
use super::{InstallLaunchOptions, PreparedInstall, default_staging_root, prepare_install};
use super::{
    InstallProgress, UpdateError, UpdateLease, UpdaterConfig, VerifiedOffer, acquire_update_lease,
    cleanup_staged, current_app_version, download_with_progress, embedded_public_key,
    offer_feed_matches, parse_public_key, release_fallback_url, supported_for_current_install,
};

#[cfg(not(mobile))]
fn install_launch_options(current_version: &str) -> InstallLaunchOptions {
    let config_file = super::super::data_profiles::active()
        .ok()
        .map(|profile| profile.config_file.as_path());
    let profile = super::super::setting("CODENOMAD_PROFILE");
    let channel = super::super::setting("CODENOMAD_UPDATE_CHANNEL");
    install_launch_options_for(
        current_version,
        config_file,
        profile.as_deref(),
        channel.as_deref(),
    )
}

#[cfg(not(mobile))]
pub(super) fn install_launch_options_for(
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
/// the shared OpenCode daemon), and [`super::finish_pending_install`] executes the final handoff.
pub fn install_and_restart_async(
    offer: VerifiedOffer,
    backend: Option<Backend>,
    wake: rune::Waker,
) -> Option<Receiver<InstallProgress>> {
    start(offer, backend, wake, None)
}

pub(super) fn start(
    offer: VerifiedOffer,
    backend: Option<Backend>,
    wake: rune::Waker,
    receipt: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Option<Receiver<InstallProgress>> {
    let (tx, rx) = bounded(4);
    if !checks().lock().unwrap().reserve_install(&offer)? {
        let _ = tx.try_send(InstallProgress::Busy);
        wake();
        return Some(rx);
    }
    let reservation = InstallReservation;
    let current = current_app_version();
    super::super::spawn(async move {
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
        let Some(staging_root) = super::super::mobile_install::staging_root() else {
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
        let mut last = std::time::Instant::now();
        let downloading = || {
            if receipt.is_some() && tx.is_closed() {
                return Err(UpdateError::Http {
                    reason: "Desktop update request expired".into(),
                });
            }
            if receipt.is_some() && last.elapsed() >= std::time::Duration::from_secs(30) {
                last = std::time::Instant::now();
                let _ = tx.try_send(InstallProgress::Downloading);
            }
            Ok(())
        };
        let staged =
            match download_with_progress(&cfg, &installable.info, &staging_root, downloading).await
            {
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
            let reason = match super::super::mobile_install::install(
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
                    let discard = |prepared: PreparedInstall| {
                        let stage_dir = prepared.stage_directory().to_path_buf();
                        drop(prepared);
                        let _ = std::fs::remove_dir_all(stage_dir);
                    };
                    // Closing detaches the channel. Keep the staged files out of the
                    // exit handler until the host has accepted the pending reply.
                    let remote = receipt.is_some();
                    if let Some(receipt) = receipt
                        && (tx.send(InstallProgress::Restarting).await.is_err()
                            || receipt.await.is_err())
                    {
                        discard(prepared);
                        return;
                    }
                    if let Ok(mut slot) = pending_install_slot().lock() {
                        *slot = Some(PendingInstall {
                            prepared,
                            _lease: lease,
                            _reservation: reservation,
                        });
                    } else {
                        discard(prepared);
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
                    if !remote {
                        let _ = tx.send(InstallProgress::Restarting).await;
                    }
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
