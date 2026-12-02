//! Right-panel extensions written in Luau: the packages the backend stores, the one panel each
//! enabled package runs, and the application's side of their permissions.

mod import;

use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Mutex,
};

use codenomad_client::{
    Receiver, bounded,
    panel_scripts::{Package, SolidExtension, transient_inventory_error},
};
#[cfg(not(target_arch = "wasm32"))]
use codenomad_panel_script::{
    Completer, Context, Data, Method, Panel, Permission, Services, Sources, data,
};
use rune::Tx;
#[cfg(not(target_arch = "wasm32"))]
use rune::{El, ImageCache};

#[cfg(not(target_arch = "wasm32"))]
use crate::strings;
use crate::{State, backend::Backend, platform};

pub(crate) use import::choose_zip;
type Listing = std::result::Result<Vec<Package>, ()>;
type SolidListing = std::result::Result<Vec<SolidExtension>, ()>;
type Mutation = Result<(), &'static str>;
#[cfg(not(target_arch = "wasm32"))]
type Modules = std::result::Result<Vec<(String, String)>, ()>;
const RETRY_DELAY_SECS: f64 = 4.0;

async fn retry_read<T, F>(read: impl Fn() -> F) -> crate::history::Result<T>
where
    F: std::future::Future<Output = crate::history::Result<T>>,
{
    let result = read().await;
    if result.as_ref().is_err_and(transient_inventory_error) {
        platform::sleep(std::time::Duration::from_millis(250)).await;
        return read().await;
    }
    result
}

/// What a running panel asked that only the window can do.
#[cfg(not(target_arch = "wasm32"))]
enum Request {
    Prefill(String, Completer),
    Show(String),
}

#[cfg(not(target_arch = "wasm32"))]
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
#[cfg(not(target_arch = "wasm32"))]
struct Shared {
    /// An image's bytes by target digest; `None` while they are read or when they cannot be.
    bytes: Mutex<HashMap<String, Option<Arc<[u8]>>>>,
    requests: Mutex<Vec<Request>>,
    arrived: Mutex<bool>,
}

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(not(target_arch = "wasm32"))]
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

// Written by hand: the style policy reviews every attribute macro, `#[default]` included.
#[allow(clippy::derivable_impls)]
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
    list_demanded: bool,
    listing: Option<Receiver<crate::history::Result<Vec<Package>>>>,
    list_retry_at: Option<f64>,
    list_failed: bool,
    cataloguing: Option<Receiver<Listing>>,
    changing: Option<(After, Receiver<Mutation>)>,
    solid: Option<SolidListing>,
    solid_read: Option<(bool, Receiver<SolidListing>)>,
    import: import::Import,
    #[cfg(not(target_arch = "wasm32"))]
    loading: HashMap<String, (String, Receiver<Modules>)>,
    #[cfg(not(target_arch = "wasm32"))]
    failed_loads: HashMap<String, String>,
    #[cfg(not(target_arch = "wasm32"))]
    panels: HashMap<String, Running>,
    #[cfg(not(target_arch = "wasm32"))]
    session: Rc<RefCell<Option<String>>>,
    /// The package whose panel covers the right panel's own tabs.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) active: Option<String>,
    pub(crate) section_open: bool,
    /// What the Extensions section's search field holds.
    pub(crate) query: rune::edit::TextEdit,
    /// The catalogue package whose permissions are being read before installing.
    pub(crate) reviewed: Option<Package>,
    review_source: Option<ReviewSource>,
    /// The installed package as seen when the review opened.
    pub(crate) replaces: Option<Package>,
    /// Whether the review shows the package's repository and digest.
    pub(crate) details_open: bool,
    pub(crate) trusted: bool,
    /// The installed package, by id and digest, whose removal awaits confirmation.
    pub(crate) removal: Option<(String, String)>,
    /// The last change was refused or did not reach the backend.
    error: Option<&'static str>,
}

#[derive(Clone)]
enum ReviewSource {
    Catalogue,
    Zip(Arc<[u8]>),
    Solid(SolidExtension),
}

/// What closes once a change has succeeded.
enum After {
    #[cfg(any(not(target_arch = "wasm32"), test))]
    Nothing,
    CloseReview,
    CloseRemoval,
}

/// What a one-shot answer holds: `None` while it is awaited, `Some(None)` when its sender went
/// away without answering.
fn settled<T>(receive: &Receiver<T>) -> Option<Option<T>> {
    match receive.try_recv() {
        Ok(answer) => Some(Some(answer)),
        Err(codenomad_client::TryRecvError::Closed) => Some(None),
        Err(codenomad_client::TryRecvError::Empty) => None,
    }
}

fn scope(backend: &Backend) -> (&str, &str) {
    (backend.base.as_str(), backend.workspace.as_str())
}

impl Host {
    #[cfg(not(target_arch = "wasm32"))]
    fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

    pub(crate) fn covers_status(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active_panel().is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// The installed packages whose panels run.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
    }

    pub(crate) fn installed(&self) -> &[Package] {
        &self.packages
    }

    pub(crate) fn error(&self) -> Option<&'static str> {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.failed_loads.is_empty() {
            return self.error.or(Some("panelExtensions.error"));
        }
        self.error
            .or(self.list_failed.then_some("panelExtensions.error"))
    }

    /// A change is under way, or the installed packages are being read: until they are known
    /// again, nothing else may change.
    pub(crate) fn busy(&self) -> bool {
        self.changing.is_some() || self.listing.is_some() || self.import.busy()
    }

    pub(crate) fn can_review(&self) -> bool {
        self.backend.is_some() && self.listed && !self.list_failed && !self.busy()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn is_listed(&self) -> bool {
        self.listed
    }

    /// Updates the backend handle without starting network reads yet.
    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        let backend = backend.filter(|backend| !backend.workspace.is_empty());
        let same = match (&self.backend, backend) {
            (Some(held), Some(next)) => {
                scope(held) == scope(next) && held.client.same_connection(&next.client)
            }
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

    /// Reads the installed packages again at the next `poll`: the store is the profile's, and
    /// another project's tab may have changed it while this one was away.
    pub(crate) fn revalidate(&mut self) {
        self.listed = false;
        self.list_retry_at = None;
        self.invalidate_solid();
    }

    fn invalidate_solid(&mut self) {
        self.solid = None;
        if let Some((stale, _)) = &mut self.solid_read {
            *stale = true;
        }
    }

    pub(crate) fn revalidate_from(&mut self, backend: &Backend) {
        if self.backend.as_ref().is_some_and(|held| {
            held.base == backend.base && held.client.same_connection(&backend.client)
        }) {
            self.revalidate();
        }
    }

    /// Follows the conversation's backend: another backend or workspace starts afresh, the
    /// same one only brings its session. Network reads wait until `poll` sees a visible panel.
    pub(crate) fn bind(&mut self, backend: Option<&Backend>) {
        self.attach(backend);
        #[cfg(not(target_arch = "wasm32"))]
        self.failed_loads.clear();
    }

    fn list(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.listed = true;
        self.list_retry_at = None;
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(retry_read(|| backend.panel_scripts()).await)
                .await;
            wake();
        });
        self.listing = Some(receive);
    }

    /// Shows or hides the Extensions section; its first opening reads the online catalogue.
    pub(crate) fn open_section(&mut self, wake: &codenomad_client::Wake) {
        self.section_open = !self.section_open;
        if self.section_open {
            if matches!(self.catalogue, Catalogue::Unread | Catalogue::Failed) {
                self.read_catalogue(wake);
            }
        } else {
            self.forget_pending();
        }
    }

    fn read_catalogue(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(backend.panel_script_catalog().await.map_err(|_| ()))
                .await;
            wake();
        });
        (self.catalogue, self.cataloguing) = (Catalogue::Reading, Some(receive));
    }

    /// Reads the installed packages and the catalogue again.
    pub(crate) fn refresh(&mut self, wake: &codenomad_client::Wake) {
        if self.reading() || self.changing.is_some() {
            return;
        }
        self.error = None;
        self.invalidate_solid();
        self.list(wake);
        self.read_catalogue(wake);
    }

    fn read_solid(&mut self, wake: &codenomad_client::Wake) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let ((send, receive), wake) = (bounded(1), wake.clone());
        platform::spawn(async move {
            let _ = send
                .send(backend.solid_panel_extensions().await.map_err(|_| ()))
                .await;
            wake();
        });
        self.solid_read = Some((false, receive));
    }

    pub(crate) fn solid_extensions(&self) -> &[SolidExtension] {
        self.solid
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn solid_failed(&self) -> bool {
        matches!(self.solid, Some(Err(())))
    }

    /// Whether the catalogue or the installed packages are being read.
    pub(crate) fn reading(&self) -> bool {
        self.cataloguing.is_some() || self.listing.is_some() || self.solid_read.is_some()
    }

    /// The catalogue's packages, empty until it is read.
    pub(crate) fn offered(&self) -> &[Package] {
        match &self.catalogue {
            Catalogue::Listed(packages) => packages,
            _ => &[],
        }
    }

    /// One change at a time: its outcome is settled in `poll`.
    fn change<F>(
        &mut self,
        wake: &codenomad_client::Wake,
        after: After,
        run: impl FnOnce(Backend) -> F,
    ) where
        F: std::future::Future<Output = Mutation> + platform::TaskBound + 'static,
    {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !self.can_review() {
            return;
        }
        self.error = None;
        let ((send, receive), wake, work) = (bounded(1), wake.clone(), run(backend));
        platform::spawn(async move {
            let _ = send.send(work.await).await;
            wake();
        });
        self.changing = Some((after, receive));
    }

    /// Shows or hides an installed package's tab: an enabled package runs its panel.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_enabled(
        &mut self,
        package: &Package,
        enabled: bool,
        wake: &codenomad_client::Wake,
    ) {
        let (id, digest) = (package.id.clone(), package.digest.clone());
        self.change(wake, After::Nothing, |backend| async move {
            backend
                .change_panel_script(&id, &digest, Some(enabled))
                .await
                .map_err(|_| "panelExtensions.error")
        });
    }

    /// Opens the catalogue package's review, where its permissions are read before installing.
    pub(crate) fn review(&mut self, package: Package) {
        if self.can_review() {
            self.review_package(package, ReviewSource::Catalogue);
        }
    }

    pub(crate) fn review_solid(&mut self, solid: SolidExtension, package: Package) {
        if self.can_review()
            && !self.packages.iter().any(|row| row.id == solid.id)
            && self
                .solid_extensions()
                .iter()
                .any(|row| row.id == solid.id && row.digest == solid.digest)
            && solid.equivalent(&package)
            && self.offered().contains(&package)
        {
            self.review_package(package, ReviewSource::Solid(solid));
        }
    }

    fn review_package(&mut self, package: Package, source: ReviewSource) {
        self.close_review();
        self.error = None;
        self.replaces = self
            .packages
            .iter()
            .find(|installed| installed.id == package.id)
            .cloned();
        (self.reviewed, self.removal) = (Some(package), None);
        self.review_source = Some(source);
    }

    pub(crate) fn close_review(&mut self) {
        (self.reviewed, self.replaces) = (None, None);
        self.review_source = None;
        (self.trusted, self.details_open) = (false, false);
    }

    /// Forgets what was being decided: a review or a removal does not survive its section
    /// being closed.
    pub(crate) fn forget_pending(&mut self) {
        self.close_review();
        self.removal = None;
        self.import = import::Import::default();
    }

    /// Installs the reviewed package once its author is trusted. It starts disabled.
    pub(crate) fn install(&mut self, wake: &codenomad_client::Wake) {
        let Some(package) = self.reviewed.clone().filter(|_| self.trusted) else {
            return;
        };
        let Some(source) = self.review_source.clone() else {
            return;
        };
        let replaces = self.replaces.as_ref().map(|package| package.digest.clone());
        self.change(wake, After::CloseReview, |backend| async move {
            match source {
                ReviewSource::Catalogue => backend
                    .install_panel_script(&package, replaces.as_deref())
                    .await
                    .map_err(|_| "panelExtensions.error"),
                ReviewSource::Solid(solid) => backend
                    .install_solid_panel_script(&package, &solid)
                    .await
                    .map_err(|_| "panelExtensions.error"),
                ReviewSource::Zip(bytes) => backend
                    .install_panel_script_zip(&bytes, &package, replaces.as_deref())
                    .await
                    .map_err(|error| {
                        if error == codenomad_client::panel_scripts::ZipError::TooLarge {
                            "panelExtensions.error"
                        } else {
                            import::error_key(error)
                        }
                    }),
            }
        });
    }

    /// Asks before removing: `remove` acts on the package named here.
    pub(crate) fn ask_removal(&mut self, package: &Package) {
        self.removal = Some((package.id.clone(), package.digest.clone()));
    }

    pub(crate) fn remove(&mut self, wake: &codenomad_client::Wake) {
        let Some((id, digest)) = self.removal.clone() else {
            return;
        };
        self.change(wake, After::CloseRemoval, |backend| async move {
            backend
                .change_panel_script(&id, &digest, None)
                .await
                .map_err(|_| "panelExtensions.error")
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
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
    if let crate::Screen::Launcher(launcher) = &s.screen {
        s.panel_scripts.attach(launcher.project_backend().as_ref());
    }
    let ready_to_list = s.shell.visible(1)
        && !crate::shell::launcher_replaces_project(s)
        && (s.conversation_stream_connected
            || (s.loading_from_connected_workspace && !s.stream_offline)
            || s.screen
                .launcher()
                .is_some_and(|launcher| !launcher.authentication_required));
    let mut changed = false;
    let customizing = s.status_services.customize.popover_open;
    let host = &mut *s.panel_scripts;
    if !customizing {
        host.section_open = false;
    }
    if !host.section_open {
        host.forget_pending();
        host.invalidate_solid();
    }
    if ready_to_list && !host.list_demanded {
        host.revalidate();
    }
    host.list_demanded = ready_to_list;
    #[cfg(not(target_arch = "wasm32"))]
    let session = host
        .backend
        .as_ref()
        .map(|backend| backend.session.clone())
        .filter(|session| !session.is_empty());
    #[cfg(not(target_arch = "wasm32"))]
    let followed = *host.session.borrow() != session;
    #[cfg(not(target_arch = "wasm32"))]
    if followed {
        *host.session.borrow_mut() = session.clone();
    }
    if let Some(listed) = host.listing.as_ref().and_then(settled) {
        host.listing = None;
        if host.listed {
            host.list_failed = !matches!(listed, Some(Ok(_)));
            if matches!(&listed, Some(Err(error)) if transient_inventory_error(error)) {
                host.list_retry_at = Some(now + RETRY_DELAY_SECS);
            }
            if let Some(Ok(packages)) = listed {
                host.list_retry_at = None;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    host.failed_loads.clear();
                    host.panels.retain(|id, running| {
                        packages.iter().any(|package| {
                            package.enabled && &package.id == id && package.digest == running.digest
                        })
                    });
                    if host.active.as_ref().is_some_and(|id| {
                        !packages
                            .iter()
                            .any(|package| package.enabled && &package.id == id)
                    }) {
                        host.active = None;
                    }
                }
                host.packages = packages;
            }
            changed = true;
        }
    }
    if let Some(listed) = host.cataloguing.as_ref().and_then(settled) {
        host.cataloguing = None;
        host.catalogue = match listed {
            Some(Ok(packages)) => Catalogue::Listed(packages),
            _ => Catalogue::Failed,
        };
        changed = true;
    }
    if let Some(done) = host
        .changing
        .as_ref()
        .and_then(|(_, receive)| settled(receive))
    {
        let done = done.unwrap_or(Err("panelExtensions.error"));
        let after = host.changing.take().map(|(after, _)| after);
        host.error = done.err();
        match after {
            Some(After::CloseReview) if done == Err("panelExtensions.zip.conflict") => {
                host.close_review();
            }
            Some(After::CloseReview) if done.is_ok() => {
                host.close_review();
                host.query = rune::edit::TextEdit::default();
            }
            Some(After::CloseRemoval) if done.is_ok() => host.removal = None,
            _ => {}
        }
        host.revalidate();
        host.list(&wake);
        changed = true;
    }
    if let Some((stale, result)) = host
        .solid_read
        .as_ref()
        .and_then(|(stale, rx)| Some((*stale, settled(rx)?)))
    {
        host.solid_read = None;
        if !stale {
            host.solid = Some(result.unwrap_or(Err(())));
        }
        changed = true;
    }
    if customizing && host.section_open && ready_to_list {
        if host.solid.is_none() && host.solid_read.is_none() && host.can_review() {
            host.read_solid(&wake);
            changed = true;
        }
        changed |= import::settle(host);
    }
    if ready_to_list && host.backend.is_some() && host.listing.is_none() && host.changing.is_none()
    {
        if !host.listed || host.list_retry_at.is_some_and(|due| now >= due) {
            host.list(&wake);
        } else if let Some(due) = host.list_retry_at {
            tx.wake_at(due);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        changed |= poll_panels(s, session, followed, now, tx);
    }
    changed
}

#[cfg(not(target_arch = "wasm32"))]
fn poll_panels(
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
            Some((
                id.clone(),
                digest.clone(),
                settled(receive)?.unwrap_or(Err(())),
            ))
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
                // A source refusal can race an enable/disable, even at the same digest.
                let due = *host.list_retry_at.get_or_insert(now + RETRY_DELAY_SECS);
                if host.list_demanded {
                    tx.wake_at(due);
                }
                changed = true;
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
                crate::launcher::choose_mission_conversation(s, session, None, None, tx)
            }
        }
        changed = true;
    }
    changed
}

/// The active panel, when a script covers the right panel's own tabs.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn view(s: &State) -> Option<El> {
    let running = s.panel_scripts.active_panel()?;
    Some(
        running
            .panel
            .script()
            .render_uncached::<State>("render", rune_theme_codenomad::layout::dark()),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::{Http, Request as HttpRequest, wait};
    use codenomad_client::transport::{Event, WorkspaceEvent};
    use serde_json::{Value, json};

    fn frame(s: &mut State) {
        let mut tx = Tx::default();
        crate::chat::events::poll_chat(s, 64);
        crate::workspace::poll(s, 1.0, &mut tx);
        poll(s, 1.0, &mut tx);
    }

    async fn settle_listing(s: &mut State, http: &Http) {
        reply_to_listing(s, http.accept().await, 200, serde_json::json!([])).await;
    }

    async fn reply_to_listing(
        s: &mut State,
        request: HttpRequest,
        status: u16,
        rows: serde_json::Value,
    ) {
        assert!(request.header.starts_with("GET /api/panel-scripts "));
        let pending = s.panel_scripts.listing.as_ref().unwrap().clone();
        request.reply(status, rows).await;
        wait(async {
            while pending.is_empty() && !pending.is_closed() {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        frame(s);
    }

    fn ready(http: &Http) -> State {
        let mut s = crate::init();
        s.workspace = Some(crate::workspace::Ui::new());
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
        };
        s.conversation_stream_connected = true;
        s.panel_scripts.attach(Some(&http.backend));
        if !s.shell.visible(1) {
            crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
        }
        s
    }

    fn package_row() -> Value {
        json!({
            "manifest": {
                "id":"test.design", "name":"Design", "version":"1.0.0", "author":"Example",
                "license":"MIT", "repository":"https://github.com/example/design",
                "apiVersion":1, "permissions":["session.context","panel.preferences"],
            },
            "digest":"reviewed",
        })
    }

    async fn until(s: &mut State, ready: impl Fn(&Host) -> bool) {
        wait(async {
            while !ready(&s.panel_scripts) {
                frame(s);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
    }

    #[test]
    fn a_project_without_a_conversation_can_import_and_scope_changes_cancel_its_picker() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = ready(&http);
            s.conversation_stream_connected = false;
            s.panel_scripts.attach(None);
            let mut launcher = crate::launcher::Launcher::fixture();
            let mut connection = http.backend.clone();
            connection.workspace.clear();
            connection.session.clear();
            launcher.connection = Some(connection);
            launcher.authentication_required = false;
            launcher.project = Some(codenomad_client::catalog::Project {
                id: http.backend.workspace.clone(),
                path: "/project".into(),
                temporary: false,
            });
            s.screen = crate::Screen::Launcher(Box::new(launcher));
            poll(&mut s, 1.0, &mut Tx::default());
            settle_listing(&mut s, &http).await;
            assert!(s.panel_scripts.can_review());
            assert!(
                s.panel_scripts
                    .backend
                    .as_ref()
                    .is_some_and(|backend| backend.session.is_empty())
            );
            s.status_services.customize.popover_open = true;
            s.panel_scripts.section_open = true;
            choose_zip(&mut s, &mut Tx::default());
            assert!(s.panel_scripts.busy());
            s.renew_scope();
            assert!(s.panel_scripts.can_review());
        });
    }

    #[test]
    fn zip_import_requires_a_current_review_and_explicit_trust() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = ready(&http);
            frame(&mut s);
            let mut installed = package_row();
            installed["manifest"]["name"] = json!("Installed Design");
            installed["digest"] = json!("observed");
            reply_to_listing(&mut s, http.accept().await, 200, json!([installed])).await;
            s.status_services.customize.popover_open = true;
            s.panel_scripts.section_open = true;
            s.panel_scripts.solid = Some(Ok(Vec::new()));
            let selected =
                || rune::file_dialog::FileHandle::from_bytes("panel.zip", b"ZIP".to_vec());
            let oversized = rune::file_dialog::FileHandle::from_bytes(
                "oversized.zip",
                vec![0; codenomad_client::panel_scripts::ZIP_BYTES + 1],
            );
            import::inspect(&mut s.panel_scripts, oversized, &s.wake);
            until(&mut s, |host| !host.busy()).await;
            assert_eq!(
                s.panel_scripts.error(),
                Some("panelExtensions.zip.tooLarge")
            );
            http.quiet().await;
            import::inspect(&mut s.panel_scripts, selected(), &s.wake);
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with("POST /api/panel-scripts/inspect ")
            );
            assert_eq!(request.body, json!({"archiveBase64":"WklQ"}));
            request
                .reply(400, json!({"error":"panel-extension-manifest"}))
                .await;
            until(&mut s, |host| !host.busy()).await;
            assert_eq!(
                s.panel_scripts.error(),
                Some("panelExtensions.zip.manifest")
            );
            s.panel_scripts.install(&s.wake);
            http.quiet().await;

            import::inspect(&mut s.panel_scripts, selected(), &s.wake);
            let stale = http.accept().await;
            s.panel_scripts.forget_pending();
            stale.reply(200, package_row()).await;
            frame(&mut s);
            assert!(s.panel_scripts.reviewed.is_none());

            import::inspect(&mut s.panel_scripts, selected(), &s.wake);
            http.accept().await.reply(200, package_row()).await;
            until(&mut s, |host| host.reviewed.is_some()).await;
            assert_eq!(
                s.panel_scripts.replaces.as_ref().unwrap().name,
                "Installed Design"
            );
            assert_eq!(
                s.panel_scripts.reviewed.as_ref().unwrap().permissions,
                ["session.context", "panel.preferences"]
            );
            s.panel_scripts.install(&s.wake);
            http.quiet().await;
            s.panel_scripts.trusted = true;
            s.panel_scripts.install(&s.wake);
            let request = http.accept().await;
            assert!(request.header.starts_with("POST /api/panel-scripts "));
            assert_eq!(
                request.body,
                json!({
                    "archiveBase64":"WklQ", "digest":"reviewed", "installed":"observed", "acknowledged":true,
                })
            );
            request.reply(200, json!({"installed":true})).await;
            until(&mut s, |host| host.reviewed.is_none()).await;
            reply_to_listing(&mut s, http.accept().await, 200, json!([package_row()])).await;
            assert!(!s.panel_scripts.installed()[0].enabled);
        });
    }

    #[test]
    fn solid_continuity_only_reviews_the_available_counterpart() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = ready(&http);
            frame(&mut s);
            settle_listing(&mut s, &http).await;
            s.status_services.customize.popover_open = true;
            s.panel_scripts.open_section(&s.wake);
            let catalog = http.accept().await;
            assert!(
                catalog
                    .header
                    .starts_with("GET /api/panel-scripts/catalog ")
            );
            catalog.reply(200, json!([package_row()])).await;
            frame(&mut s);
            let solid = http.accept().await;
            assert!(solid.header.starts_with("GET /api/panel-scripts/solid "));
            solid.reply(200, json!([
                {"id":"test.design","name":"Design","version":"2.0.0","repository":"https://github.com/example/design","digest":"legacy"},
                {"id":"test.other","name":"Other","version":"2.0.0","repository":"https://github.com/example/other","digest":"other"},
            ])).await;
            until(&mut s, |host| !host.reading()).await;
            let rows = s.panel_scripts.solid_extensions().to_vec();
            let offered = s.panel_scripts.offered()[0].clone();
            s.panel_scripts
                .review_solid(rows[1].clone(), offered.clone());
            assert!(s.panel_scripts.reviewed.is_none());
            s.panel_scripts.review_solid(rows[0].clone(), offered);
            assert_eq!(s.panel_scripts.reviewed.as_ref().unwrap().id, "test.design");
            s.panel_scripts.install(&s.wake);
            http.quiet().await;
            s.panel_scripts.trusted = true;
            s.panel_scripts.install(&s.wake);
            let install = http.accept().await;
            assert!(
                install
                    .header
                    .starts_with("POST /api/panel-scripts/catalog/install ")
            );
            assert_eq!(install.body["solidDigest"], "legacy");
            assert_eq!(install.body["manifest"], package_row()["manifest"]);
            assert_eq!(install.body["digest"], "reviewed");
            assert_eq!(install.body["acknowledged"], true);
            assert!(install.body["installed"].is_null());
            install.reply(200, json!({"installed":true})).await;
            until(&mut s, |host| host.reviewed.is_none()).await;
            reply_to_listing(&mut s, http.accept().await, 200, json!([package_row()])).await;
            let refreshed = http.accept().await;
            assert!(
                refreshed
                    .header
                    .starts_with("GET /api/panel-scripts/solid ")
            );
            refreshed.reply(200, json!([{
                "id":"test.other","name":"Other","version":"2.0.0","repository":"https://github.com/example/other","digest":"other",
            }])).await;
            until(&mut s, |host| !host.reading()).await;
            assert_eq!(s.panel_scripts.solid_extensions()[0].id, "test.other");
        });
    }

    #[test]
    fn quiet_panel_lists_only_on_demand_and_invalidations() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = ready(&http);
            let (events, incoming) = bounded(1);
            s.incoming = Some(incoming);
            assert!(s.shell.visible(1));
            frame(&mut s);
            let unavailable = http.accept().await;
            assert!(unavailable.header.starts_with("GET /api/panel-scripts "));
            unavailable
                .send(
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n",
                    b"[",
                )
                .await;
            reply_to_listing(&mut s, http.accept().await, 503, serde_json::json!({})).await;
            http.quiet().await;
            let retry = s
                .panel_scripts
                .list_retry_at
                .expect("503 schedules recovery");
            poll(&mut s, retry, &mut Tx::default());
            settle_listing(&mut s, &http).await;
            assert!(s.panel_scripts.error().is_none());
            for _ in 0..8 {
                frame(&mut s);
            }
            assert!(s.panel_scripts.listing.is_none());
            http.quiet().await;

            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            let stale = http.accept().await;
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            http.quiet().await;
            reply_to_listing(&mut s, stale, 200, serde_json::json!([])).await;
            settle_listing(&mut s, &http).await;

            let (saved, pending) = bounded(1);
            s.panel_scripts
                .change(&s.wake, After::Nothing, move |_| async move {
                    pending
                        .recv()
                        .await
                        .map_err(|_| "panelExtensions.error")
                        .map(|_: bool| ())
                });
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            http.quiet().await;
            saved.try_send(true).unwrap();
            wait(async {
                while s.panel_scripts.changing.is_some() {
                    frame(&mut s);
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            })
            .await;
            settle_listing(&mut s, &http).await;

            events.try_send(Event::ConnectionLost).unwrap();
            frame(&mut s);
            http.quiet().await;
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            settle_listing(&mut s, &http).await;
            events.try_send(Event::AgentHint(true)).unwrap();
            frame(&mut s);
            settle_listing(&mut s, &http).await;
            frame(&mut s);
            http.quiet().await;

            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            let package = serde_json::json!([{
                "manifest": {"id": "test.retry", "name": "Retry", "version": "1.0", "permissions": []},
                "digest": "fixture",
                "enabled": true
            }]);
            reply_to_listing(&mut s, http.accept().await, 200, package.clone()).await;
            let old_sources = http.accept().await;
            assert!(
                old_sources
                    .header
                    .starts_with("GET /api/panel-scripts/test.retry/sources?")
            );
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            reply_to_listing(&mut s, http.accept().await, 200, package.clone()).await;
            old_sources.reply(403, serde_json::json!({})).await;
            wait(async {
                while s.panel_scripts.list_retry_at.is_none() {
                    frame(&mut s);
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            })
            .await;
            let retry = s.panel_scripts.list_retry_at.unwrap();
            poll(&mut s, retry, &mut Tx::default());
            reply_to_listing(&mut s, http.accept().await, 200, package).await;
            assert!(
                http.accept()
                    .await
                    .header
                    .starts_with("GET /api/panel-scripts/test.retry/sources?")
            );
        });
    }

    #[test]
    fn same_project_conversation_switch_reuses_listing_while_project_change_and_refresh_revalidate()
    {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = ready(&http);
            let (events, incoming) = bounded(4);
            s.incoming = Some(incoming);
            frame(&mut s);
            let installed = json!([package_row()]);
            reply_to_listing(&mut s, http.accept().await, 200, installed.clone()).await;
            assert_eq!(s.panel_scripts.installed().len(), 1);
            assert_eq!(s.panel_scripts.installed()[0].id, "test.design");
            http.quiet().await;

            // Switching conversations in the same project (with launcher) through the real
            // `Event::AgentHint(true)` stream-connect path keeps the already-listed catalogue.
            let mut next_session = http.backend.clone();
            next_session.session = "session-2".into();
            s.loading_from_connected_workspace = true;
            s.conversation_stream_connected = false;
            s.panel_scripts.attach(Some(&next_session));
            frame(&mut s);
            s.panel_scripts.bind(Some(&next_session));
            events.try_send(Event::AgentHint(true)).unwrap();
            for _ in 0..4 {
                frame(&mut s);
            }
            assert!(s.conversation_stream_connected);
            assert_eq!(s.panel_scripts.installed().len(), 1);
            http.quiet().await;

            // Switching conversations in the same connected workspace without a launcher also keeps
            // demand steady across the transient stream handoff and real `AgentHint(true)`.
            s.screen = crate::Screen::Chat { launcher: None };
            let mut third_session = http.backend.clone();
            third_session.session = "session-3".into();
            s.loading_from_connected_workspace = true;
            s.conversation_stream_connected = false;
            s.panel_scripts.attach(Some(&third_session));
            frame(&mut s);
            s.panel_scripts.bind(Some(&third_session));
            events.try_send(Event::AgentHint(true)).unwrap();
            for _ in 0..4 {
                frame(&mut s);
            }
            assert!(s.conversation_stream_connected);
            assert_eq!(s.panel_scripts.installed().len(), 1);
            http.quiet().await;

            // A real disconnect while a listing is in flight must fence the pre-disconnect reply
            // even if `Event::Preferences` sets `conversation_stream_connected` before
            // `Event::AgentHint(true)` arrives.
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            let pre_disconnect = http.accept().await;
            events.try_send(Event::ConnectionLost).unwrap();
            frame(&mut s);
            events
                .try_send(Event::Preferences(
                    codenomad_client::settings::Owner::Config,
                ))
                .unwrap();
            events.try_send(Event::AgentHint(true)).unwrap();
            frame(&mut s);
            let mut post_reconnect_row = package_row();
            post_reconnect_row["digest"] = json!("after-reconnect");
            reply_to_listing(&mut s, pre_disconnect, 200, json!([])).await;
            assert_eq!(s.panel_scripts.installed().len(), 1);
            reply_to_listing(
                &mut s,
                http.accept().await,
                200,
                json!([post_reconnect_row]),
            )
            .await;
            assert_eq!(s.panel_scripts.installed()[0].digest, "after-reconnect");
            http.quiet().await;

            // Even with an authenticated launcher where `ConnectionLost` + `Preferences` +
            // `AgentHint(true)` drain in one frame while the panel is hidden, reopening the panel
            // fences the pre-disconnect in-flight reply and fetches fresh inventory.
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
            };
            events
                .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
                .unwrap();
            frame(&mut s);
            let hidden_pre_disconnect = http.accept().await;
            crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
            frame(&mut s);
            events.try_send(Event::ConnectionLost).unwrap();
            events
                .try_send(Event::Preferences(
                    codenomad_client::settings::Owner::Config,
                ))
                .unwrap();
            events.try_send(Event::AgentHint(true)).unwrap();
            frame(&mut s);
            crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
            frame(&mut s);
            reply_to_listing(&mut s, hidden_pre_disconnect, 200, json!([])).await;
            assert_eq!(s.panel_scripts.installed()[0].digest, "after-reconnect");
            reply_to_listing(&mut s, http.accept().await, 200, installed.clone()).await;
            assert_eq!(s.panel_scripts.installed()[0].digest, "reviewed");
            http.quiet().await;

            // Explicit refresh revalidates both the installed inventory and the online catalogue.
            s.panel_scripts.refresh(&s.wake);
            let mut seen_list = false;
            let mut seen_catalog = false;
            for _ in 0..2 {
                let request = http.accept().await;
                if request.header.starts_with("GET /api/panel-scripts ") {
                    seen_list = true;
                    reply_to_listing(&mut s, request, 200, installed.clone()).await;
                } else {
                    assert!(
                        request
                            .header
                            .starts_with("GET /api/panel-scripts/catalog ")
                    );
                    seen_catalog = true;
                    request.reply(200, json!([])).await;
                }
            }
            assert!(seen_list && seen_catalog);
            until(&mut s, |host| !host.reading()).await;
            http.quiet().await;

            // A mutation revalidates immediately after settling.
            let target = s.panel_scripts.installed()[0].clone();
            s.panel_scripts.set_enabled(&target, true, &s.wake);
            let mutate = http.accept().await;
            assert!(
                mutate
                    .header
                    .starts_with("PATCH /api/panel-scripts/test.design ")
            );
            mutate.reply(200, json!({"ok": true})).await;
            until(&mut s, |host| host.changing.is_none()).await;
            reply_to_listing(&mut s, http.accept().await, 200, installed).await;
            http.quiet().await;

            // Changing project/workspace clears the prior listing and fetches once for the new one.
            let mut other_project = http.backend.clone();
            other_project.workspace = "workspace-other".into();
            other_project.session = "session-other".into();
            s.panel_scripts.attach(Some(&other_project));
            assert!(s.panel_scripts.installed().is_empty());
            frame(&mut s);
            settle_listing(&mut s, &http).await;
            for _ in 0..4 {
                frame(&mut s);
            }
            http.quiet().await;
        });
    }
}
