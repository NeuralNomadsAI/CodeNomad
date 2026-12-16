use super::{ICoreWebView2, ICoreWebView2_2, Interface, PCWSTR, PWSTR, Rc, RefCell, take_pwstr};
use serde_json::{Value, json};
use std::collections::VecDeque;
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Profile {
    pub(super) size: [u32; 2],
    pub(super) scale: f64,
}

#[derive(Default)]
pub(super) struct Mobile {
    desired: Option<Profile>,
    applied: Option<Profile>,
    busy: bool,
    closed: bool,
    failed: bool,
    needs_reload: bool,
    startup: Option<Box<dyn FnOnce(bool)>>,
}

type Commands = VecDeque<(&'static str, Value)>;

impl Mobile {
    pub(super) fn initialize(
        state: &Rc<RefCell<Self>>,
        view: &ICoreWebView2,
        size: [u32; 2],
        done: impl FnOnce(bool) + 'static,
    ) {
        state.borrow_mut().startup = Some(Box::new(done));
        Self::request(state, view, Some(Profile { size, scale: 1.0 }));
    }

    pub(super) fn request(
        state: &Rc<RefCell<Self>>,
        view: &ICoreWebView2,
        profile: Option<Profile>,
    ) -> bool {
        if state.borrow_mut().begin(profile) {
            Self::apply(state, view);
        }
        // The geometry cache can skip future calls only after the CDP sequence completes.
        let s = state.borrow();
        !s.closed && !s.busy && !s.failed && s.applied == profile
    }

    fn begin(&mut self, profile: Option<Profile>) -> bool {
        self.desired = profile;
        if self.closed || self.busy || (!self.failed && self.applied == profile) {
            return false;
        }
        self.busy = true;
        true
    }

    fn apply_latest(state: &Rc<RefCell<Self>>, view: &ICoreWebView2) {
        let desired = state.borrow().desired;
        Self::request(state, view, desired);
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
        self.startup = None;
    }

    fn apply(state: &Rc<RefCell<Self>>, view: &ICoreWebView2) {
        let (desired, reset, resize_only) = {
            let s = state.borrow();
            let resize_only = !s.failed
                && s.desired
                    .zip(s.applied)
                    .is_some_and(|(a, b)| a.size == b.size);
            (s.desired, s.failed, resize_only)
        };
        let mut commands = if reset || desired.is_none() {
            VecDeque::from([
                ("Emulation.clearDeviceMetricsOverride", json!({})),
                (
                    "Emulation.setTouchEmulationEnabled",
                    json!({ "enabled": false }),
                ),
                (
                    "Emulation.setEmitTouchEventsForMouse",
                    json!({ "enabled": false }),
                ),
                ("Emulation.setUserAgentOverride", json!({ "userAgent": "" })),
            ])
        } else {
            VecDeque::new()
        };
        if let Some(Profile {
            size: [width, height],
            scale,
        }) = desired
        {
            let landscape = width > height;
            let Ok(config) =
                serde_json::from_str::<Value>(include_str!("../../assets/browser-emulation.json"))
            else {
                Self::fail(state, view, desired);
                return;
            };
            commands.push_back(("Emulation.setDeviceMetricsOverride", json!({
                "width": width, "height": height, "deviceScaleFactor": config["deviceScaleFactor"],
                "scale": scale, "mobile": true, "screenWidth": width, "screenHeight": height,
                "screenOrientation": {
                    "type": if landscape { "landscapePrimary" } else { "portraitPrimary" },
                    "angle": if landscape { 90 } else { 0 }
                }
            })));
            if !resize_only {
                let Some(version) = version(view) else {
                    Self::fail(state, view, desired);
                    return;
                };
                let Some(user_agent) = config["userAgent"].as_str() else {
                    Self::fail(state, view, desired);
                    return;
                };
                commands.extend([
                    ("Emulation.setTouchEmulationEnabled", json!({ "enabled": true, "maxTouchPoints": 5 })),
                    ("Emulation.setEmitTouchEventsForMouse", json!({ "enabled": true, "configuration": "mobile" })),
                    ("Emulation.setUserAgentOverride", json!({
                        "userAgent": user_agent.replace("{version}", &version),
                        "platform": "Linux armv8l",
                        "userAgentMetadata": {
                            "brands": [{"brand": "Chromium", "version": version.split('.').next()}],
                            "fullVersion": version, "platform": "Android", "platformVersion": "11.0.0",
                            "architecture": "", "model": "", "mobile": true
                        }
                    })),
                ]);
            }
        }
        Self::send(state, view, desired, !resize_only, commands);
    }

    fn send(
        state: &Rc<RefCell<Self>>,
        view: &ICoreWebView2,
        profile: Option<Profile>,
        reload: bool,
        mut commands: Commands,
    ) {
        if state.borrow().closed {
            return;
        }
        let Some((method, params)) = commands.pop_front() else {
            let (startup, should_reload) = {
                let mut s = state.borrow_mut();
                s.applied = profile;
                s.busy = false;
                s.failed = false;
                s.needs_reload |= reload;
                let ready = s.desired == profile;
                (
                    if ready { s.startup.take() } else { None },
                    ready && std::mem::take(&mut s.needs_reload),
                )
            };
            if let Some(done) = startup {
                done(true);
            } else if should_reload {
                // This callback runs on the controller's STA and only touches its own view.
                let _ = unsafe { view.Reload() };
            }
            Self::apply_latest(state, view);
            return;
        };
        let method: Vec<_> = method.encode_utf16().chain([0]).collect();
        let params: Vec<_> = params.to_string().encode_utf16().chain([0]).collect();
        let next = state.clone();
        let target = view.clone();
        let handler =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, _| {
                if status.is_ok() {
                    Self::send(&next, &target, profile, reload, commands);
                } else {
                    Self::fail(&next, &target, profile);
                }
                Ok(())
            }));
        // The native runtime retains the callback and reads the strings on admission.
        if unsafe {
            view.CallDevToolsProtocolMethod(
                PCWSTR(method.as_ptr()),
                PCWSTR(params.as_ptr()),
                &handler,
            )
        }
        .is_err()
        {
            Self::fail(state, view, profile);
        }
    }

    fn fail(state: &Rc<RefCell<Self>>, view: &ICoreWebView2, profile: Option<Profile>) {
        let (startup, superseded) = {
            let mut s = state.borrow_mut();
            s.busy = false;
            s.failed = true;
            (s.startup.take(), s.desired != profile)
        };
        if let Some(done) = startup {
            done(false);
        } else if superseded {
            Self::apply_latest(state, view);
        }
    }
}

#[test]
fn failed_profile_can_be_requested_again_without_resizing() {
    let profile = Some(Profile {
        size: [390, 844],
        scale: 1.0,
    });
    let mut mobile = Mobile::default();
    assert!(mobile.begin(profile));
    assert!(!mobile.begin(profile));
    mobile.busy = false;
    mobile.failed = true;
    assert!(mobile.begin(profile));
    mobile.busy = false;
    mobile.failed = false;
    mobile.applied = profile;
    assert!(!mobile.begin(profile));
}

fn version(view: &ICoreWebView2) -> Option<String> {
    let view = view.cast::<ICoreWebView2_2>().ok()?;
    let mut value = PWSTR::null();
    // Both interfaces belong to this live preview's STA. `take_pwstr` owns the result.
    unsafe {
        view.Environment()
            .ok()?
            .BrowserVersionString(&mut value)
            .ok()?
    };
    let value = take_pwstr(value);
    let version = value.split_ascii_whitespace().next()?;
    version
        .bytes()
        .all(|c| c.is_ascii_digit() || c == b'.')
        .then(|| version.to_owned())
}
