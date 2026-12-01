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
const RETRY_DELAY_SECS: f64 = 4.0;

fn transient_read_failure(error: &crate::history::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_none_or(|status| status.is_server_error() || matches!(status.as_u16(), 408 | 429))
}

async fn retry_read<T, F>(read: impl Fn() -> F) -> crate::history::Result<T>
where
    F: std::future::Future<Output = crate::history::Result<T>>,
{
    let result = read().await;
    if result.as_ref().is_err_and(transient_read_failure) {
        platform::sleep(std::time::Duration::from_millis(250)).await;
        return read().await;
    }
    result
}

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
    changing: Option<(After, Receiver<bool>)>,
    loading: HashMap<String, (String, Receiver<Modules>)>,
    failed_loads: HashMap<String, String>,
    panels: HashMap<String, Running>,
    session: Rc<RefCell<Option<String>>>,
    /// The package whose panel covers the right panel's own tabs.
    pub(crate) active: Option<String>,
    pub(crate) section_open: bool,
    /// What the Extensions section's search field holds.
    pub(crate) query: rune::edit::TextEdit,
    /// The catalogue package whose permissions are being read before installing.
    pub(crate) reviewed: Option<Package>,
    /// The digest installed under the reviewed package's id when its review opened.
    replaces: Option<String>,
    /// Whether the review shows the package's repository and digest.
    pub(crate) details_open: bool,
    pub(crate) trusted: bool,
    /// The installed package, by id and digest, whose removal awaits confirmation.
    pub(crate) removal: Option<(String, String)>,
    /// The last change was refused or did not reach the backend.
    failed: bool,
}

/// What closes once a change has succeeded.
enum After {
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
    fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

    pub(crate) fn covers_status(&self) -> bool {
        self.active_panel().is_some()
    }

    /// The installed packages whose panels run.
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
    }

    pub(crate) fn installed(&self) -> &[Package] {
        &self.packages
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed || self.list_failed || !self.failed_loads.is_empty()
    }

    /// A change is under way, or the installed packages are being read: until they are known
    /// again, nothing else may change.
    pub(crate) fn busy(&self) -> bool {
        self.changing.is_some() || self.listing.is_some()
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
    pub(crate) fn bind(&mut self, backend: Option<&Backend>, _wake: &codenomad_client::Wake) {
        self.attach(backend);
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
        if self.section_open && matches!(self.catalogue, Catalogue::Unread | Catalogue::Failed) {
            self.read_catalogue(wake);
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
        self.failed = false;
        self.list(wake);
        self.read_catalogue(wake);
    }

    /// Whether the catalogue or the installed packages are being read.
    pub(crate) fn reading(&self) -> bool {
        self.cataloguing.is_some() || self.listing.is_some()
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
        F: std::future::Future<Output = bool> + Send + 'static,
    {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.busy() {
            return;
        }
        self.failed = false;
        let ((send, receive), wake, work) = (bounded(1), wake.clone(), run(backend));
        platform::spawn(async move {
            let _ = send.send(work.await).await;
            wake();
        });
        self.changing = Some((after, receive));
    }

    /// Shows or hides an installed package's tab: an enabled package runs its panel.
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
                .is_ok()
        });
    }

    /// Opens the catalogue package's review, where its permissions are read before installing.
    pub(crate) fn review(&mut self, package: Package) {
        self.close_review();
        self.replaces = self
            .packages
            .iter()
            .find(|installed| installed.id == package.id)
            .map(|installed| installed.digest.clone());
        (self.reviewed, self.removal) = (Some(package), None);
    }

    pub(crate) fn close_review(&mut self) {
        (self.reviewed, self.replaces) = (None, None);
        (self.trusted, self.details_open) = (false, false);
    }

    /// Forgets what was being decided: a review or a removal does not survive its section
    /// being closed.
    fn forget_pending(&mut self) {
        self.close_review();
        self.removal = None;
    }

    /// Installs the reviewed package once its author is trusted. It starts disabled.
    pub(crate) fn install(&mut self, wake: &codenomad_client::Wake) {
        let Some(package) = self.reviewed.clone().filter(|_| self.trusted) else {
            return;
        };
        let replaces = self.replaces.clone();
        self.change(wake, After::CloseReview, |backend| async move {
            backend
                .install_panel_script(&package, replaces.as_deref())
                .await
                .is_ok()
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
                .is_ok()
        });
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
    let customizing = s.status_services.customize.popover_open;
    let host = &mut *s.panel_scripts;
    if !(customizing && host.section_open) {
        host.forget_pending();
    }
    if ready_to_list && !host.list_demanded {
        host.revalidate();
    }
    host.list_demanded = ready_to_list;
    let session = host
        .backend
        .as_ref()
        .map(|backend| backend.session.clone())
        .filter(|session| !session.is_empty());
    let followed = *host.session.borrow() != session;
    if followed {
        *host.session.borrow_mut() = session.clone();
    }
    if let Some(listed) = host.listing.as_ref().and_then(settled) {
        host.listing = None;
        if host.listed {
            host.list_failed = !matches!(listed, Some(Ok(_)));
            if matches!(&listed, Some(Err(error)) if transient_read_failure(error)) {
                host.list_retry_at = Some(now + RETRY_DELAY_SECS);
            }
            if let Some(Ok(packages)) = listed {
                host.list_retry_at = None;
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
        let done = done == Some(true);
        let after = host.changing.take().map(|(after, _)| after);
        host.failed = !done;
        match after {
            Some(After::CloseReview) if done => {
                host.close_review();
                host.query = rune::edit::TextEdit::default();
            }
            Some(After::CloseRemoval) if done => host.removal = None,
            _ => {}
        }
        host.list(&wake);
        changed = true;
    }
    if ready_to_list && host.backend.is_some() && host.listing.is_none() && host.changing.is_none()
    {
        if !host.listed || host.list_retry_at.is_some_and(|due| now >= due) {
            host.list(&wake);
        } else if let Some(due) = host.list_retry_at {
            tx.wake_at(due);
        }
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
                if ready_to_list {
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
mod tests {
    use super::*;
    use crate::files::test_http::{Http, Request as HttpRequest, wait};
    use codenomad_client::transport::{Event, WorkspaceEvent};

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

    #[test]
    fn quiet_panel_lists_only_on_demand_and_invalidations() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.workspace = Some(crate::workspace::Ui::new());
            s.screen = crate::Screen::Chat {
                launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
            };
            let (events, incoming) = bounded(1);
            s.incoming = Some(incoming);
            s.conversation_stream_connected = true;
            s.panel_scripts.attach(Some(&http.backend));
            if !s.shell.visible(1) {
                crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
            }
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
            assert!(!s.panel_scripts.failed());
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
                    pending.recv().await == Ok(true)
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
}
