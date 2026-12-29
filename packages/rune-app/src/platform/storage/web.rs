use super::web_departure::Departure;
use super::{
    ClearOutcome, FILE_DRAFT_BYTES, MAX_BYTES, OUTLINE_BYTES, PREVIEW_HISTORY_BYTES, RestoreMode,
    Result, WebDepartStorage,
};
use crate::backend::Backend;
use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

mod draft_blobs;

// A document keeps its publisher through reconnects. A duplicated tab gets a new
// one even when the browser copies sessionStorage from the opener.
static PUBLISHER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub(crate) fn tab_publisher(client_id: &str) -> &'static str {
    PUBLISHER.get_or_init(|| client_id.to_owned())
}

// The browser releases a document's lock even when the OS kills the page
// without pagehide. Safari and an installed app can share a pairing but have
// separate lock managers, so identify the origin's storage partition as well.
#[wasm_bindgen(inline_js = r#"
let ready
export async function registerPage(id) {
    if (!navigator.locks) return false
    const key = 'codenomad.tabs.partition'
    ready ??= navigator.locks.request(key, () => {
        const partition = localStorage.getItem(key)
        if (partition && /^rune-[a-f0-9]{32}$/.test(partition)) return partition
        localStorage.setItem(key, id)
        return id
    }).then(partition => new Promise((resolve, reject) => {
        navigator.locks.request('codenomad.tabs.' + id, () => {
            resolve(partition)
            return new Promise(() => {})
        }).catch(reject)
    }))
    return ready
}
export async function livePages() {
    const prefix = 'codenomad.tabs.'
    const {held} = await navigator.locks.query()
    return held.filter(lock => lock.name.startsWith(prefix)).map(lock => lock.name.slice(prefix.length))
}
"#)]
extern "C" {
    #[wasm_bindgen(catch, js_name = registerPage)]
    pub(crate) async fn register_page(id: &str) -> std::result::Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_name = livePages)]
    pub(crate) async fn live_pages() -> std::result::Result<JsValue, JsValue>;
}

#[derive(Clone)]
pub struct Store {
    storage: web_sys::Storage,
    staged: std::rc::Rc<BrowserStage>,
    _listener: std::rc::Rc<BrowserListener>,
    mission_seen_retry: std::rc::Rc<std::cell::RefCell<crate::mission_seen::PendingSeen>>,
}
struct SessionStorage<'a>(&'a web_sys::Storage);
impl WebDepartStorage for SessionStorage<'_> {
    fn set_item(&mut self, key: &str, value: &str) -> std::result::Result<(), ()> {
        if let Err(error) = self.0.set_item(key, value) {
            // Give drafts and startup state priority over reading positions.
            let quota = js_sys::Reflect::get(&error, &"name".into())
                .is_ok_and(|name| name == "QuotaExceededError");
            let places = Store::READING_PLACES;
            if !quota || self.0.get_item(places).map_err(|_| ())?.is_none() {
                return Err(());
            }
            self.remove_item(places)?;
            self.0.set_item(key, value).map_err(|_| ())?;
        }
        Ok(())
    }
    fn remove_item(&mut self, key: &str) -> std::result::Result<(), ()> {
        self.0.remove_item(key).map_err(|_| ())
    }
}

struct BrowserStage {
    window: web_sys::Window,
    storage: web_sys::Storage,
    payload: std::cell::RefCell<(Vec<u8>, Vec<(Backend, String)>)>,
    pending_file_drafts: std::cell::RefCell<Option<Vec<u8>>>,
    restore: std::cell::Cell<RestoreMode>,
    snapshot_suppressed: std::cell::Cell<bool>,
    retain_records: std::cell::Cell<bool>,
    frozen: std::cell::Cell<bool>,
    generation: std::cell::Cell<u64>,
    staged_seq: std::cell::Cell<u64>,
    blob_failed: std::cell::Cell<bool>,
    departing: std::cell::Cell<bool>,
    openings: std::cell::RefCell<Option<crate::platform::opening::Openings>>,
}
impl BrowserStage {
    fn admit(&self) -> Option<u64> {
        (!self.frozen.get() && self.restore.get() == RestoreMode::Enabled)
            .then(|| self.generation.get())
    }
    fn allows(&self, generation: u64) -> bool {
        !self.frozen.get()
            && self.restore.get() == RestoreMode::Enabled
            && self.generation.get() == generation
    }
    fn bump_generation(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }
    fn bump_stage_seq(&self) {
        self.staged_seq.set(self.staged_seq.get().wrapping_add(1));
    }
    fn depart(&self) {
        if self.departing.replace(true) {
            return;
        }
        if let Some(page) = PUBLISHER.get() {
            send_keepalive(
                &self.window,
                Departure {
                    method: "PATCH".into(),
                    url: "/api/storage/state/ui".into(),
                    headers: vec![("content-type", "application/json".into())],
                    body: Some(
                        serde_json::json!({
                            "deviceTabs":{"mobile":{"windows":{(page):{"closed":true,"open":[]}}}}
                        })
                        .to_string(),
                    ),
                },
            );
        }
        let pending = self.pending_file_drafts.try_borrow();
        let current = self.payload.try_borrow();
        let mut storage = SessionStorage(&self.storage);
        let release_records = super::depart_web_state(
            &mut storage,
            super::WebDepartInput {
                frozen: self.frozen.get(),
                retain_records: self.retain_records.get(),
                restore: self.restore.get(),
                snapshot_suppressed: self.snapshot_suppressed.get(),
                snapshot: current.as_ref().ok().map(|current| current.0.as_slice()),
                pending_file_drafts: pending.as_ref().ok().map(|pending| pending.as_deref()),
                max_file_draft_bytes: FILE_DRAFT_BYTES,
                keys: super::WebDepartKeys {
                    state: Store::KEY,
                    file_drafts: Store::FILE_DRAFTS,
                    released: Store::RELEASED,
                },
            },
        );
        if let Ok(openings) = self.openings.try_borrow() {
            if let Some(openings) = openings.as_ref() {
                cancel_openings(openings);
            }
        }
        if !release_records {
            return;
        }
        let Ok(current) = current else {
            return;
        };
        for (backend, id) in &current.1 {
            if let Some(release) = Departure::release(backend, id) {
                send_keepalive(&self.window, release);
            }
        }
    }
}
struct BrowserListener {
    window: web_sys::Window,
    callback: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::PageTransitionEvent)>,
    staged: std::rc::Rc<BrowserStage>,
}
impl Drop for BrowserListener {
    fn drop(&mut self) {
        use wasm_bindgen::JsCast;
        // Winit unload can drop the last Store before its pagehide callback runs.
        self.staged.depart();
        let _ = self.window.remove_event_listener_with_callback(
            "pagehide",
            self.callback.as_ref().unchecked_ref(),
        );
    }
}
impl Store {
    pub(crate) fn mission_task_seen(&self) -> crate::mission_seen::SeenProjects {
        use crate::mission_seen::{STORE_BYTES, decode_projects};
        web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .and_then(|storage| storage.get_item(Self::MISSION_TASK_SEEN).ok().flatten())
            .filter(|value| value.len() <= STORE_BYTES)
            .map_or_else(Default::default, |value| decode_projects(value.as_bytes()))
    }

    pub(crate) fn save_mission_task_seen(
        &self,
        write: crate::mission_seen::SeenWrite,
    ) -> impl Future<Output = Result<()>> + use<> {
        use crate::mission_seen::{STORE_BYTES, decode_projects, encode_projects};
        let store = self.clone();
        async move {
            let mut retry = store.mission_seen_retry.borrow_mut();
            let outcome = (|| {
                let storage = web_sys::window()
                    .and_then(|window| window.local_storage().ok().flatten())
                    .ok_or("state store unavailable")?;
                let raw = storage
                    .get_item(Self::MISSION_TASK_SEEN)
                    .map_err(|_| "Mission task seen store unavailable")?;
                if raw.as_ref().is_some_and(|value| value.len() > STORE_BYTES) {
                    return Err("Mission task seen store is too large".into());
                }
                let mut projects =
                    raw.map_or_else(Default::default, |value| decode_projects(value.as_bytes()));
                retry.apply(&mut projects);
                write.apply(&mut projects);
                let bytes = encode_projects(&projects);
                storage
                    .set_item(Self::MISSION_TASK_SEEN, std::str::from_utf8(&bytes)?)
                    .map_err(|_| "Mission task seen store unavailable".into())
            })();
            if outcome.is_err() {
                retry.retain(write);
            } else {
                *retry = Default::default();
            }
            outcome
        }
    }

    const MISSION_TASK_SEEN: &'static str = "codenomad.rune.mission-task-seen.v1";
    const KEY: &'static str = "codenomad.rune.alpha.client-state.v1";
    const FILE_DRAFTS: &'static str = "codenomad.rune.alpha.workspace-file-drafts.v1";
    const OUTLINES: &'static str = "codenomad.rune.alpha.outlines.v1";
    const READING_PLACES: &'static str = "codenomad.rune.reading-places.v1";
    const PREVIEW_HISTORY: &'static str = "codenomad.previewHistory.v1";
    const RELEASED: &'static str = "codenomad.rune.alpha.records-released";
    const RESTORE_DISABLED: &'static str = "codenomad.rune.alpha.restore-disabled";
    pub async fn open() -> Result<Self> {
        use wasm_bindgen::JsCast;
        let window = web_sys::window().ok_or("state store unavailable")?;
        let storage = window
            .session_storage()
            .map_err(|_| "state store unavailable")?
            .ok_or("state store unavailable")?;
        let restore = match storage.get_item(Self::RESTORE_DISABLED) {
            Ok(None) => RestoreMode::Enabled,
            Ok(Some(v)) if v == "true" => RestoreMode::Disabled,
            Ok(Some(_)) | Err(_) => RestoreMode::Unknown,
        };
        let staged = std::rc::Rc::new(BrowserStage {
            window: window.clone(),
            storage: storage.clone(),
            payload: Default::default(),
            pending_file_drafts: Default::default(),
            restore: std::cell::Cell::new(restore),
            snapshot_suppressed: std::cell::Cell::new(false),
            retain_records: Default::default(),
            frozen: std::cell::Cell::new(false),
            generation: std::cell::Cell::new(0),
            staged_seq: std::cell::Cell::new(0),
            blob_failed: Default::default(),
            departing: Default::default(),
            openings: Default::default(),
        });
        let copy = staged.clone();
        let callback =
            wasm_bindgen::closure::Closure::new(move |event: web_sys::PageTransitionEvent| {
                if event.persisted() {
                    return;
                }
                copy.depart();
            });
        window
            .add_event_listener_with_callback("pagehide", callback.as_ref().unchecked_ref())
            .map_err(|_| "state lifecycle unavailable")?;
        Ok(Self {
            storage,
            staged: staged.clone(),
            mission_seen_retry: Default::default(),
            _listener: std::rc::Rc::new(BrowserListener {
                window,
                callback,
                staged,
            }),
        })
    }
    pub async fn load(&self) -> Result<Option<Vec<u8>>> {
        let raw = self
            .storage
            .get_item(Self::KEY)
            .map_err(|_| "state read failed")?;
        if raw.as_ref().is_some_and(|v| v.len() > MAX_BYTES) {
            return Err("state too large".into());
        }
        Ok(raw.map(String::into_bytes))
    }
    pub async fn restore_enabled(&self) -> Result<bool> {
        let disabled = match self.storage.get_item(Self::RESTORE_DISABLED) {
            Ok(value) => value,
            Err(_) => {
                self.staged.restore.set(RestoreMode::Unknown);
                return Err("state read failed".into());
            }
        };
        let (mode, enabled) = match disabled.as_deref() {
            None => (RestoreMode::Enabled, true),
            Some("true") => (RestoreMode::Disabled, false),
            Some(_) => {
                self.staged.restore.set(RestoreMode::Unknown);
                return Err("invalid restore preference".into());
            }
        };
        self.staged.restore.set(mode);
        Ok(enabled)
    }
    pub fn begin_startup_mutation(&self) {
        self.staged.frozen.set(true);
        self.staged.bump_generation();
        self.staged.bump_stage_seq();
        self.staged.payload.borrow_mut().0.clear();
        self.staged.pending_file_drafts.borrow_mut().take();
    }
    pub fn stage_pending_file_drafts(&self, bytes: Option<Vec<u8>>) {
        *self.staged.pending_file_drafts.borrow_mut() = bytes;
    }
    fn restore_keys() -> super::WebRestoreKeys<'static> {
        super::WebRestoreKeys {
            state: Self::KEY,
            released: Self::RELEASED,
            file_drafts: Self::FILE_DRAFTS,
            outlines: Self::OUTLINES,
            reading_places: Self::READING_PLACES,
            preview_history: Self::PREVIEW_HISTORY,
            restore_disabled: Self::RESTORE_DISABLED,
        }
    }
    pub async fn set_restore_enabled(&self, enabled: bool) -> Result<bool> {
        self.staged.frozen.set(true);
        self.staged.bump_generation();
        let mut storage = SessionStorage(&self.storage);
        let mut restore = self.staged.restore.get();
        let mut suppressed = self.staged.snapshot_suppressed.get();
        let mut payload = self.staged.payload.borrow_mut();
        let mut pending = self.staged.pending_file_drafts.borrow_mut();
        let result = super::set_web_restore_enabled(
            &mut storage,
            Self::restore_keys(),
            enabled,
            super::WebRestoreState {
                restore: &mut restore,
                snapshot_suppressed: &mut suppressed,
                staged_snapshot: &mut payload.0,
                pending_file_drafts: &mut pending,
            },
        );
        let purged = !enabled || self.staged.restore.get() == RestoreMode::Disabled;
        self.staged.restore.set(restore);
        self.staged.snapshot_suppressed.set(suppressed);
        if result.is_ok() {
            self.staged.bump_generation();
            if purged {
                self.forget_draft_blobs();
            }
        }
        self.staged.frozen.set(false);
        result
    }
    pub async fn clear_startup_state(&self) -> Result<ClearOutcome> {
        self.staged.frozen.set(true);
        self.staged.bump_generation();
        self.staged.bump_stage_seq();
        self.staged.payload.borrow_mut().0.clear();
        let outcome = self.remove_startup_keys();
        if outcome.state_ok {
            self.staged.snapshot_suppressed.set(true);
            self.forget_draft_blobs();
        }
        self.staged.frozen.set(false);
        Ok(outcome)
    }
    fn remove_startup_keys(&self) -> ClearOutcome {
        super::remove_web_startup_keys(&mut SessionStorage(&self.storage), Self::restore_keys())
    }
    pub async fn load_file_drafts(&self) -> Result<Option<Vec<u8>>> {
        let raw = self
            .storage
            .get_item(Self::FILE_DRAFTS)
            .map_err(|_| "file draft read failed")?;
        if raw
            .as_ref()
            .is_some_and(|text| text.len() > FILE_DRAFT_BYTES)
        {
            return Err("file draft store too large".into());
        }
        Ok(raw.map(String::into_bytes))
    }
    pub fn save_file_drafts(&self, bytes: &[u8]) -> Result<()> {
        if self.staged.admit().is_none() || self.staged.departing.get() {
            return Err("file draft store unavailable".into());
        }
        if bytes.len() > FILE_DRAFT_BYTES {
            return Err("file draft store too large".into());
        }
        SessionStorage(&self.storage)
            .set_item(Self::FILE_DRAFTS, std::str::from_utf8(bytes)?)
            .map_err(|_| "file draft write failed")?;
        self.staged.pending_file_drafts.borrow_mut().take();
        Ok(())
    }
    pub(crate) fn reading_places(&self) -> Option<String> {
        self.storage.get_item(Self::READING_PLACES).ok().flatten()
    }

    pub(crate) fn save_reading_places(&self, bytes: &[u8]) {
        if self.staged.admit().is_none() || self.staged.departing.get() {
            return;
        }
        let places = std::str::from_utf8(bytes).ok().filter(|v| *v != "[]");
        if self.reading_places().as_deref() == places {
            return;
        }
        if places.is_none_or(|v| self.storage.set_item(Self::READING_PLACES, v).is_err()) {
            let _ = self.storage.remove_item(Self::READING_PLACES);
        }
    }

    pub async fn load_outlines(&self) -> Result<Option<Vec<u8>>> {
        let raw = self
            .storage
            .get_item(Self::OUTLINES)
            .map_err(|_| "outline read failed")?;
        Ok(raw
            .filter(|text| text.len() <= OUTLINE_BYTES)
            .map(String::into_bytes))
    }
    pub async fn load_preview_history_with<T>(
        &self,
        decode: impl FnOnce(&[u8]) -> T,
    ) -> Result<Option<T>> {
        let raw = self
            .storage
            .get_item(Self::PREVIEW_HISTORY)
            .map_err(|_| "preview history read failed")?;
        Ok(raw
            .filter(|text| text.len() <= PREVIEW_HISTORY_BYTES)
            .map(|text| decode(text.as_bytes())))
    }
    pub fn start_save_preview_history_with(
        &self,
        encode: impl FnOnce() -> Vec<u8> + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + 'static {
        let generation = self.staged.admit();
        let storage = self.storage.clone();
        let staged = self.staged.clone();
        async move {
            let Some(generation) = generation else {
                return Ok(false);
            };
            if !staged.allows(generation) {
                return Ok(false);
            }
            let bytes = encode();
            if bytes.len() > PREVIEW_HISTORY_BYTES || staged.departing.get() {
                return Err("preview history store unavailable".into());
            }
            storage
                .set_item(Self::PREVIEW_HISTORY, std::str::from_utf8(&bytes)?)
                .map(|()| true)
                .map_err(|_| "preview history write failed".into())
        }
    }
    pub fn save_preview_history_exit(&self, bytes: Vec<u8>) -> Result<()> {
        if self.staged.admit().is_none() || self.staged.departing.get() {
            return Err("preview history store unavailable".into());
        }
        if bytes.len() > PREVIEW_HISTORY_BYTES {
            return Err("preview history too large".into());
        }
        self.storage
            .set_item(Self::PREVIEW_HISTORY, std::str::from_utf8(&bytes)?)
            .map_err(|_| "preview history write failed".into())
    }
    #[cfg(test)]
    pub fn start_save_outlines(
        &self,
        bytes: Vec<u8>,
    ) -> impl std::future::Future<Output = Result<()>> + 'static {
        let write = self.start_save_outlines_with(move || bytes);
        async move { write.await.map(|_| ()) }
    }
    // Returns false when the startup-state gate skips the write.
    pub fn start_save_outlines_with(
        &self,
        encode: impl FnOnce() -> Vec<u8> + 'static,
    ) -> impl std::future::Future<Output = Result<bool>> + 'static {
        let generation = self.staged.admit();
        let storage = self.storage.clone();
        let staged = self.staged.clone();
        async move {
            let Some(generation) = generation else {
                return Ok(false);
            };
            if !staged.allows(generation) {
                return Ok(false);
            }
            let bytes = encode();
            if bytes.len() > OUTLINE_BYTES || staged.departing.get() {
                return Err("outline store unavailable".into());
            }
            storage
                .set_item(Self::OUTLINES, std::str::from_utf8(&bytes)?)
                .map(|()| true)
                .map_err(|_| "outline write failed".into())
        }
    }
    #[cfg(test)]
    pub async fn save_outlines(&self, bytes: Vec<u8>) -> Result<()> {
        self.start_save_outlines(bytes).await
    }
    pub(crate) fn stage_seq(&self) -> u64 {
        self.staged.staged_seq.get()
    }
    fn save_now(&self, bytes: &[u8]) -> Result<()> {
        if self.staged.admit().is_none() {
            return Err("snapshot not saved".into());
        }
        if self.staged.departing.get() {
            return Err("window departing".into());
        }
        let mut storage = SessionStorage(&self.storage);
        super::write_web_snapshot(&mut storage, Self::KEY, Self::RELEASED, bytes)
    }
    pub fn renew_departures(&self, renew: impl Fn(&mut Backend)) {
        for (backend, _) in &mut self.staged.payload.borrow_mut().1 {
            renew(backend);
        }
    }

    pub fn retain_records(&self, retain: bool) {
        self.staged.retain_records.set(retain);
    }
    pub fn stage(&self, bytes: &[u8], records: &[(Backend, String)]) {
        let mut payload = self.staged.payload.borrow_mut();
        payload.1 = records.to_vec();
        if bytes.is_empty() {
            if !payload.0.is_empty() {
                payload.0.clear();
                self.staged.bump_stage_seq();
            }
        } else if !self.staged.frozen.get() && self.staged.restore.get() == RestoreMode::Enabled {
            if payload.0.as_slice() != bytes {
                payload.0 = bytes.to_vec();
                self.staged.bump_stage_seq();
            }
            self.staged.snapshot_suppressed.set(false);
        }
    }
    pub fn watch_openings(&self, openings: crate::platform::opening::Openings) {
        *self.staged.openings.borrow_mut() = Some(openings);
    }
    pub fn depart(&self) {
        self.staged.depart();
    }
    pub fn save_exit(&self, bytes: Vec<u8>) -> Result<()> {
        if self.staged.admit().is_none() {
            return Err("snapshot not saved".into());
        }
        if self.staged.departing.get() {
            return Err("window departing".into());
        }
        let mut storage = SessionStorage(&self.storage);
        let mut payload = self.staged.payload.borrow_mut();
        let mut suppressed = self.staged.snapshot_suppressed.get();
        let result = super::save_web_exit_state(
            &mut storage,
            Self::KEY,
            Self::RELEASED,
            bytes,
            &mut payload.0,
            &mut suppressed,
        );
        self.staged.snapshot_suppressed.set(suppressed);
        if result.is_ok() {
            self.staged.bump_stage_seq();
        }
        result
    }
    pub fn retain_on_exit(&self) {
        self.staged.retain_records.set(true);
        // A failed final capture must not let Drop republish an older snapshot.
        let mut payload = self.staged.payload.borrow_mut();
        if !payload.0.is_empty() {
            payload.0.clear();
            self.staged.bump_stage_seq();
        }
    }
}

pub fn cancel_openings(openings: &crate::platform::opening::Openings) {
    let Some(window) = web_sys::window() else {
        return;
    };
    for claim in openings.departure() {
        if let Some(cancel) = Departure::cancel(&claim.backend, &claim.request) {
            send_keepalive(&window, cancel);
        }
    }
}

fn send_keepalive(window: &web_sys::Window, departure: Departure) {
    let Ok(headers) = web_sys::Headers::new() else {
        return;
    };
    for (name, value) in departure.headers {
        if headers.set(name, &value).is_err() {
            return;
        }
    }
    let request = web_sys::RequestInit::new();
    request.set_method(&departure.method);
    request.set_credentials(web_sys::RequestCredentials::SameOrigin);
    request.set_redirect(web_sys::RequestRedirect::Error);
    request.set_headers(&headers);
    if let Some(body) = departure.body {
        request.set_body(&body.into());
    }
    if js_sys::Reflect::set(request.as_ref(), &"keepalive".into(), &true.into()).ok() == Some(true)
    {
        let _ = window.fetch_with_str_and_init(&departure.url, &request);
    }
}
