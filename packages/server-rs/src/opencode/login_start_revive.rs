use super::{LoginOwner, LoginUnitRevival, OPENCODE_SPEC, host_owner};

static LOGIN_UNIT_REVIVE_CLAIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Revives the OpenCode login entry when systemd left it `failed` (a start-limit
/// lock-out), gated on the acquisition: only a standalone server, only a unit whose
/// `ExecStart` is the binary acquisition is about to run, only when the unit's
/// environment covers what the lazy spawn would set, at most once per process.
/// It declines (`Idle`) while a login-start route or the background refresh holds the
/// login-start lock, instead of racing a re-install. The revival is abandoned (`Idle`)
/// without starting anything when `still_current()` turns false. No-op (`Idle`) on
/// Windows/macOS and under test/bench isolation.
pub(crate) async fn revive_opencode_login(
    lifecycle: &crate::opencode::daemon::Lifecycle,
    environment: &[(String, String)],
    still_current: &(dyn Fn() -> bool + Send + Sync),
) -> LoginUnitRevival {
    revive_opencode_login_with(
        crate::config::desktop_daemon(),
        host_owner(OPENCODE_SPEC).as_ref(),
        std::path::Path::new(&lifecycle.binary),
        environment,
        &LOGIN_UNIT_REVIVE_CLAIM,
        still_current,
    )
    .await
}

/// Whether the daemon systemd would start receives every `(key, value)` the lazy spawn
/// would pass in `environment`: a variable the unit's `Environment=` lines pin must match
/// what acquisition would set (the pins override the login session), and every variable
/// the profile sets beyond the inherited session environment must be pinned in the unit
/// (the session delivers the inherited rest; the artifacts carry only `PATH` by design).
pub(super) fn unit_environment_covers(
    environment: &[(String, String)],
    inherited: &[(String, String)],
    pinned: &[(String, String)],
) -> bool {
    pinned.iter().all(|pair| environment.contains(pair))
        && environment.iter().all(|pair| inherited.contains(pair) || pinned.contains(pair))
}

/// The owner-injectable core of `revive_opencode_login`: a standalone server, an
/// owner, the inherited environment, the login-start lock (declined when held, never
/// awaited), the unit's pinned environment covering what acquisition would set, then
/// `owner.revive_failed`.
pub(super) async fn revive_opencode_login_with<O: LoginOwner>(
    desktop_daemon: bool,
    owner: Option<&O>,
    expected_binary: &std::path::Path,
    environment: &[(String, String)],
    claim: &std::sync::atomic::AtomicBool,
    still_current: &(dyn Fn() -> bool + Send + Sync),
) -> LoginUnitRevival {
    // Desktop-daemon servers migrate or remove this entry; they never revive it.
    if desktop_daemon {
        return LoginUnitRevival::Idle;
    }
    let Some(owner) = owner else { return LoginUnitRevival::Idle };
    let Ok(inherited) = crate::opencode::launch::daemon_environment_with_overrides(None) else {
        return LoginUnitRevival::Idle;
    };
    // A login-start toggle or the background refresh may be rewriting the entry under
    // the login-start lock: never race it, and never block acquisition behind it.
    let Ok(_serial) = super::SERIAL.clone().try_lock_owned() else {
        return LoginUnitRevival::Idle;
    };
    // `None`: the unit pins its environment in a form this build does not write.
    let Some(pinned) = owner.pinned_environment().await else { return LoginUnitRevival::Idle };
    if !unit_environment_covers(environment, &inherited, &pinned) {
        return LoginUnitRevival::Idle;
    }
    owner.revive_failed(expected_binary, claim, still_current).await.unwrap_or(LoginUnitRevival::Idle)
}
