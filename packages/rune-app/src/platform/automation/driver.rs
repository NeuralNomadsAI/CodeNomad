//! Live window driver and compositor integration for pointer, key, wheel, popup, and PNG
//! screenshot actions on a Rune desktop window.
use super::{
    AutomationBridge, MAIN_WINDOW_ID,
    dispatch::{AppHandleDispatcher, wait_channel},
    lock_recover, restart,
    snapshot::RefTarget,
};
use rune_theme_codenomad::{
    automation::{
        AutomationCompositor, LiveCommand, LiveJob, LiveOutcome, LivePointerAction, LiveTarget,
    },
    shell::WindowApp,
};
use std::{
    sync::{Arc, Weak, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

const LIVE_ACTION_TIMEOUT: Duration = Duration::from_millis(2_500);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);

/// Pointer/selection gesture routed to the live Rune desktop runtime.
#[derive(Clone, Debug)]
pub(crate) enum PointerAction {
    Click {
        target: RefTarget,
        right_button: bool,
    },
    Hover {
        target: RefTarget,
    },
    Drag {
        from: RefTarget,
        to: RefTarget,
    },
    #[allow(dead_code)] // Retained for custom test drivers inspecting select actions directly.
    Select {
        target: RefTarget,
        values: Vec<String>,
    },
}

/// Live window runtime driver supporting pointer/wheel/popup injection and offscreen PNG capture.
pub(crate) trait LiveDriver: Send + Sync {
    fn inject_keys(
        &self,
        _keys: &[rune::KeyEvent],
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        Ok(false)
    }

    fn inject_pointer(
        &self,
        action: &PointerAction,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String>;

    fn inject_wheel(
        &self,
        target: Option<&RefTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        let _ = (target, fallback_point, dx, dy, expires, cancelled);
        Ok(false)
    }

    fn resolve_popup(
        &self,
        wanted: &[String],
        dismiss_on_miss: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, String> {
        let _ = (wanted, dismiss_on_miss, expires, cancelled);
        Ok(None)
    }

    fn capture_png(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String>;
}

pub(super) struct UnattachedLiveDriver;

impl LiveDriver for UnattachedLiveDriver {
    fn inject_pointer(
        &self,
        _action: &PointerAction,
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String> {
        Err("CodeNomad Rune live window driver is not attached".to_owned())
    }

    fn capture_png(
        &self,
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        Err("CodeNomad Rune live window driver is not attached".to_owned())
    }
}

/// Hands jobs to the compositor on the live window's UI thread.
struct RuneLiveDriver {
    bridge: Weak<AutomationBridge>,
}

impl RuneLiveDriver {
    fn bridge(&self) -> Result<Arc<AutomationBridge>, String> {
        self.bridge
            .upgrade()
            .ok_or_else(|| "CodeNomad window is unavailable; inspect again".to_owned())
    }
}

pub(in crate::platform) fn to_live_target(target: &RefTarget) -> LiveTarget {
    let scoped_header = target
        .identity
        .starts_with(rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX);
    LiveTarget {
        ref_id: target.ref_id.clone(),
        role: target.role.clone(),
        key: if scoped_header {
            Some(target.identity.clone())
        } else {
            target.key.clone()
        },
        slot_name: (!scoped_header && (target.key.is_none() || target.key_ambiguous))
            .then(|| target.name.clone()),
        disabled: target.disabled,
        bounds: target.bounds,
        in_modal: target.in_modal,
    }
}

pub(in crate::platform) fn to_live_pointer(
    action: &PointerAction,
) -> Result<LivePointerAction, String> {
    match action {
        PointerAction::Click {
            target,
            right_button,
        } => Ok(LivePointerAction::Click {
            target: to_live_target(target),
            right_button: *right_button,
        }),
        PointerAction::Hover { target } => Ok(LivePointerAction::Hover {
            target: to_live_target(target),
        }),
        PointerAction::Drag { from, to } => Ok(LivePointerAction::Drag {
            from: to_live_target(from),
            to: to_live_target(to),
        }),
        PointerAction::Select { .. } => {
            Err("Select action is orchestrated by automation::actions".to_owned())
        }
    }
}

pub(in crate::platform) fn wait_live_reply<T>(
    rx: &mpsc::Receiver<Result<T, String>>,
    deadline: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
    timeout_message: &str,
) -> Result<T, String> {
    match wait_channel(rx, deadline, cancelled) {
        Some(result) => result,
        None if cancelled() || Instant::now() >= deadline => Err(timeout_message.to_owned()),
        None => Err("CodeNomad window closed before completing automation action".to_owned()),
    }
}

impl LiveDriver for RuneLiveDriver {
    fn inject_keys(
        &self,
        keys: &[rune::KeyEvent],
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        self.bridge()?
            .run_live_command(LiveCommand::Keys(keys.to_vec()), expires, cancelled)?;
        Ok(true)
    }

    fn inject_pointer(
        &self,
        action: &PointerAction,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String> {
        let bridge = self.bridge()?;
        let live_action = to_live_pointer(action)?;
        let _ = bridge.run_live_command(LiveCommand::Pointer(live_action), expires, cancelled)?;
        Ok(())
    }

    fn inject_wheel(
        &self,
        target: Option<&RefTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        let bridge = self.bridge()?;
        let _ = bridge.run_live_command(
            LiveCommand::Wheel {
                target: target.map(to_live_target),
                fallback_point,
                dx,
                dy,
            },
            expires,
            cancelled,
        )?;
        Ok(true)
    }

    fn resolve_popup(
        &self,
        wanted: &[String],
        dismiss_on_miss: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, String> {
        let bridge = self.bridge()?;
        match bridge.run_live_command(
            LiveCommand::ResolvePopup {
                wanted: wanted.to_vec(),
                dismiss_on_miss,
            },
            expires,
            cancelled,
        )? {
            LiveOutcome::PopupResolved(selected) => Ok(selected),
            LiveOutcome::Done => Ok(None),
        }
    }

    fn capture_png(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        let bridge = self.bridge()?;
        bridge.capture_live_screenshot(expires, cancelled)
    }
}

pub(super) fn attach_compositor<S: 'static>(
    app: WindowApp<S>,
    bridge: &Arc<AutomationBridge>,
) -> WindowApp<S> {
    let handle = app.handle();
    bridge.set_dispatcher(Arc::new(AppHandleDispatcher(handle.clone())));
    bridge.install_compositor_driver();
    let frame_bridge = bridge.clone();
    app.on_frame_drawn(move |rt| frame_bridge.on_frame_drawn(rt))
        .compositor(automation_compositor(bridge.clone(), move || {
            handle.update_if(|_, _| false);
        }))
}

pub(super) fn automation_compositor<S: 'static>(
    bridge: Arc<AutomationBridge>,
    wake: impl Fn() + 'static,
) -> AutomationCompositor<S> {
    let capture = bridge.clone();
    AutomationCompositor::new(
        bridge.live_channel.clone(),
        move || bridge.inspect_demand.load(Ordering::Acquire) > 0,
        move |rt| capture.on_frame_drawn(rt),
        wake,
    )
}

impl AutomationBridge {
    pub(crate) fn install_compositor_driver(self: &Arc<Self>) {
        let mut guard = lock_recover(&self.window);
        guard.live_driver = Arc::new(RuneLiveDriver {
            bridge: Arc::downgrade(self),
        });
        if self.window_id == MAIN_WINDOW_ID && guard.relaunch_scheduler.is_none() {
            guard.relaunch_scheduler = Some(restart::default_scheduler(Arc::clone(self)));
        }
    }

    pub(super) fn fail_pending_live_work(&self, message: &str) {
        self.live_channel.abort_all(message);
    }

    fn wake_compositor(&self) -> Result<(), String> {
        let dispatcher = self
            .dispatcher()
            .ok_or_else(|| "CodeNomad window is unavailable; inspect again".to_owned())?;
        if !dispatcher.read_layout(Box::new(|_| {})) {
            return Err("CodeNomad window is unavailable; inspect again".to_owned());
        }
        Ok(())
    }

    pub(in crate::platform) fn run_live_command(
        &self,
        command: LiveCommand,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<LiveOutcome, String> {
        if cancelled() || Instant::now() >= expires {
            return Err("Native request expired before execution".to_owned());
        }
        let _demand = self.hold_inspect_demand();
        let (tx, rx) = mpsc::sync_channel(1);
        let job = LiveJob::new(command, tx);
        let cancel = {
            let window = lock_recover(&self.window);
            if !window.available() {
                return Err("CodeNomad window is unavailable; inspect again".to_owned());
            }
            self.live_channel.install_job(job)?
        };
        if let Err(err) = self.wake_compositor() {
            self.live_channel.cancel_job(&cancel);
            return Err(err);
        }
        let deadline = expires.min(Instant::now() + LIVE_ACTION_TIMEOUT);
        let result = wait_live_reply(
            &rx,
            deadline,
            cancelled,
            "Timed out waiting for CodeNomad window to complete live pointer action",
        );
        if result.is_err() {
            self.live_channel.cancel_job(&cancel);
        }
        result
    }

    pub(in crate::platform) fn capture_live_screenshot(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        if cancelled() || Instant::now() >= expires {
            return Err("Native request expired before execution".to_owned());
        }
        // Screenshot capture reads GPU pixels via `AutomationCompositor` and never reads the
        // accessibility tree, so do not hold `inspect_demand` (avoids serializing a large tree
        // on the UI thread before the readback completes).
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let window = lock_recover(&self.window);
            if !window.available() {
                return Err("CodeNomad window is unavailable; inspect again".to_owned());
            }
            self.live_channel.install_screenshot(tx)?;
        }
        if let Err(err) = self.wake_compositor() {
            self.live_channel.clear_pending_screenshot();
            return Err(err);
        }
        let deadline = expires.min(Instant::now() + SCREENSHOT_TIMEOUT);
        let result = wait_live_reply(
            &rx,
            deadline,
            cancelled,
            "Timed out waiting for CodeNomad window to capture screenshot",
        );
        if result.is_err() {
            self.live_channel.clear_pending_screenshot();
        }
        result
    }
}
