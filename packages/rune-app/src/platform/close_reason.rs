//! Records why the main Rune window closed so unexplained exits leave a persisted diagnostic line.
use std::sync::Mutex;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseCause {
    CloseRequested { focused: bool },
    Updater,
    DataProfileRelaunch,
    AutomationRestart,
    ProfileQuit,
    FileQuit,
    QuitCompletely,
    MenuClose,
    AcceleratorClose,
    SessionEnd,
    OsQuit,
    Unknown,
}

impl CloseCause {
    pub(crate) fn detail(self) -> String {
        match self {
            Self::CloseRequested { focused } => {
                format!("cause=close_requested focused={focused}")
            }
            Self::Updater => "cause=updater".to_owned(),
            Self::DataProfileRelaunch => "cause=data_profile_relaunch".to_owned(),
            Self::AutomationRestart => "cause=automation_restart".to_owned(),
            Self::ProfileQuit => "cause=profile_quit".to_owned(),
            Self::FileQuit => "cause=file_quit".to_owned(),
            Self::QuitCompletely => "cause=quit_completely".to_owned(),
            Self::MenuClose => "cause=menu_close".to_owned(),
            Self::AcceleratorClose => "cause=accelerator_close".to_owned(),
            Self::SessionEnd => "cause=session_end".to_owned(),
            Self::OsQuit => "cause=os_quit".to_owned(),
            Self::Unknown => "cause=unknown".to_owned(),
        }
    }
}

#[derive(Default)]
struct Tracker {
    focused: bool,
    pending: Option<CloseCause>,
    logged: bool,
}

impl Tracker {
    fn record_focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn is_focused(&self) -> bool {
        self.focused
    }

    fn arm(&mut self, cause: CloseCause) {
        self.pending = Some(cause);
    }

    fn clear(&mut self) {
        self.pending = None;
    }

    fn take_close_line(
        &mut self,
        quit_reason: Option<rune::QuitReason>,
        quitting: bool,
    ) -> Option<String> {
        if self.logged {
            return None;
        }
        self.logged = true;
        let pending = self.pending.take();
        let cause = if quit_reason == Some(rune::QuitReason::SessionEnd) {
            CloseCause::SessionEnd
        } else if let Some(cause) = pending {
            cause
        } else if quitting || quit_reason == Some(rune::QuitReason::User) {
            CloseCause::OsQuit
        } else {
            CloseCause::Unknown
        };
        Some(cause.detail())
    }
}

static TRACKER: Mutex<Tracker> = Mutex::new(Tracker {
    focused: false,
    pending: None,
    logged: false,
});

fn lock_tracker() -> std::sync::MutexGuard<'static, Tracker> {
    TRACKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn record_focus(focused: bool) {
    lock_tracker().record_focus(focused);
}

pub(crate) fn is_focused() -> bool {
    lock_tracker().is_focused()
}

pub(crate) fn arm(cause: CloseCause) {
    lock_tracker().arm(cause);
}

#[allow(dead_code)]
pub(crate) fn clear() {
    lock_tracker().clear();
}

pub(crate) fn log_close() {
    let Some(detail) = lock_tracker().take_close_line(rune::quit_reason(), rune::quitting()) else {
        return;
    };
    eprintln!("[rune] Main window closed: {detail}");
    super::boot::record_close_reason(&detail);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_each_close_cause_once_and_records_wm_close_focus() {
        let mut tracker = Tracker::default();
        tracker.record_focus(true);
        assert!(tracker.is_focused());
        tracker.arm(CloseCause::CloseRequested {
            focused: tracker.is_focused(),
        });
        assert_eq!(
            tracker.take_close_line(None, false).as_deref(),
            Some("cause=close_requested focused=true")
        );
        // Second invocation (on_quit following on_close) must not emit a duplicate line.
        assert_eq!(
            tracker.take_close_line(Some(rune::QuitReason::User), true),
            None
        );

        let mut unfocused = Tracker::default();
        unfocused.record_focus(false);
        unfocused.arm(CloseCause::CloseRequested {
            focused: unfocused.is_focused(),
        });
        assert_eq!(
            unfocused.take_close_line(None, false).as_deref(),
            Some("cause=close_requested focused=false")
        );
    }

    #[test]
    fn programmatic_causes_and_clear_on_cancel_behave_accurately() {
        for (cause, expected) in [
            (CloseCause::Updater, "cause=updater"),
            (
                CloseCause::DataProfileRelaunch,
                "cause=data_profile_relaunch",
            ),
            (CloseCause::AutomationRestart, "cause=automation_restart"),
            (CloseCause::ProfileQuit, "cause=profile_quit"),
            (CloseCause::FileQuit, "cause=file_quit"),
            (CloseCause::MenuClose, "cause=menu_close"),
            (CloseCause::AcceleratorClose, "cause=accelerator_close"),
        ] {
            let mut tracker = Tracker::default();
            tracker.arm(cause);
            assert_eq!(
                tracker
                    .take_close_line(Some(rune::QuitReason::User), true)
                    .as_deref(),
                Some(expected)
            );
        }

        // Clearing a deferred close (e.g. cancelled in Preferences) leaves no stale reason.
        let mut cancelled = Tracker::default();
        cancelled.arm(CloseCause::Updater);
        cancelled.clear();
        assert_eq!(
            cancelled.take_close_line(None, false).as_deref(),
            Some("cause=unknown")
        );
    }

    #[test]
    fn session_end_outranks_pending_cause_and_untagged_quit_reports_os_quit() {
        let mut ending = Tracker::default();
        ending.arm(CloseCause::CloseRequested { focused: true });
        assert_eq!(
            ending
                .take_close_line(Some(rune::QuitReason::SessionEnd), true)
                .as_deref(),
            Some("cause=session_end")
        );

        let mut os_quit = Tracker::default();
        assert_eq!(
            os_quit
                .take_close_line(Some(rune::QuitReason::User), true)
                .as_deref(),
            Some("cause=os_quit")
        );
    }
}
