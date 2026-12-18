//! Owned backend stdin control loop and managed-session renewal coordination.
use super::protocol;
use std::{
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub(super) struct PendingRenewal {
    pub(super) id: String,
    pub(super) reply: mpsc::SyncSender<Option<String>>,
}

pub(super) enum Control {
    Native {
        response: String,
        expires: Instant,
        deadline: u64,
    },
    RenewSession {
        id: String,
        command: String,
        deadline: Instant,
    },
    Wake,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RenewalWait {
    Token(String),
    Denied,
    Transient,
}

fn flush_close_reason<W: Write>(
    stdin: &mut W,
    pending_close_reason: &Mutex<Option<String>>,
) -> bool {
    let Some(command) = pending_close_reason
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    else {
        return true;
    };
    stdin
        .write_all(command.as_bytes())
        .and_then(|_| stdin.flush())
        .is_ok()
}

pub(super) fn write_control_loop<W: Write>(
    mut stdin: W,
    receiver: mpsc::Receiver<Control>,
    shutdown: Arc<AtomicBool>,
    authority: Arc<AtomicU64>,
    generation: u64,
    pending_renewal: Arc<Mutex<Option<PendingRenewal>>>,
    pending_close_reason: Arc<Mutex<Option<String>>>,
) {
    loop {
        if !flush_close_reason(&mut stdin, &pending_close_reason) {
            break;
        }
        if shutdown.load(Ordering::SeqCst) {
            if flush_close_reason(&mut stdin, &pending_close_reason) {
                let _ = stdin
                    .write_all(protocol::SHUTDOWN)
                    .and_then(|_| stdin.flush());
            }
            break;
        }
        let control = match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(control) => control,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        match control {
            Control::Wake => {}
            Control::Native {
                response,
                expires,
                deadline,
            } => {
                if authority.load(Ordering::SeqCst) == generation {
                    let response = protocol::fenced_response(response, expires, deadline);
                    if stdin
                        .write_all(response.as_bytes())
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            }
            Control::RenewSession {
                id,
                command,
                deadline,
            } => {
                let still_pending = authority.load(Ordering::SeqCst) == generation
                    && !shutdown.load(Ordering::SeqCst)
                    && Instant::now() < deadline
                    && pending_renewal
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|pending| pending.id == id);
                if still_pending
                    && stdin
                        .write_all(command.as_bytes())
                        .and_then(|_| stdin.flush())
                        .is_err()
                {
                    break;
                }
            }
        }
    }
}

pub(super) fn request_managed_session(
    pending_renewal: &Arc<Mutex<Option<PendingRenewal>>>,
    writer: &mpsc::SyncSender<Control>,
    stdout_closed: &AtomicBool,
    cancel: &AtomicBool,
    current: impl Fn() -> bool,
    id: String,
    deadline: Instant,
) -> RenewalWait {
    let (reply, receiver) = mpsc::sync_channel(1);
    {
        let mut pending = pending_renewal.lock().unwrap();
        if pending.is_some()
            || stdout_closed.load(Ordering::SeqCst)
            || cancel.load(Ordering::SeqCst)
            || !current()
        {
            return RenewalWait::Denied;
        }
        *pending = Some(PendingRenewal {
            id: id.clone(),
            reply,
        });
    }
    let command = protocol::renew_command(&id);
    if writer
        .try_send(Control::RenewSession {
            id,
            command,
            deadline,
        })
        .is_err()
    {
        pending_renewal.lock().unwrap().take();
        return RenewalWait::Transient;
    }
    let outcome = loop {
        if cancel.load(Ordering::SeqCst) || !current() {
            break RenewalWait::Denied;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break if stdout_closed.load(Ordering::SeqCst) {
                RenewalWait::Denied
            } else {
                RenewalWait::Transient
            };
        }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(Some(token)) => break RenewalWait::Token(token),
            Ok(None) => break RenewalWait::Denied,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if stdout_closed.load(Ordering::SeqCst) {
                    break RenewalWait::Denied;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break RenewalWait::Denied,
        }
    };
    pending_renewal.lock().unwrap().take();
    outcome
}
