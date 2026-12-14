use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::{
    bounded,
    panel_scripts::{Package, ViewportFramePayload},
};
use codenomad_panel_script::{
    Completer, Context, Data, Method, Panel, Permission, Services, Sources, ViewportBuffer,
    ViewportSurface, data,
};
use rune::{El, ImageCache, Tx};

use super::{Host, RETRY_DELAY_SECS, settled};
use crate::{State, backend::Backend, platform, strings};

pub(super) type Modules = std::result::Result<Vec<(String, String)>, ()>;

/// What a running panel asked that only the window can do.
pub(super) enum LinkTarget {
    Url(String),
    File {
        path: String,
        line: Option<u32>,
    },
    Preview(String),
    Sidecar {
        sidecar: codenomad_client::sidecars::SideCar,
        backend: Backend,
    },
}

pub(super) enum Request {
    Prefill(Option<String>, String, Completer),
    Show(String),
    OpenWorkItem(String, Completer),
    CopyText(String, Completer),
    OpenLink(LinkTarget, Completer),
    ConfirmWorktree(super::confirmation::Pending),
}

const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;
const LINK_OPEN_COOLDOWN_MS: u64 = 1_000;

/// Monotonic milliseconds for link rate-limiting (immune to wall-clock steps backwards).
fn monotonic_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let perf = js_sys::Reflect::get(&js_sys::global(), &"performance".into()).ok();
        let ms = perf
            .and_then(|p| {
                let now_fn = js_sys::Reflect::get(&p, &"now".into()).ok()?;
                let func: js_sys::Function = now_fn.dyn_into().ok()?;
                func.call0(&p).ok()?.as_f64()
            })
            .unwrap_or_else(js_sys::Date::now);
        if ms.is_finite() && ms >= 0.0 {
            ms as u64
        } else {
            0
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        EPOCH
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis() as u64
    }
}

fn valid_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return None;
    }
    Some(parsed.to_string())
}

fn valid_workspace_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.contains(['\0', '\r', '\n'])
        || trimmed.starts_with(['/', '\\'])
    {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let mut segments = Vec::new();
    for part in trimmed.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        segments.push(part);
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments.join("/"))
}

pub(super) fn open_panel_link(s: &mut State, target: LinkTarget, done: Completer, tx: &mut Tx) {
    match target {
        LinkTarget::Url(url) => open_work_item::<State>(&url, done, tx),
        LinkTarget::File { path, line } => {
            let scope = crate::git::file_link_scope(s)
                .map(|(backend, host)| (backend.clone(), host.to_owned()));
            let line_target =
                line.map(
                    |line| rune_theme_codenomad::markdown::bare_paths::FileLineTarget {
                        start_line: line as usize,
                        start_col: None,
                        end_line: None,
                    },
                );
            let opened = scope.is_some_and(|(backend, host)| {
                crate::files::open_session_path_at(s, &backend, host, path, line_target)
            });
            done.complete(if opened { "opened" } else { "unavailable" });
        }
        LinkTarget::Preview(url) => {
            let Some(sid) = crate::preview::active_session_id(s) else {
                done.complete("unavailable");
                return;
            };
            if codenomad_client::previews::normalize_url(&url).is_err() {
                done.complete("invalid");
                return;
            }
            let tab_key = crate::preview::active_tab_key(s);
            crate::preview::open_session_preview(s, &sid, &tab_key, Some(&url), None, tx);
            done.complete(if crate::preview::is_open_for_session(s, &sid, &tab_key) {
                "opened"
            } else {
                "unavailable"
            });
        }
        LinkTarget::Sidecar { sidecar, backend } => {
            let is_host = s.workspace.is_none()
                || s.screen
                    .launcher()
                    .and_then(crate::launcher::saved_server::host)
                    .is_some_and(|host| {
                        host.base == backend.base && host.client.same_connection(&backend.client)
                    });
            let opened = if is_host {
                if let Some(tab_key) = crate::workspace::open_tab_for_host_sidecar(s, &sidecar.id) {
                    crate::launcher::remember_sidecar_recent(
                        s,
                        &sidecar.id,
                        crate::launcher::recent::now_epoch_ms(),
                    );
                    crate::workspace::select(s, &tab_key, tx);
                    true
                } else {
                    crate::workspace::open_sidecar_in_tab(s, sidecar, Some(backend), tx)
                }
            } else if let Some(tab_key) =
                crate::workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id)
            {
                crate::workspace::select(s, &tab_key, tx);
                true
            } else {
                crate::workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx)
            };
            done.complete(if opened { "opened" } else { "unavailable" });
        }
    }
}

pub(super) fn copy_text<S: 'static>(text: String, done: Completer, tx: &mut Tx) {
    crate::chat::tools::children::note_clipboard_write();
    let slot = Arc::new(Mutex::new(Some(done)));
    tx.copy_then(text, move |_: &mut S, result, _| {
        if let Some(done) = slot.lock().unwrap().take() {
            done.complete(if result.is_ok() {
                "copied"
            } else {
                "unavailable"
            });
        }
    });
}

pub(super) fn open_work_item<S: 'static>(url: &str, done: Completer, tx: &mut Tx) {
    let slot = Arc::new(Mutex::new(Some(done)));
    let callback_slot = slot.clone();
    let launched = tx.open_url_then(url, move |_: &mut S, result, _| {
        if let Some(done) = callback_slot.lock().unwrap().take() {
            done.complete(if result.is_ok() {
                "opened"
            } else {
                "unavailable"
            });
        }
    });
    if launched.is_err()
        && let Some(done) = slot.lock().unwrap().take()
    {
        done.complete("unavailable");
    }
}

fn backend_is_local_loopback(backend: &Backend) -> bool {
    cfg!(not(target_arch = "wasm32"))
        && !backend.client.relayed()
        && !backend.client.is_paired_device()
        && url::Url::parse(&backend.base).ok().is_some_and(|u| {
            u.scheme() == "http"
                && match u.host() {
                    Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    None => false,
                }
        })
}

fn strip_host_loopback_endpoints(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.remove("direct_stream");
        obj.remove("local_rgba");
    }
}

fn local_clock_ms(ms: i64) -> Option<(i32, i32, i32, i32, i32)> {
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
        if date.get_time().is_nan() {
            return None;
        }
        Some((
            date.get_full_year() as i32,
            date.get_month() as i32 + 1,
            date.get_date() as i32,
            date.get_hours() as i32,
            date.get_minutes() as i32,
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        codenomad_host_process::local_clock(ms.div_euclid(1000))
    }
}

fn cancel_requests(requests: Vec<Request>) {
    for request in requests {
        match request {
            Request::Prefill(.., done) => done.complete("cancelled"),
            Request::Show(_) => {}
            Request::OpenWorkItem(_, done)
            | Request::CopyText(_, done)
            | Request::OpenLink(_, done) => done.complete("unavailable"),
            Request::ConfirmWorktree(pending) => pending.refuse("changed"),
        }
    }
}

const MAX_CACHED_IMAGES: usize = 128;

#[derive(Default)]
struct ImageBytesCache {
    entries: HashMap<String, Option<Arc<[u8]>>>,
    /// LRU order of settled (`Some`) image byte entries; in-flight/failed `None` sentinels are
    /// never evicted while a conversation is active so deduplication cannot storm.
    settled_order: VecDeque<String>,
}

impl ImageBytesCache {
    fn get_and_touch(&mut self, key: &str) -> Option<Option<Arc<[u8]>>> {
        let entry = self.entries.get(key)?.clone();
        if entry.is_some() && self.settled_order.back().map(String::as_str) != Some(key) {
            self.settled_order.retain(|existing| existing != key);
            self.settled_order.push_back(key.to_owned());
        }
        Some(entry)
    }

    fn insert_pending(&mut self, key: String) {
        self.entries.entry(key).or_insert(None);
    }

    fn insert_settled(&mut self, key: String, bytes: Arc<[u8]>) {
        self.settled_order.retain(|existing| existing != &key);
        while self.settled_order.len() >= MAX_CACHED_IMAGES {
            if let Some(oldest) = self.settled_order.pop_front()
                && matches!(self.entries.get(&oldest), Some(Some(_)))
            {
                self.entries.remove(&oldest);
            }
        }
        self.settled_order.push_back(key.clone());
        self.entries.insert(key, Some(bytes));
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.settled_order.clear();
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.settled_order.is_empty()
    }

    #[cfg(test)]
    fn settled_len(&self) -> usize {
        self.settled_order.len()
    }

    #[cfg(test)]
    fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

#[derive(Default)]
struct DecodedImageCache {
    entries: HashMap<String, rune::Image>,
    order: VecDeque<String>,
}

impl DecodedImageCache {
    fn get(&mut self, key: &str) -> Option<rune::Image> {
        let image = self.entries.get(key)?.clone();
        if self.order.back().map(String::as_str) != Some(key) {
            self.order.retain(|existing| existing != key);
            self.order.push_back(key.to_owned());
        }
        Some(image)
    }

    fn insert(&mut self, key: String, image: rune::Image) {
        self.order.retain(|existing| existing != &key);
        while self.order.len() >= MAX_CACHED_IMAGES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, image);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn ready_count(&self) -> usize {
        self.entries
            .values()
            .filter(|image| image.is_ready())
            .count()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.order.is_empty()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

pub(super) struct Lent {
    backend: Backend,
    id: String,
    digest: String,
    pub(super) shared: Arc<Shared>,
    session: Rc<RefCell<Option<String>>>,
    cache: ImageCache,
    images: RefCell<DecodedImageCache>,
    viewport_images: RefCell<HashMap<String, (Arc<[u8]>, rune::Image)>>,
    ready: Cell<usize>,
    wake: codenomad_client::Wake,
}

#[derive(Default)]
pub(super) struct ViewportEpoch {
    state: u64,
    requested_frame: u64,
    published_frame: u64,
}

/// What one panel shares with the futures that answer it.
#[derive(Default)]
pub(super) struct Shared {
    /// An image's bytes by target digest; `None` while they are read or when they cannot be.
    bytes: Mutex<ImageBytesCache>,
    /// Persistent streaming RGBA surfaces for integration viewports (zero decode, atlas reuse).
    pub(super) viewport_rgba: Mutex<HashMap<String, (ViewportBuffer, [u32; 2], u64)>>,
    /// Fallback encoded frame bytes for integration viewports when raw RGBA is unavailable.
    pub(super) viewport_frames: Mutex<HashMap<String, (u64, Arc<[u8]>)>>,
    /// Active direct local binary loopback TCP streams keyed by integration name (zero HTTP on desktop).
    pub(super) direct_streams: Mutex<HashMap<String, super::viewport_stream::DirectStream>>,
    /// Latest state snapshots pushed directly by local streams.
    pub(super) viewport_states: Mutex<HashMap<String, serde_json::Value>>,
    pub(super) viewport_epochs: Mutex<HashMap<String, ViewportEpoch>>,
    /// Conversation the viewport streams, pictures and states above belong to.
    viewport_session: Mutex<Option<String>>,
    /// Set when the panel goes away: no late answer may open a stream any more.
    pub(super) closed: std::sync::atomic::AtomicBool,
    /// State updates waiting to be delivered to the panel script via `viewport.changed`.
    pub(super) pushed_states: Mutex<Vec<(String, Option<serde_json::Value>)>>,
    /// Timestamp (ms since epoch) of the most recent `links.open({ url })` call for rate limiting.
    last_external_link_ms: Mutex<Option<u64>>,
    requests: Mutex<Vec<Request>>,
    pub(super) arrived: Mutex<bool>,
}

fn name(method: Method) -> &'static str {
    match method {
        Method::ImagesStatus => "images.status",
        Method::ImagesList => "images.list",
        Method::ComposerPrefill => "composer.prefill",
        Method::ConversationStatus => "conversation.status",
        Method::ConversationOpen => "conversation.open",
        Method::ConversationStartNew => "conversation.startNew",
        Method::PreferencesGet => "preferences.get",
        Method::PreferencesSet => "preferences.set",
        Method::WorkItemsList => "workItems.list",
        Method::WorkItemsOpen => "workItems.open",
        Method::WorktreesList => "worktrees.list",
        Method::WorktreesOpen => "worktrees.prepare",
        Method::ViewportState => "viewport.state",
        Method::ViewportFrame => "viewport.frame",
        Method::ViewportInput => "viewport.input",
        Method::NotesGet => "notes.get",
        Method::NotesSet => "notes.set",
        Method::NotesList => "notes.list",
        Method::NotesDelete => "notes.delete",
        Method::NotesOpen => "notes.open",
        Method::PluginGetData => "plugin.getData",
        Method::PluginAction => "plugin.action",
        Method::ClipboardWriteText => "clipboard.writeText",
        Method::LinksOpen => "links.open",
    }
}

impl Services for Lent {
    fn call(&self, method: Method, input: Data, done: Completer) {
        self.follow_session();
        let (backend, id, digest, shared) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
        );
        let (session, wake) = (self.session.borrow().clone(), self.wake.clone());
        if method == Method::WorktreesOpen && session.as_deref().is_none_or(|id| id == "info") {
            done.complete("no-session");
            return;
        }
        if method == Method::ClipboardWriteText {
            let text = input
                .as_str()
                .or_else(|| input.get("text").as_str())
                .map(str::to_owned);
            let Some(text) = text else {
                done.complete("invalid");
                return;
            };
            if text.len() > MAX_CLIPBOARD_BYTES {
                done.complete("too-large");
                return;
            }
            shared
                .requests
                .lock()
                .unwrap()
                .push(Request::CopyText(text, done));
            wake();
            return;
        }
        if method == Method::LinksOpen {
            let url_val = input.get("url");
            let file_val = input.get("file");
            let preview_val = input.get("preview");
            let sidecar_val = input.get("sidecar");
            let present = usize::from(!matches!(url_val, Data::Nil))
                + usize::from(!matches!(file_val, Data::Nil))
                + usize::from(!matches!(preview_val, Data::Nil))
                + usize::from(!matches!(sidecar_val, Data::Nil));
            if present != 1 {
                done.complete("invalid");
                return;
            }
            if let Some(raw_sidecar) = sidecar_val.as_str() {
                let query = raw_sidecar.trim();
                if query.is_empty() || query.len() > 128 {
                    done.complete("invalid");
                    return;
                }
                let query = query.to_owned();
                platform::spawn(async move {
                    match codenomad_client::sidecars::list(&backend).await {
                        Ok(list) => {
                            let found = list
                                .iter()
                                .find(|sc| sc.status.is_running() && sc.id == query)
                                .or_else(|| {
                                    list.iter().find(|sc| {
                                        sc.status.is_running()
                                            && sc.name.eq_ignore_ascii_case(&query)
                                    })
                                })
                                .cloned();
                            if let Some(sidecar) = found {
                                if !shared.closed.load(std::sync::atomic::Ordering::SeqCst) {
                                    shared.requests.lock().unwrap().push(Request::OpenLink(
                                        LinkTarget::Sidecar { sidecar, backend },
                                        done,
                                    ));
                                } else {
                                    done.complete("unavailable");
                                }
                            } else {
                                done.complete("not-found");
                            }
                        }
                        Err(_) => done.complete("unavailable"),
                    }
                    wake();
                });
                return;
            }
            let target = if let Some(raw_url) = url_val.as_str() {
                let Some(url) = valid_http_url(raw_url) else {
                    done.complete("invalid");
                    return;
                };
                let now = monotonic_ms();
                let mut last = shared.last_external_link_ms.lock().unwrap();
                if last.is_some_and(|prev| now.saturating_sub(prev) < LINK_OPEN_COOLDOWN_MS) {
                    done.complete("rate-limited");
                    return;
                }
                *last = Some(now);
                LinkTarget::Url(url)
            } else if let Some(raw_file) = file_val.as_str() {
                let Some(path) = valid_workspace_rel_path(raw_file) else {
                    done.complete("invalid");
                    return;
                };
                let line = match input.get("line") {
                    Data::Nil => None,
                    Data::Integer(n) if *n >= 1 && *n <= 1_000_000 => Some(*n as u32),
                    Data::Number(n)
                        if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 && *n <= 1_000_000.0 =>
                    {
                        Some(*n as u32)
                    }
                    _ => {
                        done.complete("invalid");
                        return;
                    }
                };
                LinkTarget::File { path, line }
            } else if let Some(raw_preview) = preview_val.as_str() {
                let Some(url) = valid_http_url(raw_preview) else {
                    done.complete("invalid");
                    return;
                };
                LinkTarget::Preview(url)
            } else {
                done.complete("invalid");
                return;
            };
            shared
                .requests
                .lock()
                .unwrap()
                .push(Request::OpenLink(target, done));
            wake();
            return;
        }
        if method == Method::ComposerPrefill {
            let text = input.get("text").as_str().unwrap_or_default().to_owned();
            let refs = input.get("refs").to_json();
            let cited = refs.as_array().map_or(0, Vec::len);
            if cited == 0 {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::Prefill(session, text, done));
                wake();
                return;
            }
            // A cited image is written as its path in the project, quoted as code.
            platform::spawn(async move {
                let answer = backend
                    .call_panel_script(
                        &id,
                        &digest,
                        "composer.references",
                        session.as_deref(),
                        refs,
                    )
                    .await
                    .ok();
                let paths: Vec<&str> = answer
                    .as_ref()
                    .and_then(|answer| answer["paths"].as_array())
                    .map(|paths| paths.iter().filter_map(serde_json::Value::as_str).collect())
                    .unwrap_or_default();
                if paths.len() != cited || paths.iter().any(|path| path.contains(['`', '\r', '\n']))
                {
                    done.complete("invalid");
                } else {
                    let mut text = text;
                    for (index, path) in paths.iter().enumerate() {
                        text =
                            text.replace(&format!("{{{{{}}}}}", index + 1), &format!("`{path}`"));
                    }
                    shared
                        .requests
                        .lock()
                        .unwrap()
                        .push(Request::Prefill(session, text, done));
                }
                wake();
            });
            return;
        }
        if method == Method::ViewportInput {
            let key = input
                .get("integration")
                .as_str()
                .unwrap_or("default")
                .to_owned();
            let payload = input.to_json();
            let outcome = shared
                .direct_streams
                .lock()
                .unwrap()
                .get(&key)
                .filter(|stream| stream.serves(session.as_deref()))
                .map_or(super::viewport_stream::SendInput::Fallback, |stream| {
                    stream.send_input(&payload)
                });
            match outcome {
                super::viewport_stream::SendInput::Sent => {
                    done.complete(data(&serde_json::json!({ "status": "ok", "direct": true })));
                    return;
                }
                super::viewport_stream::SendInput::Full => {
                    // Backpressure: drop excess input without falling through to an HTTP RPC storm.
                    done.complete(data(
                        &serde_json::json!({ "status": "dropped", "direct": true }),
                    ));
                    return;
                }
                super::viewport_stream::SendInput::Fallback => {}
            }
        }
        if method == Method::ViewportFrame {
            let key = input
                .get("integration")
                .as_str()
                .unwrap_or("default")
                .to_owned();
            // One look under the epoch lock (which a state answer holds while it opens a stream): an RPC fallback
            // keeps the epoch of the moment it found no stream.
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            let has_direct = shared
                .direct_streams
                .lock()
                .unwrap()
                .get(&key)
                .is_some_and(|stream| stream.serves(session.as_deref()));
            if has_direct {
                drop(epochs);
                let (width, height, seq) = shared
                    .viewport_rgba
                    .lock()
                    .unwrap()
                    .get(&key)
                    .map(|(_, dims, seq)| (dims[0], dims[1], *seq))
                    .unwrap_or((0, 0, 0));
                done.complete(data(&serde_json::json!({
                    "status": "ok",
                    "format": "rgba8",
                    "direct": true,
                    "width": width,
                    "height": height,
                    "frame_seq": seq,
                })));
                return;
            }
            let current = epochs.entry(key.clone()).or_default();
            current.requested_frame += 1;
            let (epoch, request) = (current.state, current.requested_frame);
            drop(epochs);
            let prefer_rgba = backend_is_local_loopback(&backend);
            platform::spawn(async move {
                let fetched = backend
                    .fetch_panel_viewport_frame(
                        &id,
                        &digest,
                        session.as_deref(),
                        input.to_json(),
                        prefer_rgba,
                    )
                    .await
                    .ok()
                    .filter(|frame| !matches!(frame, ViewportFramePayload::Unavailable));
                // Fence both formats by publication, not dispatch: polling can outpace HTTP
                // and the host's frame_seq may be absent or restart.
                let mut epochs = shared.viewport_epochs.lock().unwrap();
                let current = epochs
                    .get_mut(&key)
                    .filter(|e| e.state == epoch && request > e.published_frame);
                let fetched = fetched.zip(current).map(|(frame, e)| {
                    e.published_frame = request;
                    frame
                });
                let summary = match fetched {
                    Some(ViewportFramePayload::Rgba {
                        width,
                        height,
                        seq,
                        bytes,
                    }) => {
                        let mut map = shared.viewport_rgba.lock().unwrap();
                        let entry = map
                            .entry(key)
                            .or_insert_with(|| (ViewportBuffer::new(), [width, height], 0));
                        entry.0.set_rgba(width, height, bytes);
                        entry.1 = [width, height];
                        entry.2 = seq;
                        *shared.arrived.lock().unwrap() = true;
                        serde_json::json!({
                            "status": "ok",
                            "format": "rgba8",
                            "width": width,
                            "height": height,
                            "frame_seq": seq,
                        })
                    }
                    Some(ViewportFramePayload::Encoded {
                        width,
                        height,
                        seq,
                        bytes,
                    }) => {
                        // The raw surface is drawn first: drop any left by a previous host.
                        shared.viewport_rgba.lock().unwrap().remove(&key);
                        shared
                            .viewport_frames
                            .lock()
                            .unwrap()
                            .insert(key, (seq, Arc::from(bytes)));
                        *shared.arrived.lock().unwrap() = true;
                        serde_json::json!({
                            "status": "ok",
                            "format": "encoded",
                            "width": width,
                            "height": height,
                            "frame_seq": seq,
                        })
                    }
                    _ => serde_json::json!({ "status": "unavailable" }),
                };
                drop(epochs);
                done.complete(data(&summary));
                wake();
            });
            return;
        }
        let shows = matches!(
            method,
            Method::ConversationOpen | Method::ConversationStartNew | Method::NotesOpen
        );
        let is_viewport_state = method == Method::ViewportState;
        // Only the newest state request per integration may (re)open or close its stream: an answer that
        // arrives after a conversation switch is ignored.
        let integration_key = is_viewport_state.then(|| {
            let key = input
                .get("integration")
                .as_str()
                .unwrap_or("default")
                .to_owned();
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            let epoch = &mut epochs.entry(key.clone()).or_default().state;
            *epoch += 1;
            (key, *epoch)
        });
        let stream_session = session.clone();
        let allow_direct = backend_is_local_loopback(&backend);
        let is_viewport_call = matches!(
            method,
            Method::ViewportState | Method::ViewportFrame | Method::ViewportInput
        );
        platform::spawn(async move {
            let mut answer = backend
                .call_panel_script(
                    &id,
                    &digest,
                    name(method),
                    session.as_deref(),
                    input.to_json(),
                )
                .await
                .ok();
            if is_viewport_call
                && !allow_direct
                && let Some(ref mut value) = answer
            {
                strip_host_loopback_endpoints(value);
            }
            if let Some((key, epoch)) = integration_key {
                // Held while the stream opens or closes, so a conversation switch cannot slip in between.
                let mut epochs = shared.viewport_epochs.lock().unwrap();
                if let Some(current) = epochs.get_mut(&key)
                    && current.state == epoch
                {
                    // Frames asked before this answer belong to what it may just have replaced: drop them.
                    current.state += 1;
                    match allow_direct
                        .then_some(())
                        .and_then(|()| answer.as_ref())
                        .and_then(super::viewport_stream::DirectEndpoint::from_state)
                    {
                        Some(endpoint) => super::viewport_stream::ensure_connected(
                            &shared,
                            &key,
                            endpoint,
                            stream_session,
                            wake.clone(),
                        ),
                        // No stream for this conversation (or no answer): close the previous one so inputs go
                        // through the integration's checks instead of a host it may have detached. With no host
                        // at all, also drop its last picture so the panel shows its own content.
                        None => super::viewport_stream::close(
                            &shared,
                            &key,
                            answer
                                .as_ref()
                                .is_some_and(|answer| answer["status"] == "unavailable"),
                        ),
                    }
                }
            }
            if shows
                && let Some(session) = answer
                    .as_ref()
                    .and_then(|answer| answer["sessionID"].as_str())
            {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::Show(session.to_owned()));
            }
            if method == Method::WorkItemsOpen
                && let Some(url) = answer
                    .as_ref()
                    .filter(|answer| answer["status"] == "ok")
                    .and_then(|answer| answer["url"].as_str())
                    .filter(|url| url.starts_with("https://"))
            {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::OpenWorkItem(url.into(), done));
                wake();
                return;
            }
            if method == Method::WorktreesOpen {
                if let (Some(answer), Some(session)) = (answer.as_ref(), session)
                    && answer["status"] == "confirm"
                {
                    let pending = super::confirmation::Pending {
                        backend,
                        package: id,
                        digest,
                        session,
                        target: answer["target"].clone(),
                        plan: answer["plan"].clone(),
                        done,
                    };
                    shared
                        .requests
                        .lock()
                        .unwrap()
                        .push(Request::ConfirmWorktree(pending));
                } else {
                    let status = answer
                        .as_ref()
                        .and_then(|value| value["status"].as_str())
                        .unwrap_or("unavailable");
                    done.complete(status);
                }
                wake();
                return;
            }
            done.complete(answer.as_ref().map_or(Data::Nil, data));
            wake();
        });
    }

    fn format_time(&self, ms: i64, style: &str) -> String {
        if style == "relative" {
            let ts = u64::try_from(ms.max(0)).unwrap_or(0);
            return crate::launcher::recent::format_relative_time(
                ts,
                crate::launcher::recent::now_epoch_ms(),
            );
        }
        let Some((year, month, day, hour, minute)) = local_clock_ms(ms) else {
            return String::new();
        };
        match style {
            "time" => format!("{hour:02}:{minute:02}"),
            "date" => format!("{day:02}/{month:02}/{year:04}"),
            _ => crate::chat::transcript::format_message_timestamp(
                ms as f64,
                crate::strings::locale(),
            )
            .unwrap_or_default(),
        }
    }

    fn image(&self, target: &Data, _thumbnail: bool) -> Option<rune::Image> {
        self.follow_session();
        let key = target.get("digest").as_str()?.to_owned();
        if let Some(image) = self.images.borrow_mut().get(&key) {
            return Some(image);
        }
        let mut bytes = self.shared.bytes.lock().unwrap();
        match bytes.get_and_touch(&key) {
            Some(Some(found)) => {
                let image = self.cache.load(found);
                self.images.borrow_mut().insert(key, image.clone());
                Some(image)
            }
            Some(None) => None,
            None => {
                bytes.insert_pending(key.clone());
                let (backend, id, digest, shared) = (
                    self.backend.clone(),
                    self.id.clone(),
                    self.digest.clone(),
                    self.shared.clone(),
                );
                let (session, wake, target) = (
                    self.session.borrow().clone(),
                    self.wake.clone(),
                    target.to_json(),
                );
                platform::spawn(async move {
                    let input = serde_json::json!({ "target": target });
                    let answer = backend
                        .call_panel_script(&id, &digest, "images.read", session.as_deref(), input)
                        .await
                        .ok();
                    let decoded = answer
                        .as_ref()
                        .and_then(|answer| answer["uri"].as_str())
                        .and_then(|uri| {
                            use base64::Engine;
                            base64::engine::general_purpose::STANDARD
                                .decode(uri.split_once(',')?.1)
                                .ok()
                        });
                    if let Some(decoded) = decoded {
                        let current_session = shared.viewport_session.lock().unwrap();
                        if *current_session == session
                            && !shared.closed.load(std::sync::atomic::Ordering::SeqCst)
                        {
                            shared
                                .bytes
                                .lock()
                                .unwrap()
                                .insert_settled(key, Arc::from(decoded));
                            drop(current_session);
                            *shared.arrived.lock().unwrap() = true;
                            wake();
                        }
                    }
                });
                None
            }
        }
    }

    fn viewport_frame(&self, integration: &str) -> Option<ViewportSurface> {
        self.follow_session();
        if let Some((buffer, dims, _)) = self.shared.viewport_rgba.lock().unwrap().get(integration)
        {
            return Some(ViewportSurface::Live(buffer.clone(), *dims));
        }
        let latest = self
            .shared
            .viewport_frames
            .lock()
            .unwrap()
            .get(integration)
            .cloned();
        let (_, bytes) = latest?;
        let mut cache = self.viewport_images.borrow_mut();
        // Keyed by the stored bytes themselves: two hosts can number their frames alike.
        if let Some((cached, image)) = cache.get(integration)
            && Arc::ptr_eq(cached, &bytes)
        {
            return Some(ViewportSurface::Encoded(image.clone()));
        }
        let image = self.cache.load(bytes.clone());
        cache.insert(integration.to_owned(), (bytes, image.clone()));
        Some(ViewportSurface::Encoded(image))
    }
}

impl Lent {
    /// Whether a picture arrived or finished decoding since the last look.
    pub(super) fn changed(&self) -> bool {
        let arrived = std::mem::take(&mut *self.shared.arrived.lock().unwrap());
        let ready = self.images.borrow().ready_count()
            + self
                .viewport_images
                .borrow()
                .values()
                .filter(|(_, image)| image.is_ready())
                .count();
        arrived || self.ready.replace(ready) != ready
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn drain_requests(&self) -> Vec<Request> {
        std::mem::take(&mut *self.shared.requests.lock().unwrap())
    }

    pub(super) fn deliver_viewports(&self, panel: &Panel) -> bool {
        self.follow_session();
        let updates = std::mem::take(&mut *self.shared.pushed_states.lock().unwrap());
        for (integration, state) in &updates {
            match state {
                Some(value) => panel.viewport_state_pushed(integration, data(value)),
                None => panel.viewport_disconnected(integration),
            }
        }
        !updates.is_empty()
    }

    /// Re-fetches `viewport.state` for `integration` so a docked copy returning from detach
    /// reconnects its direct stream and refreshes its viewport state even when the script only
    /// queries state on startup or context changes.
    fn refresh_viewport(&self, integration: &str) {
        self.follow_session();
        let Some(session) = self.session.borrow().clone() else {
            return;
        };
        let key = integration.to_owned();
        let epoch = {
            let mut epochs = self.shared.viewport_epochs.lock().unwrap();
            let entry = &mut epochs.entry(key.clone()).or_default().state;
            *entry += 1;
            *entry
        };
        let (backend, id, digest, shared, wake) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
            self.wake.clone(),
        );
        let allow_direct = backend_is_local_loopback(&backend);
        platform::spawn(async move {
            let mut answer = backend
                .call_panel_script(
                    &id,
                    &digest,
                    "viewport.state",
                    Some(session.as_str()),
                    serde_json::json!({ "integration": key }),
                )
                .await
                .ok();
            if !allow_direct && let Some(ref mut value) = answer {
                strip_host_loopback_endpoints(value);
            }
            let mut epochs = shared.viewport_epochs.lock().unwrap();
            if let Some(current) = epochs.get_mut(&key)
                && current.state == epoch
                && !shared.closed.load(std::sync::atomic::Ordering::SeqCst)
            {
                current.state += 1;
                match allow_direct
                    .then_some(())
                    .and_then(|()| answer.as_ref())
                    .and_then(super::viewport_stream::DirectEndpoint::from_state)
                {
                    Some(endpoint) => super::viewport_stream::ensure_connected(
                        &shared,
                        &key,
                        endpoint,
                        Some(session),
                        wake.clone(),
                    ),
                    None => super::viewport_stream::close(
                        &shared,
                        &key,
                        answer
                            .as_ref()
                            .is_some_and(|answer| answer["status"] == "unavailable"),
                    ),
                }
                if let Some(state) = answer.filter(|state| state["status"] != "unavailable") {
                    let mut pushed = shared.pushed_states.lock().unwrap();
                    shared
                        .viewport_states
                        .lock()
                        .unwrap()
                        .insert(key.clone(), state.clone());
                    if let Some(existing) = pushed.iter_mut().find(|(k, _)| k == &key) {
                        existing.1 = Some(state);
                    } else {
                        pushed.push((key, Some(state)));
                    }
                    drop(pushed);
                    *shared.arrived.lock().unwrap() = true;
                }
                wake();
            }
        });
    }

    /// On a conversation switch, drops the previous conversation's viewport streams, pictures and states and
    /// supersedes its in-flight state requests, so nothing of its host shows or acts in the new one.
    fn follow_session(&self) {
        let session = self.session.borrow().clone();
        let mut current = self.shared.viewport_session.lock().unwrap();
        if *current == session {
            return;
        }
        *current = session;
        drop(current);
        // Held across the reset: an answer from the previous conversation either finished opening its stream
        // before (and is dropped here) or sees its request superseded.
        let mut epochs = self.shared.viewport_epochs.lock().unwrap();
        for epoch in epochs.values_mut() {
            epoch.state += 1;
        }
        super::viewport_stream::reset(&self.shared);
        drop(epochs);
        self.shared.bytes.lock().unwrap().clear();
        self.images.borrow_mut().clear();
        self.viewport_images.borrow_mut().clear();
    }
}

impl Drop for Lent {
    /// Stream tasks hold `Shared`, which holds the streams and cached image bytes: release them
    /// when the panel goes away.
    fn drop(&mut self) {
        self.shared
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        super::viewport_stream::reset(&self.shared);
        let _session = self.shared.viewport_session.lock().unwrap();
        self.shared.bytes.lock().unwrap().clear();
    }
}

pub(super) struct Running {
    pub(super) digest: String,
    #[cfg(not(target_arch = "wasm32"))]
    package: Package,
    #[cfg(not(target_arch = "wasm32"))]
    modules: Vec<(String, String)>,
    pub(super) panel: Panel,
    pub(super) lent: Rc<Lent>,
    pub(super) badge: RefCell<Option<String>>,
    pending_resume: Cell<bool>,
    suspended_worktrees_changed: Cell<bool>,
    suspended_notes_changed: Cell<bool>,
    suspended_plugin_global: Cell<bool>,
    suspended_plugin_session: Cell<bool>,
    suspended_viewports: RefCell<Vec<String>>,
}

impl Running {
    /// Suspends the docked copy while a detached floating window owns execution: closes any
    /// direct viewport streams, supersedes in-flight viewport RPCs, and cancels pending requests.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn suspend(&self) {
        self.pending_resume.set(false);
        let mut epochs = self.lent.shared.viewport_epochs.lock().unwrap();
        let mut viewports = self.suspended_viewports.borrow_mut();
        let mut record_key = |key: &String| {
            if !viewports.iter().any(|existing| existing == key) {
                viewports.push(key.clone());
            }
        };
        for key in epochs.keys() {
            record_key(key);
        }
        for key in self.lent.shared.direct_streams.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_states.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_rgba.lock().unwrap().keys() {
            record_key(key);
        }
        for key in self.lent.shared.viewport_frames.lock().unwrap().keys() {
            record_key(key);
        }
        drop(viewports);
        for epoch in epochs.values_mut() {
            epoch.state += 1;
        }
        super::viewport_stream::reset(&self.lent.shared);
        drop(epochs);
        self.lent.viewport_images.borrow_mut().clear();
        self.drain_cancelled_requests();
        *self.lent.shared.arrived.lock().unwrap() = false;
    }

    pub(super) fn drain_cancelled_requests(&self) {
        let pending = std::mem::take(&mut *self.lent.shared.requests.lock().unwrap());
        cancel_requests(pending);
    }

    pub(super) fn note_suspended_worktrees_changed(&self) {
        self.suspended_worktrees_changed.set(true);
    }

    pub(super) fn note_suspended_notes_changed(&self) {
        self.suspended_notes_changed.set(true);
    }

    pub(super) fn note_suspended_plugin_data(&self, is_global: bool) {
        if is_global {
            self.suspended_plugin_global.set(true);
        } else {
            self.suspended_plugin_session.set(true);
        }
    }

    /// Marks the docked copy to resume on the next `poll_panels` pass, after `set_context` updates
    /// the displayed session.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn mark_resumed(&self) {
        self.pending_resume.set(true);
    }

    /// Completes resume after `set_context` has updated the session: cancels any stale in-flight
    /// requests pushed while detached, replays missed signals, and restores suspended viewports.
    fn resume_after_context(&self) -> bool {
        if !self.pending_resume.replace(false) {
            return false;
        }
        self.drain_cancelled_requests();
        self.lent.follow_session();
        if self.suspended_worktrees_changed.replace(false) {
            self.panel.worktrees_changed();
        }
        if self.suspended_notes_changed.replace(false) {
            self.panel.notes_changed();
        }
        if self.suspended_plugin_global.replace(false) {
            self.panel.plugin_data_changed("global", None);
        }
        if self.suspended_plugin_session.replace(false)
            && let Some(active) = self.lent.session.borrow().clone()
        {
            self.panel.plugin_data_changed("session", Some(&active));
        }
        let viewports = std::mem::take(&mut *self.suspended_viewports.borrow_mut());
        for integration in viewports {
            self.lent.refresh_viewport(&integration);
            self.panel.viewport_changed(&integration);
        }
        self.panel.redraw();
        true
    }
}

pub(super) fn build_panel<S: 'static>(
    backend: Backend,
    package: &Package,
    modules: Vec<(String, String)>,
    session: Rc<RefCell<Option<String>>>,
    dark: bool,
    wake: &codenomad_client::Wake,
    fields: fn(&mut S) -> &mut codenomad_panel_script::Fields,
) -> (Panel, Rc<Lent>) {
    let permissions: Vec<Permission> = package
        .permissions
        .iter()
        .filter_map(|name| Permission::parse(name))
        .collect();
    let mut sources = Sources::new();
    for (name, text) in modules {
        sources = sources.with(name, text);
    }
    let lent = Rc::new(Lent {
        backend,
        id: package.id.clone(),
        digest: package.digest.clone(),
        shared: Arc::default(),
        session: session.clone(),
        cache: ImageCache::new(wake.clone()),
        images: RefCell::default(),
        viewport_images: RefCell::default(),
        ready: Cell::new(0),
        wake: wake.clone(),
    });
    let context = Context {
        session_id: session.borrow().clone(),
        locale: strings::locale().to_owned(),
        dark,
        ..Context::default()
    };
    let panel = Panel::with_fields::<S>(
        &package.id,
        sources,
        &permissions,
        context,
        lent.clone(),
        fields,
    );
    panel.script().set_waker(wake.clone());
    (panel, lent)
}

impl Host {
    pub(super) fn session_id(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .map(|backend| backend.session.as_str())
            .filter(|id| !id.is_empty())
    }

    pub(super) fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn detach_payload(
        &self,
        id: &str,
    ) -> Option<(Backend, Package, Vec<(String, String)>)> {
        let backend = self.backend.clone()?;
        let running = self.panels.get(id)?;
        Some((backend, running.package.clone(), running.modules.clone()))
    }

    /// The installed packages whose panels run.
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
    }

    /// Optional short badge for one panel tab, read from its optional `badge()` export.
    pub(crate) fn tab_badge(&self, id: &str) -> Option<String> {
        self.panels.get(id)?.badge.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn start_for_test(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        wake: &codenomad_client::Wake,
    ) {
        if !self.packages.iter().any(|p| p.id == package.id) {
            self.packages.push(package.clone());
        }
        self.start(package, modules, false, wake);
    }

    fn start(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        dark: bool,
        wake: &codenomad_client::Wake,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let panel_modules = modules.clone();
        #[cfg(target_arch = "wasm32")]
        let panel_modules = modules;
        let (panel, lent) = build_panel::<State>(
            backend,
            package,
            panel_modules,
            self.session.clone(),
            dark,
            wake,
            |s: &mut State| &mut s.panel_scripts.fields,
        );
        let badge = panel.tab_badge();
        self.panels.insert(
            package.id.clone(),
            Running {
                digest: package.digest.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                package: package.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                modules,
                panel,
                lent,
                badge: RefCell::new(badge),
                pending_resume: Cell::new(false),
                suspended_worktrees_changed: Cell::new(false),
                suspended_notes_changed: Cell::new(false),
                suspended_plugin_global: Cell::new(false),
                suspended_plugin_session: Cell::new(false),
                suspended_viewports: RefCell::new(Vec::new()),
            },
        );
    }
}

pub(super) fn poll_panels(
    s: &mut State,
    session: Option<String>,
    followed: bool,
    locale: &'static str,
    dark: bool,
    now: f64,
    tx: &mut Tx,
) -> bool {
    let host = &mut *s.panel_scripts;
    let wake = s.wake.clone();
    let mut changed = false;
    let wanted: Vec<Package> = host
        .packages
        .iter()
        .filter(|package| {
            package.enabled
                && !host.panels.contains_key(&package.id)
                && !host.loading.contains_key(&package.id)
                && host
                    .failed_loads
                    .get(&package.id)
                    .map(|failed| failed.digest.as_str())
                    != Some(package.digest.as_str())
        })
        .cloned()
        .collect();
    for package in wanted {
        let Some(backend) = host.backend.clone() else {
            break;
        };
        let ((send, receive), wake, wanted) = (bounded(1), wake.clone(), package.clone());
        platform::spawn(async move {
            let _ = send
                .send(
                    backend
                        .panel_script_sources(&wanted.id, &wanted.digest)
                        .await
                        .map_err(|_| ()),
                )
                .await;
            wake();
        });
        host.loading
            .insert(package.id, (package.digest, host.list_generation, receive));
    }
    let arrived: Vec<(String, String, u64, Modules)> = host
        .loading
        .iter()
        .filter_map(|(id, (digest, generation, receive))| {
            Some((
                id.clone(),
                digest.clone(),
                *generation,
                settled(receive)?.unwrap_or(Err(())),
            ))
        })
        .collect();
    for (id, digest, generation, modules) in arrived {
        host.loading.remove(&id);
        let package = host
            .packages
            .iter()
            .find(|package| package.id == id && package.digest == digest && package.enabled)
            .cloned();
        match (package, modules) {
            (Some(package), Ok(modules)) => {
                strings::with_locale(locale, || host.start(&package, modules, dark, &wake));
                changed = true;
            }
            (Some(_), Err(())) => {
                let retry_once = generation != host.list_generation;
                host.failed_loads
                    .insert(id, super::FailedLoad { digest, retry_once });
                // A source refusal can race an enable/disable, even at the same digest.
                let due = *host.list_retry_at.get_or_insert(now + RETRY_DELAY_SECS);
                if host.list_demanded {
                    tx.wake_at(due);
                }
                changed = true;
            }
            // Sources of a digest the list no longer has (replaced, e.g. by an integration update, while they
            // loaded): poll again so the current digest, skipped while this one was loading, loads now.
            (None, _) => wake(),
        }
    }
    let _ = followed;
    let wide = s.shell.right_panel_width() >= super::WIDE_THRESHOLD;
    let mut requests = Vec::new();
    strings::with_locale(locale, || {
        for (id, running) in &host.panels {
            if host.is_detached_panel(id) {
                running.drain_cancelled_requests();
                continue;
            }
            running.panel.set_context(Context {
                session_id: session.clone(),
                locale: locale.to_owned(),
                dark,
                floating: false,
                wide,
            });
            changed |= running.resume_after_context();
            changed |= running.lent.deliver_viewports(&running.panel);
            if running.lent.changed() {
                running.panel.redraw();
            }
            running.panel.sync_fields(&mut host.fields);
            changed |= running.panel.script().poll(now, tx);
            let next_badge = running.panel.tab_badge();
            if *running.badge.borrow() != next_badge {
                *running.badge.borrow_mut() = next_badge;
                changed = true;
            }
            requests.append(&mut running.lent.shared.requests.lock().unwrap());
        }
    });
    for request in requests {
        match request {
            Request::Prefill(origin, text, done) => {
                if origin.as_deref() == s.panel_scripts.session_id() {
                    s.draft.insert(&text);
                    done.complete("added");
                } else {
                    done.complete("cancelled");
                }
            }
            Request::Show(session) => {
                crate::launcher::choose_mission_conversation(s, session, None, None, tx)
            }
            Request::OpenWorkItem(url, done) => open_work_item::<State>(&url, done, tx),
            Request::CopyText(text, done) => copy_text::<State>(text, done, tx),
            Request::OpenLink(target, done) => open_panel_link(s, target, done, tx),
            Request::ConfirmWorktree(pending) => super::confirmation::offer(s, pending, tx),
        }
        changed = true;
    }
    changed | super::confirmation::revoke_stale(s)
}

pub(super) fn pause_panels(s: &mut State) -> bool {
    for running in s.panel_scripts.panels.values() {
        running.drain_cancelled_requests();
    }
    super::confirmation::revoke_stale(s)
}

/// The active panel, when a script covers the right panel's own tabs.
pub(crate) fn view(s: &State) -> Option<El> {
    if super::confirmation::blocked_by_higher_modal(s) {
        return None;
    }
    let running = s.panel_scripts.active_panel()?;
    Some(
        running
            .panel
            .script()
            .render_uncached::<State>("render", rune_theme_codenomad::layout::dark()),
    )
}

#[cfg(test)]
mod image_cache_tests {
    use super::*;

    #[test]
    fn follow_session_clears_image_caches_and_lru_eviction_preserves_inflight_sentinels() {
        let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
        let session = Rc::new(RefCell::new(Some("ses-1".to_owned())));
        let wake: codenomad_client::Wake = Arc::new(|| {});
        let lent = Lent {
            backend,
            id: "test.design".into(),
            digest: "d1".into(),
            shared: Arc::default(),
            session: session.clone(),
            cache: ImageCache::new(wake.clone()),
            images: RefCell::default(),
            viewport_images: RefCell::default(),
            ready: Cell::new(0),
            wake,
        };
        lent.follow_session();

        // Seed cached bytes and decoded image entries, including an in-flight (None) sentinel.
        let sample = Arc::<[u8]>::from(vec![0u8; 8]);
        {
            let mut bytes = lent.shared.bytes.lock().unwrap();
            bytes.insert_pending("inflight-img".into());
            for i in 0..160 {
                bytes.insert_settled(format!("img-{i}"), sample.clone());
            }
            assert_eq!(
                bytes.settled_len(),
                MAX_CACHED_IMAGES,
                "settled byte cache must cap at MAX_CACHED_IMAGES via per-entry eviction"
            );
            assert!(
                bytes.contains_key("inflight-img"),
                "per-entry eviction must never wipe in-flight None deduplication sentinels"
            );
            assert!(
                bytes.contains_key("img-159") && !bytes.contains_key("img-0"),
                "oldest settled entries are evicted while recent ones stay cached"
            );
        }
        lent.images
            .borrow_mut()
            .insert("img-159".into(), lent.cache.load(sample.clone()));

        // Switching conversations must drop cached image bytes and decoded handles so neither
        // RAM nor transient failed entries accumulate across sessions.
        *session.borrow_mut() = Some("ses-2".to_owned());
        lent.follow_session();
        assert!(
            lent.shared.bytes.lock().unwrap().is_empty(),
            "follow_session must clear shared image byte cache on conversation switch"
        );
        assert!(
            lent.images.borrow().is_empty(),
            "follow_session must clear decoded image handles on conversation switch"
        );

        // Filling more than 128 cached image lookups evicts only the oldest decoded handles (LRU),
        // keeping hot entries instead of wiping the whole cache.
        {
            let mut bytes = lent.shared.bytes.lock().unwrap();
            bytes.insert_pending("sentinel-2".into());
            for i in 0..128 {
                bytes.insert_settled(format!("bounded-{i}"), sample.clone());
            }
        }
        for i in 0..128 {
            let target = data(&serde_json::json!({ "digest": format!("bounded-{i}") }));
            assert!(lent.image(&target, false).is_some());
        }
        // Touch bounded-0 so it becomes most recently used before adding 12 more settled entries.
        let hot = data(&serde_json::json!({ "digest": "bounded-0" }));
        assert!(lent.image(&hot, false).is_some());
        for i in 128..140 {
            lent.shared
                .bytes
                .lock()
                .unwrap()
                .insert_settled(format!("bounded-{i}"), sample.clone());
            let target = data(&serde_json::json!({ "digest": format!("bounded-{i}") }));
            assert!(lent.image(&target, false).is_some());
        }
        {
            let decoded = lent.images.borrow();
            assert_eq!(
                decoded.len(),
                MAX_CACHED_IMAGES,
                "LRU decoded cache must stay at 128 entries instead of clearing all handles"
            );
            assert!(
                decoded.contains_key("bounded-0"),
                "recently accessed image must remain cached under LRU eviction"
            );
            assert!(
                !decoded.contains_key("bounded-1"),
                "least recently used image must be evicted"
            );
        }
        assert!(
            lent.shared.bytes.lock().unwrap().contains_key("sentinel-2"),
            "in-flight None sentinel must survive settled evictions"
        );

        // Dropping Lent releases shared cached bytes and sets closed.
        let shared = lent.shared.clone();
        drop(lent);
        assert!(shared.closed.load(std::sync::atomic::Ordering::SeqCst));
        assert!(
            shared.bytes.lock().unwrap().is_empty(),
            "Drop for Lent must clear shared image bytes"
        );
    }

    #[test]
    fn viewport_input_when_direct_stream_is_full_does_not_fall_back_to_http() {
        use crate::files::test_http::Http;
        use tokio::sync::mpsc;

        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            let session = Rc::new(RefCell::new(Some("ses-1".to_owned())));
            let wake: codenomad_client::Wake = Arc::new(|| {});

            let pkg = Package {
                id: "neuralnomads.usd".into(),
                name: "USD".into(),
                version: "0.1.0".into(),
                api_version: 1,
                digest: "d1".into(),
                author: "NeuralNomadsAI".into(),
                license: "MIT".into(),
                repository: "https://github.com/NeuralNomadsAI/opencode-integrations".into(),
                description: String::new(),
                permissions: vec!["session.context".into(), "integration.viewport".into()],
                enabled: true,
                integration_id: None,
                plugin_id: None,
            };
            let script = r#"
                const ui = require('@rune/ui');
                const cn = require('@codenomad');
                let results = [];
                module.exports = {
                    sendInput() {
                        cn.viewport.input({ integration: "usd", kind: "orbit", dx: 1 }).then((r) => {
                            results.push(r ? `${r.status}:${Boolean(r.direct)}` : "null");
                        });
                    },
                    results() { return results.join(","); },
                    render() { return ui.text("vp"); }
                };
            "#;
            let (panel, lent) = build_panel::<State>(
                backend,
                &pkg,
                vec![("init.js".to_owned(), script.to_owned())],
                session,
                false,
                &wake,
                |s: &mut State| &mut s.panel_scripts.fields,
            );
            lent.follow_session();

            // Attach a direct stream with a 1-slot queue that is already full.
            let (tx, rx) = mpsc::channel::<String>(1);
            tx.try_send("{\"kind\":\"orbit\"}\n".into()).unwrap();
            lent.shared.direct_streams.lock().unwrap().insert(
                "usd".into(),
                super::super::viewport_stream::DirectStream::test_stream(
                    Some("ses-1".into()),
                    tx,
                    Some(vec!["orbit".into()]),
                ),
            );

            let mut rune_tx = Tx::default();
            panel.script().call("sendInput", []).unwrap();
            panel.script().poll(0.01, &mut rune_tx);
            assert_eq!(
                panel.script().query("results", []).unwrap().as_str(),
                Some("dropped:true"),
                "full direct stream must complete as dropped without HTTP fallback"
            );

            // Confirm no HTTP call was spawned when the direct stream queue was full.
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(60), http.accept())
                    .await
                    .is_err(),
                "full direct stream must never fall back to HTTP viewport.input"
            );

            // Dropping the receiver closes the stream; the next input must fall back to HTTP.
            drop(rx);
            panel.script().call("sendInput", []).unwrap();
            let req = http.accept().await;
            assert!(
                req.header
                    .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
            );
            assert_eq!(req.body["method"], "viewport.input");
            req.reply(200, serde_json::json!({ "status": "ok" })).await;
            for _ in 0..40 {
                panel.script().poll(0.05, &mut rune_tx);
                if panel.script().query("results", []).unwrap().as_str()
                    == Some("dropped:true,ok:false")
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(
                panel.script().query("results", []).unwrap().as_str(),
                Some("dropped:true,ok:false")
            );
        });
    }

    #[test]
    fn backend_is_local_loopback_rejects_https_wildcard_and_paired() {
        let with_base = |base: &str| {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9899/").unwrap();
            backend.base = base.to_owned();
            backend
        };
        assert!(backend_is_local_loopback(&with_base(
            "http://127.0.0.1:9899/"
        )));
        assert!(backend_is_local_loopback(&with_base(
            "http://localhost:9899/"
        )));
        assert!(backend_is_local_loopback(&with_base("http://[::1]:9899/")));
        assert!(!backend_is_local_loopback(&with_base(
            "https://127.0.0.1:9898/"
        )));
        assert!(!backend_is_local_loopback(&with_base(
            "https://localhost:9898/"
        )));
        assert!(!backend_is_local_loopback(&with_base(
            "http://0.0.0.0:9899/"
        )));
        assert!(!backend_is_local_loopback(&with_base(
            "http://192.168.1.5:9899/"
        )));

        let mut paired =
            Backend::connect_with_device_cookie("https://127.0.0.1:9898/", "tok").unwrap();
        paired.base = "http://127.0.0.1:9899/".to_owned();
        assert!(!backend_is_local_loopback(&paired));

        let mut value = serde_json::json!({
            "status": "ready",
            "direct_stream": { "port": 49152, "token": "secret" },
            "local_rgba": { "port": 49153, "path": "/api/frame", "token": "secret2" },
        });
        strip_host_loopback_endpoints(&mut value);
        assert_eq!(value, serde_json::json!({ "status": "ready" }));
    }

    #[test]
    fn validates_panel_link_urls_and_workspace_paths() {
        assert_eq!(
            valid_http_url("https://example.com/docs"),
            Some("https://example.com/docs".into())
        );
        assert_eq!(
            valid_http_url("http://127.0.0.1:3000/"),
            Some("http://127.0.0.1:3000/".into())
        );
        assert!(valid_http_url("javascript:alert(1)").is_none());
        assert!(valid_http_url("file:///etc/passwd").is_none());
        assert!(valid_http_url("https://user:pass@example.com/").is_none());

        assert_eq!(
            valid_workspace_rel_path("./docs/plan.md"),
            Some("docs/plan.md".into())
        );
        assert_eq!(
            valid_workspace_rel_path("src\\main.rs"),
            Some("src/main.rs".into())
        );
        assert!(valid_workspace_rel_path("/etc/passwd").is_none());
        assert!(valid_workspace_rel_path("C:\\Windows\\win.ini").is_none());
        assert!(valid_workspace_rel_path("../secret.txt").is_none());
        assert!(valid_workspace_rel_path("a/../../b").is_none());
        assert!(valid_workspace_rel_path("   ").is_none());
    }
}
