use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use codenomad_client::{bounded, panel_scripts::Package};
use codenomad_panel_script::{
    Completer, Context, Data, Method, Panel, Permission, Services, Sources, data,
};
use rune::{El, ImageCache, Tx};

use super::{Host, RETRY_DELAY_SECS, settled};
use crate::{State, backend::Backend, platform, strings};

pub(super) type Modules = std::result::Result<Vec<(String, String)>, ()>;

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

pub(super) struct Running {
    pub(super) digest: String,
    panel: Panel,
    lent: Rc<Lent>,
}

impl Host {
    pub(super) fn active_panel(&self) -> Option<&Running> {
        self.panels.get(self.active.as_ref()?)
    }

    /// The installed packages whose panels run.
    pub(crate) fn enabled(&self) -> impl Iterator<Item = &Package> {
        self.packages
            .iter()
            .filter(|package| package.enabled && self.panels.contains_key(&package.id))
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
