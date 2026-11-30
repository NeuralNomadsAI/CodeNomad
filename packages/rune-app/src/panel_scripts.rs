//! Right-panel extensions written in Luau: the packages the backend stores, the one panel each
//! enabled package runs, and the application's side of their permissions.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::{Receiver, bounded, panel_scripts::Package};
use codenomad_panel_script::{
    Completer, Context, Data, Method, Panel, Permission, Services, Sources, data,
};
use rune::{El, ImageCache, Tx};

use crate::{State, backend::Backend, platform, strings};

type Listing = std::result::Result<Vec<Package>, ()>;
type Modules = std::result::Result<Vec<(String, String)>, ()>;

/// What a running panel asked that only the window can do.
enum Request {
    Prefill(String, Completer),
    Show(String),
}

struct Lent {
    backend: Backend,
    id: String,
    digest: String,
    shared: Arc<Shared>,
    session: Rc<RefCell<Option<String>>>,
    cache: ImageCache,
    images: RefCell<HashMap<String, rune::Image>>,
    ready: Cell<usize>,
    wake: codenomad_client::Wake,
}

/// What one panel shares with the futures that answer it.
#[derive(Default)]
struct Shared {
    /// An image's bytes by target digest; `None` while they are read or when they cannot be.
    bytes: Mutex<HashMap<String, Option<Arc<[u8]>>>>,
    requests: Mutex<Vec<Request>>,
    arrived: Mutex<bool>,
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
    }
}

impl Services for Lent {
    fn call(&self, method: Method, input: Data, done: Completer) {
        let (backend, id, digest, shared) = (
            self.backend.clone(),
            self.id.clone(),
            self.digest.clone(),
            self.shared.clone(),
        );
        let (session, wake) = (self.session.borrow().clone(), self.wake.clone());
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
        let shows = matches!(
            method,
            Method::ConversationOpen | Method::ConversationStartNew
        );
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
        let key = target.get("digest").as_str()?.to_owned();
        if let Some(image) = self.images.borrow().get(&key) {
            return Some(image.clone());
        }
        let mut bytes = self.shared.bytes.lock().unwrap();
        match bytes.get(&key) {
            Some(Some(found)) => {
                let image = self.cache.load(found.clone());
                self.images.borrow_mut().insert(key, image.clone());
                Some(image)
            }
            Some(None) => None,
            None => {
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
                        shared
                            .bytes
                            .lock()
                            .unwrap()
                            .insert(key, Some(Arc::from(decoded)));
                        *shared.arrived.lock().unwrap() = true;
                        wake();
                    }
                });
                None
            }
        }
    }
}

impl Lent {
    /// Whether a picture arrived or finished decoding since the last look.
    fn changed(&self) -> bool {
        let arrived = std::mem::take(&mut *self.shared.arrived.lock().unwrap());
        let ready = self
            .images
            .borrow()
            .values()
            .filter(|image| image.is_ready())
            .count();
        arrived || self.ready.replace(ready) != ready
    }
}

struct Running {
    digest: String,
    panel: Panel,
    lent: Rc<Lent>,
}

pub(crate) enum Catalogue {
    Unread,
    Reading,
    Listed(Vec<Package>),
    Failed,
}

impl Default for Catalogue {
    fn default() -> Self {
        Self::Unread
    }
}

/// One window's panel scripts.
#[derive(Default)]
pub(crate) struct Host {
    backend: Option<Backend>,
    packages: Vec<Package>,
    pub(crate) catalogue: Catalogue,
    listed: bool,
    listing: Option<Receiver<Listing>>,
    cataloguing: Option<Receiver<Listing>>,
    changing: Option<Receiver<()>>,
    loading: HashMap<String, (String, Receiver<Modules>)>,
    failed_loads: HashMap<String, String>,
    panels: HashMap<String, Running>,
    session: Rc<RefCell<Option<String>>>,
    /// The package whose panel covers the right panel's own tabs.
    pub(crate) active: Option<String>,
    pub(crate) section_open: bool,
}

fn scope(backend: &Backend) -> (&str, &str) {
    (backend.base.as_str(), backend.workspace.as_str())
}

impl Host {
    /// The installed packages whose panels run.
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
    }

    pub(crate) fn installed(&self) -> &[Package] {
        &self.packages
    }

    pub(crate) fn busy(&self) -> bool {
        self.changing.is_some()
    }

    /// Updates the backend handle without starting network reads yet.
    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        let backend = backend.filter(|backend| !backend.workspace.is_empty());
        let same = match (&self.backend, backend) {
            (Some(held), Some(next)) => scope(held) == scope(next),
            (None, None) => true,
            _ => false,
        };
        if same {
            self.backend = backend.cloned();
            return;
        }
        *self = Host {
            backend: backend.cloned(),
            ..Host::default()
        };
    }

    /// Follows the conversation's backend: another backend or workspace starts afresh, the
    /// same one only brings its session. Network reads wait until `poll` sees a visible panel.
    pub(crate) fn bind(&mut self, backend: Option<&Backend>, _wake: &codenomad_client::Wake) {
        self.attach(backend);
        self.failed_loads.clear();
        if self.packages.is_empty() {
            self.listed = false;
        }
    }

    fn list(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.listed = true;
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(backend.panel_scripts().await.map_err(|_| ()))
                .await;
            wake();
        });
        self.listing = Some(receive);
    }

    /// Reads the online catalogue once the Extensions section is first opened.
    pub(crate) fn open_section(&mut self, wake: &codenomad_client::Wake) {
        self.section_open = !self.section_open;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !self.section_open || !matches!(self.catalogue, Catalogue::Unread | Catalogue::Failed) {
            return;
        }
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(backend.panel_script_catalog().await.map_err(|_| ()))
                .await;
            wake();
        });
        (self.catalogue, self.cataloguing) = (Catalogue::Reading, Some(receive));
    }

    /// Installs the catalogue's package and enables it, or flips an installed one.
    pub(crate) fn toggle(&mut self, package: &Package, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.changing.is_some() {
            return;
        }
        let installed = self
            .packages
            .iter()
            .find(|row| row.id == package.id)
            .cloned();
        let ((send, receive), wake, wanted) = (bounded(1), wake.clone(), package.clone());
        platform::spawn(async move {
            let done = match installed {
                Some(row) => {
                    backend
                        .change_panel_script(&row.id, &row.digest, Some(!row.enabled))
                        .await
                }
                None => match backend
                    .install_panel_script(&wanted.id, &wanted.digest)
                    .await
                {
                    Ok(()) => {
                        backend
                            .change_panel_script(&wanted.id, &wanted.digest, Some(true))
                            .await
                    }
                    failed => failed,
                },
            };
            let _ = done;
            let _ = send.send(()).await;
            wake();
        });
        self.changing = Some(receive);
    }

    /// Installs the catalogue's version of an installed package in its place; it stays enabled
    /// or disabled as it was.
    pub(crate) fn replace(&mut self, package: &Package, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.changing.is_some() {
            return;
        }
        let ((send, receive), wake, wanted) = (bounded(1), wake.clone(), package.clone());
        platform::spawn(async move {
            let _ = backend
                .install_panel_script(&wanted.id, &wanted.digest)
                .await;
            let _ = send.send(()).await;
            wake();
        });
        self.changing = Some(receive);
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
            session: self.session.clone(),
            cache: ImageCache::new(wake.clone()),
            images: RefCell::default(),
            ready: Cell::new(0),
            wake: wake.clone(),
        });
        let context = Context {
            session_id: self.session.borrow().clone(),
            locale: strings::locale().to_owned(),
            dark: rune_theme_codenomad::layout::dark(),
        };
        let panel = Panel::new::<State>(&package.id, sources, &permissions, context, lent.clone());
        panel.script().set_waker(wake.clone());
        self.panels.insert(
            package.id.clone(),
            Running {
                digest: package.digest.clone(),
                panel,
                lent,
            },
        );
    }
}

/// Follows the window's backend and session, settles what was asked and runs the panels.
pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let wake = s.wake.clone();
    let ready_to_list = s.shell.visible(1)
        && !crate::shell::launcher_replaces_project(s)
        && (s.conversation_stream_connected
            || s.screen
                .launcher()
                .is_some_and(|launcher| !launcher.authentication_required));
    let mut changed = false;
    let host = &mut *s.panel_scripts;
    if ready_to_list && host.backend.is_some() && !host.listed && host.listing.is_none() {
        host.list(&wake);
    }
    let session = host
        .backend
        .as_ref()
        .map(|backend| backend.session.clone())
        .filter(|session| !session.is_empty());
    let followed = *host.session.borrow() != session;
    if followed {
        *host.session.borrow_mut() = session.clone();
    }
    if let Some(Ok(listed)) = host.listing.as_ref().map(|receive| receive.try_recv()) {
        host.listing = None;
        if let Ok(packages) = listed {
            host.failed_loads.clear();
            host.panels.retain(|id, running| {
                packages.iter().any(|package| {
                    package.enabled && &package.id == id && package.digest == running.digest
                })
            });
            host.packages = packages;
            if host.active.as_ref().is_some_and(|id| {
                !host
                    .packages
                    .iter()
                    .any(|package| package.enabled && &package.id == id)
            }) {
                host.active = None;
            }
        }
        changed = true;
    }
    if let Some(Ok(listed)) = host.cataloguing.as_ref().map(|receive| receive.try_recv()) {
        (host.cataloguing, host.catalogue) =
            (None, listed.map_or(Catalogue::Failed, Catalogue::Listed));
        changed = true;
    }
    if host
        .changing
        .as_ref()
        .is_some_and(|receive| receive.try_recv().is_ok())
    {
        host.changing = None;
        host.list(&wake);
        changed = true;
    }
    let wanted: Vec<Package> = host
        .packages
        .iter()
        .filter(|package| {
            package.enabled
                && !host.panels.contains_key(&package.id)
                && !host.loading.contains_key(&package.id)
                && host.failed_loads.get(&package.id).map(String::as_str)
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
        host.loading.insert(package.id, (package.digest, receive));
    }
    let arrived: Vec<(String, String, Modules)> = host
        .loading
        .iter()
        .filter_map(|(id, (digest, receive))| {
            Some((id.clone(), digest.clone(), receive.try_recv().ok()?))
        })
        .collect();
    for (id, digest, modules) in arrived {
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
                host.failed_loads.insert(id, digest);
            }
            (None, _) => {}
        }
    }
    let locale = strings::locale().to_owned();
    let mut requests = Vec::new();
    for running in host.panels.values() {
        if followed {
            running.panel.set_context(Context {
                session_id: session.clone(),
                locale: locale.clone(),
                dark: rune_theme_codenomad::layout::dark(),
            });
        }
        if running.lent.changed() {
            running.panel.redraw();
        }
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
                crate::launcher::choose_mission_conversation(s, session, None, tx)
            }
        }
        changed = true;
    }
    changed
}

/// The active panel, when a script covers the right panel's own tabs.
pub(crate) fn view(s: &State) -> Option<El> {
    let running = s
        .panel_scripts
        .panels
        .get(s.panel_scripts.active.as_ref()?)?;
    Some(
        running
            .panel
            .script()
            .render_uncached::<State>("render", rune_theme_codenomad::layout::dark()),
    )
}
