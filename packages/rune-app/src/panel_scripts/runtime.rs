use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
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
pub(super) enum Request {
    Prefill(String, Completer),
    Show(String),
    OpenWorkItem(String, Completer),
    ConfirmWorktree(super::confirmation::Pending),
}

pub(super) fn open_work_item(url: &str, done: Completer, tx: &mut Tx) {
    let status = if tx.open_url(url).is_ok() {
        "opened"
    } else {
        "unavailable"
    };
    done.complete(status);
}

pub(super) struct Lent {
    backend: Backend,
    id: String,
    digest: String,
    shared: Arc<Shared>,
    session: Rc<RefCell<Option<String>>>,
    cache: ImageCache,
    images: RefCell<HashMap<String, rune::Image>>,
    viewport_images: RefCell<HashMap<String, (Arc<[u8]>, rune::Image)>>,
    ready: Cell<usize>,
    wake: codenomad_client::Wake,
}

/// What one panel shares with the futures that answer it.
#[derive(Default)]
pub(super) struct Shared {
    /// An image's bytes by target digest; `None` while they are read or when they cannot be.
    bytes: Mutex<HashMap<String, Option<Arc<[u8]>>>>,
    /// Persistent streaming RGBA surfaces for integration viewports (zero decode, atlas reuse).
    pub(super) viewport_rgba: Mutex<HashMap<String, (ViewportBuffer, [u32; 2], u64)>>,
    /// Fallback encoded frame bytes for integration viewports when raw RGBA is unavailable.
    pub(super) viewport_frames: Mutex<HashMap<String, (u64, Arc<[u8]>)>>,
    /// Active direct local binary loopback TCP streams keyed by integration name (zero HTTP on desktop).
    pub(super) direct_streams: Mutex<HashMap<String, super::viewport_stream::DirectStream>>,
    /// Latest state snapshots pushed directly by local streams.
    pub(super) viewport_states: Mutex<HashMap<String, serde_json::Value>>,
    /// Newest `viewport.state` request per integration.
    pub(super) viewport_epochs: Mutex<HashMap<String, u64>>,
    /// Conversation the viewport streams, pictures and states above belong to.
    viewport_session: Mutex<Option<String>>,
    /// Set when the panel goes away: no late answer may open a stream any more.
    pub(super) closed: std::sync::atomic::AtomicBool,
    /// State updates waiting to be delivered to the panel script via `viewport.changed`.
    pub(super) pushed_states: Mutex<Vec<(String, serde_json::Value)>>,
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
        if method == Method::ComposerPrefill {
            let text = input.get("text").as_str().unwrap_or_default().to_owned();
            let refs = input.get("refs").to_json();
            let cited = refs.as_array().map_or(0, Vec::len);
            if cited == 0 {
                shared
                    .requests
                    .lock()
                    .unwrap()
                    .push(Request::Prefill(text, done));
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
                        .push(Request::Prefill(text, done));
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
            let sent_direct = shared
                .direct_streams
                .lock()
                .unwrap()
                .get(&key)
                .filter(|stream| stream.serves(session.as_deref()))
                .is_some_and(|stream| stream.send_input(&payload));
            if sent_direct {
                done.complete(data(&serde_json::json!({ "status": "ok", "direct": true })));
                return;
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
            let epoch = *epochs.entry(key.clone()).or_default();
            drop(epochs);
            if has_direct {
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
            platform::spawn(async move {
                let fetched = backend
                    .fetch_panel_viewport_frame(
                        &id,
                        &digest,
                        session.as_deref(),
                        input.to_json(),
                        true,
                    )
                    .await
                    .ok();
                // Held while storing: a frame fetched before a newer state request (a host that stopped, another
                // conversation) never lands over what that request found.
                let epochs = shared.viewport_epochs.lock().unwrap();
                let fetched = fetched.filter(|_| epochs.get(&key) == Some(&epoch));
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
            let epoch = epochs.entry(key.clone()).or_default();
            *epoch += 1;
            (key, *epoch)
        });
        let stream_session = session.clone();
        platform::spawn(async move {
            let answer = backend
                .call_panel_script(
                    &id,
                    &digest,
                    name(method),
                    session.as_deref(),
                    input.to_json(),
                )
                .await
                .ok();
            if let Some((key, epoch)) = integration_key {
                // Held while the stream opens or closes, so a conversation switch cannot slip in between.
                let mut epochs = shared.viewport_epochs.lock().unwrap();
                if epochs.get(&key) == Some(&epoch) {
                    // Frames asked before this answer belong to what it may just have replaced: drop them.
                    epochs.insert(key.clone(), epoch + 1);
                    match answer
                        .as_ref()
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
        let Some((year, month, day, hour, minute)) =
            codenomad_host_process::local_clock(ms.div_euclid(1000))
        else {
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
        const MAX_CACHED_IMAGES: usize = 128;
        self.follow_session();
        let key = target.get("digest").as_str()?.to_owned();
        if let Some(image) = self.images.borrow().get(&key) {
            return Some(image.clone());
        }
        let mut bytes = self.shared.bytes.lock().unwrap();
        match bytes.get(&key) {
            Some(Some(found)) => {
                let image = self.cache.load(found.clone());
                let mut images = self.images.borrow_mut();
                if images.len() >= MAX_CACHED_IMAGES {
                    images.clear();
                }
                images.insert(key, image.clone());
                Some(image)
            }
            Some(None) => None,
            None => {
                if bytes.len() >= MAX_CACHED_IMAGES {
                    bytes.clear();
                }
                bytes.insert(key.clone(), None);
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
                        if *current_session == session {
                            let mut map = shared.bytes.lock().unwrap();
                            if map.len() >= MAX_CACHED_IMAGES {
                                map.clear();
                            }
                            map.insert(key, Some(Arc::from(decoded)));
                            drop(map);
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
        let ready = self
            .images
            .borrow()
            .values()
            .filter(|image| image.is_ready())
            .count()
            + self
                .viewport_images
                .borrow()
                .values()
                .filter(|(_, image)| image.is_ready())
                .count();
        arrived || self.ready.replace(ready) != ready
    }

    #[cfg(not(test))]
    pub(super) fn drain_requests(&self) -> Vec<Request> {
        std::mem::take(&mut *self.shared.requests.lock().unwrap())
    }

    pub(super) fn drain_pushed_states(&self) -> Vec<(String, serde_json::Value)> {
        self.follow_session();
        std::mem::take(&mut *self.shared.pushed_states.lock().unwrap())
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
            *epoch += 1;
        }
        super::viewport_stream::reset(&self.shared);
        drop(epochs);
        self.shared.bytes.lock().unwrap().clear();
        self.images.borrow_mut().clear();
        self.viewport_images.borrow_mut().clear();
    }
}

impl Drop for Lent {
    /// Stream tasks hold `Shared`, which holds the streams: close them when the panel goes away.
    fn drop(&mut self) {
        self.shared
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        super::viewport_stream::reset(&self.shared);
    }
}

pub(super) struct Running {
    pub(super) digest: String,
    package: Package,
    modules: Vec<(String, String)>,
    pub(super) panel: Panel,
    lent: Rc<Lent>,
}

pub(super) fn build_panel<S: 'static>(
    backend: Backend,
    package: &Package,
    modules: Vec<(String, String)>,
    session: Rc<RefCell<Option<String>>>,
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
        dark: rune_theme_codenomad::layout::dark(),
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
    pub(super) fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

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

    #[cfg(test)]
    pub(super) fn start_for_test(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        wake: &codenomad_client::Wake,
    ) {
        self.start(package, modules, wake);
    }

    fn start(
        &mut self,
        package: &Package,
        modules: Vec<(String, String)>,
        wake: &codenomad_client::Wake,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let (panel, lent) = build_panel::<State>(
            backend,
            package,
            modules.clone(),
            self.session.clone(),
            wake,
            |s: &mut State| &mut s.panel_scripts.fields,
        );
        self.panels.insert(
            package.id.clone(),
            Running {
                digest: package.digest.clone(),
                package: package.clone(),
                modules,
                panel,
                lent,
            },
        );
    }
}

pub(super) fn poll_panels(
    s: &mut State,
    session: Option<String>,
    followed: bool,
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
                host.start(&package, modules, &wake);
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
    let locale = strings::locale().to_owned();
    let dark = rune_theme_codenomad::layout::dark();
    let wide = s.shell.right_panel_width() >= 560.0;
    let mut requests = Vec::new();
    for running in host.panels.values() {
        running.panel.set_context(Context {
            session_id: session.clone(),
            locale: locale.clone(),
            dark,
            floating: false,
            wide,
        });
        for (integration, state) in running.lent.drain_pushed_states() {
            running
                .panel
                .viewport_state_pushed(&integration, data(&state));
            changed = true;
        }
        if running.lent.changed() {
            running.panel.redraw();
        }
        running.panel.sync_fields(&mut host.fields);
        changed |= running.panel.script().poll(now, tx);
        requests.append(&mut running.lent.shared.requests.lock().unwrap());
    }
    for request in requests {
        match request {
            Request::Prefill(text, done) => {
                s.draft.insert(&text);
                done.complete("added");
            }
            Request::Show(session) => {
                crate::launcher::choose_mission_conversation(s, session, None, None, tx)
            }
            Request::OpenWorkItem(url, done) => open_work_item(&url, done, tx),
            Request::ConfirmWorktree(pending) => super::confirmation::offer(s, pending, tx),
        }
        changed = true;
    }
    changed | super::confirmation::revoke_stale(s)
}

/// The active panel, when a script covers the right panel's own tabs.
pub(crate) fn view(s: &State) -> Option<El> {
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
    fn follow_session_clears_image_caches_and_cache_is_bounded() {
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

        // Seed cached bytes and decoded image entries, including a failed (None) entry.
        let sample = Arc::<[u8]>::from(vec![0u8; 8]);
        {
            let mut bytes = lent.shared.bytes.lock().unwrap();
            for i in 0..160 {
                bytes.insert(format!("img-{i}"), Some(sample.clone()));
            }
            bytes.insert("failed-img".into(), None);
        }
        lent.images
            .borrow_mut()
            .insert("img-0".into(), lent.cache.load(sample.clone()));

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

        // Filling more than 128 cached image lookups stays bounded.
        {
            let mut bytes = lent.shared.bytes.lock().unwrap();
            for i in 0..140 {
                bytes.insert(format!("bounded-{i}"), Some(sample.clone()));
            }
        }
        for i in 0..140 {
            let target = data(&serde_json::json!({ "digest": format!("bounded-{i}") }));
            let _ = lent.image(&target, false);
        }
        assert!(
            lent.images.borrow().len() <= 128,
            "decoded image handle cache must stay bounded at 128 entries, got {}",
            lent.images.borrow().len()
        );
    }
}
