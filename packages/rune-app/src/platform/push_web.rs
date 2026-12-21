//! Browser Web Push (`PushManager` + `./push-sw.js`) and `#push=` / Service Worker deep-link bridge.
use codenomad_client::push::{PushSubscriptionInfo, valid_route_token};
use rune::Waker;
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Capability {
    Supported,
    IosHomeScreen,
    Unsupported,
}

#[wasm_bindgen(inline_js = r#"
const SW_URL = './push-sw.js'
const SW_SUFFIX = '/push-sw.js'
const ROUTE_RE = /^[A-Za-z0-9_-]{16,128}$/

function b64uToBytes(input) {
    const pad = '='.repeat((4 - (input.length % 4)) % 4)
    const b64 = (input + pad).replace(/-/g, '+').replace(/_/g, '/')
    const raw = atob(b64)
    const out = new Uint8Array(raw.length)
    for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i)
    return out
}

function bytesEqual(a, b) {
    if (!a || !b || a.length !== b.length) return false
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false
    return true
}

function isIosBrowser() {
    const ua = navigator.userAgent || ''
    return /iPhone|iPad|iPod/i.test(ua) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1)
}

function isStandalone() {
    return navigator.standalone === true
        || (typeof window.matchMedia === 'function' && window.matchMedia('(display-mode: standalone)').matches)
}

function registrationIsPushSw(reg) {
    if (!reg) return false
    const slots = [reg.active, reg.waiting, reg.installing].filter(Boolean)
    return slots.some(w => typeof w.scriptURL === 'string' && w.scriptURL.endsWith(SW_SUFFIX))
}

async function getPushRegistration() {
    if (!navigator.serviceWorker?.getRegistration) return null
    const reg = await navigator.serviceWorker.getRegistration('./')
    return registrationIsPushSw(reg) ? reg : null
}

function serializeSubscription(sub) {
    if (!sub || typeof sub.toJSON !== 'function') return null
    const json = sub.toJSON()
    if (!json || typeof json.endpoint !== 'string' || !json.keys?.p256dh || !json.keys?.auth) return null
    return JSON.stringify({
        endpoint: json.endpoint,
        expirationTime: typeof json.expirationTime === 'number' ? Math.floor(json.expirationTime) : undefined,
        keys: { p256dh: json.keys.p256dh, auth: json.keys.auth },
    })
}

export function webPushCapability() {
    if (!window.isSecureContext) return 'unsupported'
    if ('serviceWorker' in navigator && 'Notification' in window && 'PushManager' in window) {
        return 'supported'
    }
    if (isIosBrowser() && !isStandalone()) return 'ios_home_screen'
    return 'unsupported'
}

export async function webPushCurrentSubscription() {
    const reg = await getPushRegistration()
    if (!reg?.pushManager) return ''
    const sub = await reg.pushManager.getSubscription()
    return serializeSubscription(sub) ?? ''
}

export async function webPushSubscribe(vapidPublicKey) {
    if (!navigator.serviceWorker?.register) throw new Error('serviceWorker unavailable')
    let reg = await navigator.serviceWorker.register(SW_URL, { scope: './' })
    if (!reg.active) {
        reg = await navigator.serviceWorker.ready
    }
    if (!reg?.pushManager) throw new Error('PushManager unavailable')
    const keyBytes = b64uToBytes(vapidPublicKey)
    let sub = await reg.pushManager.getSubscription()
    if (sub) {
        const existingKey = sub.options?.applicationServerKey
            ? new Uint8Array(sub.options.applicationServerKey)
            : null
        if (!bytesEqual(existingKey, keyBytes)) {
            await sub.unsubscribe()
            sub = null
        }
    }
    if (!sub) {
        sub = await reg.pushManager.subscribe({
            userVisibleOnly: true,
            applicationServerKey: keyBytes,
        })
    }
    const serialized = serializeSubscription(sub)
    if (!serialized) throw new Error('invalid browser push subscription')
    return serialized
}

export async function webPushUnsubscribe() {
    const reg = await getPushRegistration()
    if (!reg?.pushManager) return ''
    const sub = await reg.pushManager.getSubscription()
    if (!sub) return ''
    const endpoint = typeof sub.endpoint === 'string' ? sub.endpoint : ''
    try { await sub.unsubscribe() } catch {}
    return endpoint
}

export function webPushTakeInitialRouteToken() {
    const hash = window.location?.hash || ''
    const match = /^#push=([A-Za-z0-9_-]{16,128})$/.exec(hash)
    if (!match) return ''
    const token = match[1]
    if (!ROUTE_RE.test(token)) return ''
    try {
        const clean = window.location.pathname + window.location.search
        window.history?.replaceState(null, '', clean || './')
    } catch {}
    return token
}
"#)]
extern "C" {
    #[wasm_bindgen(catch, js_name = webPushCapability)]
    fn js_capability() -> Result<String, JsValue>;
    #[wasm_bindgen(catch, js_name = webPushCurrentSubscription)]
    async fn js_current_subscription() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = webPushSubscribe)]
    async fn js_subscribe(vapid_public_key: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = webPushUnsubscribe)]
    async fn js_unsubscribe() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = webPushTakeInitialRouteToken)]
    fn js_take_initial_route_token() -> Result<String, JsValue>;
}

std::thread_local! {
    static ROUTE_QUEUE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static SUB_CHANGED: Cell<bool> = const { Cell::new(false) };
    static WAKER: RefCell<Option<Waker>> = const { RefCell::new(None) };
    static INITIALIZED: Cell<bool> = const { Cell::new(false) };
    static LISTENER: RefCell<Option<Closure<dyn FnMut(web_sys::MessageEvent)>>> = const { RefCell::new(None) };
}

pub(crate) fn capability() -> Capability {
    match js_capability().ok().as_deref() {
        Some("supported") => Capability::Supported,
        Some("ios_home_screen") => Capability::IosHomeScreen,
        _ => Capability::Unsupported,
    }
}

pub(crate) async fn current_subscription() -> Option<PushSubscriptionInfo> {
    let raw = js_current_subscription().await.ok()?.as_string()?;
    if raw.is_empty() {
        return None;
    }
    serde_json::from_str(&raw).ok()
}

pub(crate) async fn subscribe(vapid_public_key: &str) -> Result<PushSubscriptionInfo, ()> {
    let raw = js_subscribe(vapid_public_key)
        .await
        .ok()
        .and_then(|v| v.as_string())
        .ok_or(())?;
    serde_json::from_str(&raw).map_err(|_| ())
}

pub(crate) async fn unsubscribe() -> Option<String> {
    let endpoint = js_unsubscribe().await.ok()?.as_string()?;
    (!endpoint.is_empty()).then_some(endpoint)
}

pub(crate) fn install_listener(wake: &Waker) {
    WAKER.with(|slot| {
        *slot.borrow_mut() = Some(wake.clone());
    });
    let first = INITIALIZED.with(|flag| {
        if flag.get() {
            false
        } else {
            flag.set(true);
            true
        }
    });
    if !first {
        return;
    }
    if let Ok(initial) = js_take_initial_route_token()
        && valid_route_token(&initial)
    {
        ROUTE_QUEUE.with(|q| q.borrow_mut().push(initial));
    }
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(sw) = js_sys::Reflect::get(
        window.navigator().as_ref(),
        &JsValue::from_str("serviceWorker"),
    ) else {
        return;
    };
    let Ok(target) = sw.dyn_into::<web_sys::EventTarget>() else {
        return;
    };
    let handler = Closure::new(move |event: web_sys::MessageEvent| {
        let data = event.data();
        let kind = js_sys::Reflect::get(&data, &JsValue::from_str("type"))
            .ok()
            .and_then(|v| v.as_string());
        match kind.as_deref() {
            Some("codenomad.push.open") => {
                if let Some(token) = js_sys::Reflect::get(&data, &JsValue::from_str("routeToken"))
                    .ok()
                    .and_then(|v| v.as_string())
                    .filter(|t| valid_route_token(t))
                {
                    ROUTE_QUEUE.with(|q| q.borrow_mut().push(token));
                    WAKER.with(|w| {
                        if let Some(wake) = w.borrow().as_ref() {
                            wake();
                        }
                    });
                }
            }
            Some("codenomad.push.subscriptionChanged") => {
                SUB_CHANGED.with(|c| c.set(true));
                WAKER.with(|w| {
                    if let Some(wake) = w.borrow().as_ref() {
                        wake();
                    }
                });
            }
            _ => {}
        }
    });
    let _ = target.add_event_listener_with_callback("message", handler.as_ref().unchecked_ref());
    LISTENER.with(|slot| *slot.borrow_mut() = Some(handler));
}

pub(crate) fn take_route_token() -> Option<String> {
    ROUTE_QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        if q.is_empty() {
            None
        } else {
            Some(q.remove(0))
        }
    })
}

pub(crate) fn clear_route_queue() {
    ROUTE_QUEUE.with(|q| q.borrow_mut().clear());
}

pub(crate) fn take_subscription_changed() -> bool {
    SUB_CHANGED.with(|c| c.replace(false))
}

pub(crate) fn clear_subscription_changed() {
    SUB_CHANGED.with(|c| c.set(false));
}
