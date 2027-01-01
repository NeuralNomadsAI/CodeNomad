//! The server Settings is about: the one of the tab it was opened from, until a picker says
//! otherwise, and the preferences of that server for the pages without a server of their own
//! (General, Advanced, Voice, Missions).
use super::{
    Preferences,
    memory::{ServerPrefs, editor::Editor},
    opencode::remote::{ServerPicker, ServersSupport, State, Target},
    providers,
};
use crate::backend::Backend;
use codenomad_client::settings::servers::RemoteAdmissionError;
use rune::{El, Waker};
use std::{cell::RefCell, rc::Rc};

/// What each picker shows, kept across the window's sections and reopenings.
#[derive(Default)]
pub(in crate::settings) struct Choices {
    /// The project Settings was last opened from, and its server.
    tab: Option<(Option<String>, Target)>,
    picked: Vec<(&'static str, Target)>,
}

/// Records the tab Settings is opened from.
pub(in crate::settings) fn opened(s: &crate::State) {
    let launcher = s.screen.launcher().filter(|l| l.project.is_some());
    let server = launcher
        .and_then(|l| l.saved_server.as_ref())
        .map_or(Target::Local, |server| {
            Target::Remote(server.profile.id.clone())
        });
    let project = launcher.and_then(|l| l.project.as_ref().map(|p| p.id.clone()));
    s.settings
        .shared
        .borrow_mut()
        .server_choices
        .opened_from(project, server);
}

impl Choices {
    /// Opening from another tab drops what was picked.
    pub(in crate::settings) fn opened_from(&mut self, project: Option<String>, server: Target) {
        let tab = Some((project, server));
        if self.tab != tab {
            self.tab = tab;
            self.picked.clear();
        }
    }

    pub(in crate::settings) fn tab_server(&self) -> Target {
        self.tab
            .as_ref()
            .map_or(Target::Local, |(_, server)| server.clone())
    }

    /// The tab's project connection, unless these preferences are another server's. It borrows
    /// that field alone, so that a page can write its own state while it reads the project.
    pub(in crate::settings) fn project<'a>(
        &self,
        connection: &'a Option<providers::Target>,
    ) -> Option<&'a providers::Target> {
        connection
            .as_ref()
            .filter(|_| self.tab_server() == Target::Local)
    }

    pub(in crate::settings) fn wanted(&self, key: &str) -> Target {
        self.picked
            .iter()
            .find(|(picked, _)| *picked == key)
            .map_or_else(|| self.tab_server(), |(_, server)| server.clone())
    }

    pub(in crate::settings) fn pick(&mut self, key: &'static str, server: Target) {
        self.forget(key);
        self.picked.push((key, server));
    }

    /// An action about the tab's server overrides what was picked there.
    pub(in crate::settings) fn forget(&mut self, key: &str) {
        self.picked.retain(|(picked, _)| *picked != key);
    }
}

/// The preferences of one saved server. They stay until Settings goes, so that a write started
/// for a server ends there whatever the picker shows next.
pub(in crate::settings) struct ServerPreferences {
    profile: String,
    prefs: Rc<RefCell<Preferences>>,
}

impl Preferences {
    pub(in crate::settings) fn destination(&mut self, profile: &str) -> Rc<RefCell<Preferences>> {
        if let Some(found) = self.destinations.iter().find(|d| d.profile == profile) {
            return found.prefs.clone();
        }
        let prefs = Rc::new(RefCell::new(Preferences::default()));
        self.destinations.push(ServerPreferences {
            profile: profile.to_owned(),
            prefs: prefs.clone(),
        });
        prefs
    }

    pub(in crate::settings) fn poll_destinations(&mut self) -> bool {
        // A page, a draft or a tidy run holds its server's preferences; otherwise only a write
        // without its answer keeps them.
        self.destinations.retain(|destination| {
            Rc::strong_count(&destination.prefs) > 1 || destination.prefs.borrow().awaits_answer()
        });
        let mut changed = false;
        let mut voice = false;
        for destination in &self.destinations {
            let mut prefs = destination.prefs.borrow_mut();
            prefs.main_wake = self.main_wake.clone();
            prefs.window_wake = self.window_wake.clone();
            let epoch = prefs.voice_capabilities_change_epoch();
            changed |= prefs.poll();
            // Previews follow this computer's sidecars only.
            prefs.take_sidecar_preview_events();
            voice |= epoch != prefs.voice_capabilities_change_epoch();
        }
        // The composer reads this computer's copy of the epoch.
        if voice {
            self.bump_voice_capabilities_change_epoch();
        }
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// Settings no longer shows any saved server's pages.
    pub(in crate::settings) fn leave_destinations(&self) {
        for destination in &self.destinations {
            let mut prefs = destination.prefs.borrow_mut();
            prefs.leave_server();
            prefs.memory.show(false);
        }
    }

    pub(in crate::settings) fn leave_server(&mut self) {
        self.show_environment(false);
        self.show_speech(false);
        self.hide_opencode();
        self.unwatch();
    }

    pub(in crate::settings) fn destinations(
        &self,
    ) -> impl Iterator<Item = &Rc<RefCell<Preferences>>> {
        self.destinations.iter().map(|d| &d.prefs)
    }
}

/// Keeps an admitted server's preferences bound to it, watched and read; `None` once its
/// sign-in expired. `prepare` runs between the binding and the first read.
pub(in crate::settings) fn follow_server(
    home: &Preferences,
    prefs: &mut Preferences,
    backend: Backend,
    wake: &Waker,
    prepare: impl FnOnce(&mut Preferences),
) -> Option<bool> {
    prefs.main_wake = home.main_wake.clone();
    prefs.window_wake = home.window_wake.clone();
    let changed = prefs.bind(Some(backend));
    if prefs.observe_authentication_backend().is_some() {
        return None;
    }
    prepare(prefs);
    prefs.watch(wake);
    Some(changed | prefs.poll())
}

/// The picker of the pages without a server of their own.
#[derive(Default)]
pub(in crate::settings) struct ServerSettings {
    picker: State,
    /// The admitted server's preferences.
    bound: Option<Bound>,
}

struct Bound {
    profile: String,
    prefs: Rc<RefCell<Preferences>>,
    /// The opening whose project folder Missions took.
    opening: Option<u64>,
}

/// What a page shows for its server's settings.
pub(in crate::settings) struct Slot {
    /// Absent without a saved server, where the page is this computer's alone.
    pub selector: Option<El>,
    /// The server's preferences, or the card saying why they are not there yet.
    pub prefs: Result<Rc<RefCell<Preferences>>, El>,
}

impl Slot {
    /// Whether the page shows more than this computer's preferences alone.
    pub(in crate::settings) fn split(&self, home: &Rc<RefCell<Preferences>>) -> bool {
        self.selector.is_some() || !matches!(&self.prefs, Ok(prefs) if Rc::ptr_eq(prefs, home))
    }

    /// The picker right above what it governs: the server's part of the page, or why not yet.
    pub(in crate::settings) fn page(
        self,
        view: impl FnOnce(&Rc<RefCell<Preferences>>) -> El,
    ) -> Vec<El> {
        let content = match self.prefs {
            Ok(prefs) => view(&prefs),
            Err(status) => status,
        };
        self.selector.into_iter().chain([content]).collect()
    }
}

impl ServerPicker for ServerSettings {
    const KEY: &'static str = "settings-server";

    fn picker(&mut self) -> &mut State {
        &mut self.picker
    }

    fn choose(&mut self, prefs: &mut Preferences, target: Target) {
        if self.picker.preselect(prefs, target) {
            self.release();
        }
    }

    fn retry(&mut self) {
        self.release();
        self.picker.retry();
    }
}

impl ServerSettings {
    pub(in crate::settings) fn dismiss_picker(&mut self) -> bool {
        self.picker.dismiss_picker()
    }

    fn release(&mut self) {
        if let Some(bound) = self.bound.take() {
            bound.prefs.borrow_mut().leave_server();
        }
    }

    /// The server's preferences, once it is admitted. `None` while this computer is shown, and
    /// until then.
    pub(in crate::settings) fn destination(&self) -> Option<&Rc<RefCell<Preferences>>> {
        self.bound
            .as_ref()
            .filter(|_| !self.picker.is_local())
            .map(|bound| &bound.prefs)
    }

    /// Whose memory General shows; `None` while another server is not there yet.
    pub(in crate::settings) fn memory_server(&self, home: &Preferences) -> Option<ServerPrefs> {
        match self.destination() {
            Some(prefs) => Some(Some(prefs.clone())),
            None => (self.picker.is_local()
                && home.server_choices.wanted(Self::KEY) == Target::Local)
                .then_some(None),
        }
    }

    /// Only the memory General shows is read, and the one an open draft belongs to.
    pub(in crate::settings) fn sync_memory(&self, home: &mut Preferences, editor: &mut Editor) {
        let card = self.memory_server(home);
        let card = card.as_ref().map(|server| server.as_ref().map(Rc::as_ptr));
        // A clean editor leaves with its server; a draft stays with the one it was opened on.
        if editor.shown()
            && !editor.has_unsaved()
            && !editor.busy()
            && card != Some(editor.server().map(Rc::as_ptr))
        {
            editor.close();
        }
        let editing = editor.shown().then(|| editor.server().map(Rc::as_ptr));
        let live = |server: Option<*const _>| card == Some(server) || editing == Some(server);
        let mut appeared = home.memory.park(!live(None));
        let wanted = home.memory.visible;
        #[cfg(not(target_arch = "wasm32"))]
        let seen = home.memory.seen_store();
        for destination in &home.destinations {
            let show = wanted && live(Some(Rc::as_ptr(&destination.prefs)));
            let mut prefs = destination.prefs.borrow_mut();
            #[cfg(not(target_arch = "wasm32"))]
            if seen.is_some() {
                prefs.memory.bind_seen(seen.clone());
            }
            if prefs.memory.visible != show {
                appeared |= prefs.memory.show(show);
            }
        }
        if appeared {
            for wake in [&home.main_wake, &home.window_wake].into_iter().flatten() {
                wake();
            }
        }
    }

    /// Runs a page's poll on the preferences it shows: none while another server is not there yet.
    pub(in crate::settings) fn with_prefs<R>(
        &self,
        home: &mut Preferences,
        run: impl FnOnce(&mut Preferences) -> R,
    ) -> Option<R> {
        match self.destination() {
            Some(prefs) => Some(run(&mut prefs.borrow_mut())),
            None => (self.picker.is_local()
                && home.server_choices.wanted(Self::KEY) == Target::Local)
                .then(|| run(home)),
        }
    }

    pub(in crate::settings) fn poll(
        &mut self,
        home: &mut Preferences,
        support: ServersSupport,
        active: bool,
        wake: &Waker,
    ) -> bool {
        if !active {
            self.release();
            return false;
        }
        let mut changed = self.follow(home, support);
        changed |= self.picker.sync(home, support, wake);
        let admitted = self
            .picker
            .backend()
            .cloned()
            .zip(self.picker.profile().map(|p| p.id.clone()));
        let Some((backend, profile)) = admitted else {
            changed |= self.bound.is_some();
            self.release();
            return changed;
        };
        if self.bound.as_ref().is_none_or(|b| b.profile != profile) {
            self.release();
            self.bound = Some(Bound {
                prefs: home.destination(&profile),
                profile: profile.clone(),
                opening: None,
            });
        }
        let Some(bound) = &mut self.bound else {
            return changed;
        };
        let followed = follow_server(
            home,
            &mut bound.prefs.borrow_mut(),
            backend,
            wake,
            |prefs| {
                // Only the tab's own server has its project.
                prefs.provider_target = home
                    .provider_target
                    .clone()
                    .filter(|_| home.server_choices.tab_server() == Target::Remote(profile));
                let opening = home.missions.open_epoch();
                if prefs.provider_target.is_some() && bound.opening != Some(opening) {
                    bound.opening = Some(opening);
                    let directory = home.missions.pinned_directory().map(str::to_owned);
                    let target = prefs.provider_target.clone();
                    prefs.missions.capture_opener(directory, target.as_ref());
                }
            },
        );
        let Some(followed) = followed else {
            self.release();
            self.picker.note_failure(RemoteAdmissionError::Unauthorized);
            return true;
        };
        changed | followed
    }

    pub(in crate::settings) fn slot<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        support: ServersSupport,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> &mut Self,
    ) -> Slot {
        let home = shared.borrow();
        let selector = self
            .picker
            .selector_view(&home, support, shared, layers, access);
        // Never this computer's controls while the page is about another one.
        let prefs = match self.destination() {
            Some(prefs) => Ok(prefs.clone()),
            None if self.picker.is_local()
                && home.server_choices.wanted(Self::KEY) == Target::Local =>
            {
                Ok(shared.clone())
            }
            None => Err(self.picker.status_card_view(&home, access)),
        };
        Slot { selector, prefs }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn a_withdrawn_server_gives_the_page_back_to_this_computer() {
    let mut home = Preferences::default();
    home.fixture_config("http://127.0.0.1:9/", serde_json::json!({}));
    home.fixture_servers("en");
    home.server_choices
        .opened_from(Some("one".into()), Target::Remote("deleted".into()));
    let mut page = ServerSettings::default();
    // Still asking what this computer offers.
    page.follow(&mut home, ServersSupport::Pending);
    assert!(page.with_prefs(&mut home, |_| ()).is_none());
    page.follow(&mut home, ServersSupport::Usable);
    assert!(page.with_prefs(&mut home, |_| ()).is_some());
}

#[cfg(test)]
#[test]
fn a_remote_tabs_settings_never_fall_back_to_this_computer() {
    let studio = || Target::Remote("studio".into());
    let mut home = Preferences::default();
    home.server_choices
        .opened_from(Some("one".into()), studio());
    let page = ServerSettings::default();
    // The tab's server is not admitted yet.
    assert!(page.with_prefs(&mut home, |_| ()).is_none());
    home.server_choices.pick(ServerSettings::KEY, Target::Local);
    assert!(page.with_prefs(&mut home, |_| ()).is_some());
    // Another tab drops what was picked.
    home.server_choices
        .opened_from(Some("two".into()), studio());
    assert!(page.with_prefs(&mut home, |_| ()).is_none());
}
