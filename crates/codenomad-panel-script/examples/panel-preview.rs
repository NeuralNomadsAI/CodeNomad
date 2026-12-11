//! Runs one panel extension outside the application, for its author:
//!
//! `PANEL_DIR=<folder> cargo run -p codenomad-panel-script --features preview --example panel-preview -- --size 420x900 --theme dark [--snap out.png]`
//!
//! The folder holds `manifest.json`, `init.js` (or `init.ts`/`init.jsx`/`init.tsx`) and its
//! modules. Saving one reloads the panel in place. `preview.json` beside them stands in for the
//! application: `calls` answers each method by its `namespace.function` name, `images` names a
//! picture file for an image target's `digest`, and `context` sets the session, locale and
//! appearance.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

use codenomad_panel_script::{
    Completer, Context, Data, Fields, Method, Panel, Permission, Services, Sources, data,
};
use rune::{AppSpec, Cx, El, ImageCache, Tx, Waker, col};
use serde_json::Value;

struct State {
    panel: Panel,
    fields: Fields,
    standin: Rc<StandIn>,
}

struct StandIn {
    dir: PathBuf,
    calls: Value,
    images: Value,
    cache: RefCell<Option<ImageCache>>,
    loaded: RefCell<HashMap<String, rune::Image>>,
    logged: std::cell::Cell<usize>,
}

impl Services for StandIn {
    fn call(&self, method: Method, input: Data, done: Completer) {
        let name = match method {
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
            Method::WorktreesOpen => "worktrees.open",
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
        };
        eprintln!("panel-preview: {name} {input:?}");
        done.complete(data(&self.calls[name]));
    }

    fn format_time(&self, ms: i64, style: &str) -> String {
        let (days, seconds) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000) / 1000);
        let clock = format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60);
        // Days since 1970 to a civil date (Howard Hinnant's algorithm), UTC: a stand-in for the
        // application's own formatting in the user's language.
        let z = days + 719_468;
        let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let (day, month) = (
            doy - (153 * mp + 2) / 5 + 1,
            if mp < 10 { mp + 3 } else { mp - 9 },
        );
        let date = format!(
            "{day:02}/{month:02}/{}",
            yoe + era * 400 + i64::from(month <= 2)
        );
        match style {
            "time" => clock,
            "date" => date,
            "relative" => {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64);
                let mins = (now_ms.saturating_sub(ms)).max(0) / 60_000;
                if mins < 1 {
                    "just now".into()
                } else if mins < 60 {
                    format!("{mins}m ago")
                } else if mins < 1440 {
                    format!("{}h ago", mins / 60)
                } else {
                    format!("{}d ago", mins / 1440)
                }
            }
            _ => format!("{date} {clock}"),
        }
    }

    fn image(&self, target: &Data, _: bool) -> Option<rune::Image> {
        let digest = target.get("digest").as_str()?.to_owned();
        if let Some(image) = self.loaded.borrow().get(&digest) {
            return Some(image.clone());
        }
        let bytes = std::fs::read(self.dir.join(self.images[&digest].as_str()?)).ok()?;
        let image = self.cache.borrow().as_ref()?.load(Arc::<[u8]>::from(bytes));
        self.loaded.borrow_mut().insert(digest, image.clone());
        Some(image)
    }
}

fn init() -> State {
    let dir =
        PathBuf::from(std::env::var_os("PANEL_DIR").expect("PANEL_DIR: the extension's folder"));
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    };
    let manifest = read("manifest.json").expect("manifest.json");
    let preview = read("preview.json").unwrap_or_default();
    let permissions: Vec<Permission> = manifest["permissions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| Permission::parse(name.as_str()?))
        .collect();
    let context = Context {
        session_id: preview["context"]["sessionId"].as_str().map(str::to_owned),
        locale: preview["context"]["locale"]
            .as_str()
            .unwrap_or("en")
            .to_owned(),
        dark: rune_theme_codenomad::layout::dark(),
        ..Context::default()
    };
    let standin = Rc::new(StandIn {
        dir: dir.clone(),
        calls: preview["calls"].clone(),
        images: preview["images"].clone(),
        cache: RefCell::default(),
        loaded: RefCell::default(),
        logged: Default::default(),
    });
    let sources = Sources::from_dir(&dir).expect("the extension's script files");
    let panel = Panel::with_fields::<State>(
        manifest["id"].as_str().unwrap_or("panel"),
        sources,
        &permissions,
        context,
        standin.clone(),
        |s: &mut State| &mut s.fields,
    );
    if let Err(error) = panel.script().watch(&dir) {
        eprintln!("panel-preview: not watching {}: {error}", dir.display());
    }
    State {
        panel,
        fields: Fields::default(),
        standin,
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    if let Some(error) = s.panel.script().error() {
        eprintln!("panel-preview: {}", error.summary());
    }
    rune_theme_codenomad::layout::render(cx, |cx| {
        col().w_full().h_full().child(s.panel.script().view(cx))
    })
}

fn setup(s: &mut State, waker: Waker) {
    *s.standin.cache.borrow_mut() = Some(ImageCache::new(waker.clone()));
    s.panel.script().set_waker(waker);
}

fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.panel.sync_fields(&mut s.fields);
    let changed = s.panel.script().poll(now, tx);
    let log = s.panel.script().log();
    for line in log.iter().skip(s.standin.logged.replace(log.len())) {
        eprintln!("panel-preview: {:?} {}", line.level, line.message);
    }
    changed
}

fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Panel preview", (420.0, 900.0), init, view)
    });
}
