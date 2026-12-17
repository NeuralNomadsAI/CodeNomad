use super::{LocalHost, workers};
use crate::backend::Backend;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn connect_attach_target(
    target: &codenomad_host_process::AttachTarget,
) -> std::io::Result<Backend> {
    if !target.is_valid() || !crate::host::loopback_url(&target.url) {
        return Err(std::io::Error::other("Invalid local attach target"));
    }
    let backend = if target.cookie_name.is_empty() && target.session_id.is_empty() {
        Backend::unauthenticated(&target.url)
    } else {
        Backend::connect_with_session_cookie(&target.url, &target.cookie_name, &target.session_id)
    }
    .map_err(|_| std::io::Error::other("Attached local connection failed"))?;
    Ok(backend)
}

pub(super) fn attach_target_for_backend(
    backend: &Backend,
    cookie_name: &str,
) -> Option<codenomad_host_process::AttachTarget> {
    if !crate::host::loopback_url(&backend.base) {
        return None;
    }
    let (cookie_name, session_id) = match backend.session_cookie(cookie_name) {
        Some(session_id) => (cookie_name.to_owned(), session_id),
        None => (String::new(), String::new()),
    };
    let target = codenomad_host_process::AttachTarget {
        url: backend.base.clone(),
        cookie_name,
        session_id,
    };
    target.is_valid().then_some(target)
}

pub(super) enum DesktopAcquisition<T> {
    Owned(T),
    Attached(codenomad_host_process::AttachTarget),
}

pub(super) fn acquire_or_attach_desktop<T>(
    wait_timeout: std::time::Duration,
    idle_timeout: std::time::Duration,
    poll_interval: std::time::Duration,
    stopping: &AtomicBool,
    mut try_launch: impl FnMut() -> std::io::Result<T>,
    mut query_attach: impl FnMut() -> codenomad_host_process::AttachProbe,
) -> std::io::Result<DesktopAcquisition<T>> {
    if stopping.load(Ordering::SeqCst) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "Backend startup cancelled",
        ));
    }
    let first_err = match try_launch() {
        Ok(owned) => return Ok(DesktopAcquisition::Owned(owned)),
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => err,
        Err(err) => return Err(err),
    };
    let wait_deadline = std::time::Instant::now() + wait_timeout;
    let idle_limit = idle_timeout.min(wait_timeout);
    let mut none_since: Option<std::time::Instant> = None;
    loop {
        if stopping.load(Ordering::SeqCst) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Backend startup cancelled",
            ));
        }
        match query_attach() {
            codenomad_host_process::AttachProbe::Ready(target) => {
                return Ok(DesktopAcquisition::Attached(target));
            }
            codenomad_host_process::AttachProbe::Wait => {
                none_since = None;
            }
            codenomad_host_process::AttachProbe::None => {
                match try_launch() {
                    Ok(owned) => return Ok(DesktopAcquisition::Owned(owned)),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(err) => return Err(err),
                }
                let now = std::time::Instant::now();
                let since = *none_since.get_or_insert(now);
                if now.duration_since(since) >= idle_limit {
                    return Err(first_err);
                }
            }
        }
        if std::time::Instant::now() >= wait_deadline {
            return Err(first_err);
        }
        std::thread::sleep(poll_interval);
    }
}

pub(super) fn attach_with_hold(
    attach_lock: Option<&std::path::Path>,
    attach_scope: Option<&str>,
    target: codenomad_host_process::AttachTarget,
    mut query_attach: impl FnMut(&str) -> codenomad_host_process::AttachProbe,
) -> std::io::Result<Option<(Backend, LocalHost)>> {
    let hold = match attach_lock {
        Some(path) => Some(crate::host::hold_attached(path)?),
        None => None,
    };
    let active_target = if let Some(scope) = attach_scope {
        match query_attach(scope) {
            codenomad_host_process::AttachProbe::Ready(latest) => latest,
            codenomad_host_process::AttachProbe::Wait
            | codenomad_host_process::AttachProbe::None => {
                drop(hold);
                return Ok(None);
            }
        }
    } else {
        target
    };
    let backend = connect_attach_target(&active_target)?;
    let shared_hold = hold.map(|h| {
        let slot = Arc::new(Mutex::new(Some(h)));
        workers().lock().unwrap().attach_holds.push(slot.clone());
        slot
    });
    Ok(Some((
        backend,
        LocalHost::attached_with_hold(attach_scope.map(str::to_owned), shared_hold),
    )))
}
