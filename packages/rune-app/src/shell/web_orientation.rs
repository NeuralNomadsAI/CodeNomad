use std::{cell::Cell, rc::Rc};
use wasm_bindgen::{JsCast, closure::Closure};

struct Listener {
    target: web_sys::EventTarget,
    event: &'static str,
    callback: Closure<dyn FnMut()>,
}

impl Listener {
    fn attach(
        target: &web_sys::EventTarget,
        event: &'static str,
        callback: Closure<dyn FnMut()>,
    ) -> Option<Self> {
        target
            .add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())
            .ok()?;
        Some(Self {
            target: target.clone(),
            event,
            callback,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback(
            self.event,
            self.callback.as_ref().unchecked_ref(),
        );
    }
}

pub(super) struct Watch {
    _listeners: Vec<Listener>,
    changed: Rc<Cell<bool>>,
}

impl Watch {
    pub(super) fn new(wake: rune::Waker) -> Option<Self> {
        let window = web_sys::window()?;
        let changed = Rc::new(Cell::new(false));
        let mut listeners = Vec::new();
        if let Some(target) = js_sys::Reflect::get(window.as_ref(), &"screen".into())
            .ok()
            .and_then(|screen| js_sys::Reflect::get(&screen, &"orientation".into()).ok())
            .and_then(|orientation| orientation.dyn_into::<web_sys::EventTarget>().ok())
        {
            let flag = changed.clone();
            let wake_orientation = wake.clone();
            let cb = Closure::new(move || {
                flag.set(true);
                wake_orientation();
            });
            if let Some(listener) = Listener::attach(&target, "change", cb) {
                listeners.push(listener);
            }
        }
        if let Some(vv) = js_sys::Reflect::get(window.as_ref(), &"visualViewport".into())
            .ok()
            .filter(|value| !value.is_undefined() && !value.is_null())
            .and_then(|value| value.dyn_into::<web_sys::EventTarget>().ok())
        {
            for event in ["resize", "scroll"] {
                let wake_viewport = wake.clone();
                let cb = Closure::new(move || wake_viewport());
                if let Some(listener) = Listener::attach(&vv, event, cb) {
                    listeners.push(listener);
                }
            }
        }
        (!listeners.is_empty()).then_some(Self {
            _listeners: listeners,
            changed,
        })
    }

    pub(super) fn take_changed(&self) -> bool {
        self.changed.replace(false)
    }
}
