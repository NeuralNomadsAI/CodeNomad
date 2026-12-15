//! Right-panel extensions written in JavaScript/TypeScript (PsychoScript): a script describes its
//! panel with Rune's own elements and reaches the application only through `require("@codenomad")`,
//! which holds what its manifest's permissions name and nothing else.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub use rune_psychoscript::{Completer, Data, Script, Sources};
use rune_psychoscript::{HostCtx, HostNode, JsError, JsResult, ScriptOptions, Val};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    panel_script,
    section_header::{HeaderScale, SectionHeader},
};

/// One capability of the application, by the name a manifest's `permissions` gives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    SessionContext,
    SessionImagesRead,
    SessionImagesPrompts,
    ComposerPrefill,
    ImagesConversation,
    OpenCodeAgents,
    PanelPreferences,
    RepositoryWorkItemsRead,
    RepositoryWorktreesRead,
    RepositoryWorktreesWrite,
    PanelNotes,
    IntegrationViewport,
    PluginData,
    PluginActions,
    PanelClipboard,
    PanelLinks,
}

impl Permission {
    pub const ALL: [Permission; 16] = [
        Permission::SessionContext,
        Permission::SessionImagesRead,
        Permission::SessionImagesPrompts,
        Permission::ComposerPrefill,
        Permission::ImagesConversation,
        Permission::OpenCodeAgents,
        Permission::PanelPreferences,
        Permission::RepositoryWorkItemsRead,
        Permission::RepositoryWorktreesRead,
        Permission::RepositoryWorktreesWrite,
        Permission::PanelNotes,
        Permission::IntegrationViewport,
        Permission::PluginData,
        Permission::PluginActions,
        Permission::PanelClipboard,
        Permission::PanelLinks,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Permission::SessionContext => "session.context",
            Permission::SessionImagesRead => "session.images.read",
            Permission::SessionImagesPrompts => "session.images.prompts",
            Permission::ComposerPrefill => "composer.prefill",
            Permission::ImagesConversation => "images.conversation",
            Permission::OpenCodeAgents => "opencode.agents",
            Permission::PanelPreferences => "panel.preferences",
            Permission::RepositoryWorkItemsRead => "repository.workItems.read",
            Permission::RepositoryWorktreesRead => "repository.worktrees.read",
            Permission::RepositoryWorktreesWrite => "repository.worktrees.write",
            Permission::PanelNotes => "panel.notes",
            Permission::IntegrationViewport => "integration.viewport",
            Permission::PluginData => "plugin.data",
            Permission::PluginActions => "plugin.actions",
            Permission::PanelClipboard => "panel.clipboard",
            Permission::PanelLinks => "panel.links",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Permission::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// One call a script makes through `@codenomad`, as `codenomad.<namespace>.<function>(input)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    ImagesStatus,
    ImagesList,
    ComposerPrefill,
    ConversationStatus,
    ConversationOpen,
    ConversationStartNew,
    PreferencesGet,
    PreferencesSet,
    WorkItemsList,
    WorkItemsOpen,
    WorktreesList,
    WorktreesOpen,
    ViewportState,
    ViewportFrame,
    ViewportInput,
    NotesGet,
    NotesSet,
    NotesList,
    NotesDelete,
    NotesOpen,
    PluginGetData,
    PluginAction,
    ClipboardWriteText,
    LinksOpen,
}

/// Where each method lives in `@codenomad` and the permission that puts it there.
const METHODS: [(Permission, &str, &str, Method); 24] = [
    (
        Permission::SessionImagesRead,
        "images",
        "status",
        Method::ImagesStatus,
    ),
    (
        Permission::SessionImagesRead,
        "images",
        "list",
        Method::ImagesList,
    ),
    (
        Permission::ComposerPrefill,
        "composer",
        "prefill",
        Method::ComposerPrefill,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "status",
        Method::ConversationStatus,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "open",
        Method::ConversationOpen,
    ),
    (
        Permission::ImagesConversation,
        "conversation",
        "startNew",
        Method::ConversationStartNew,
    ),
    (
        Permission::PanelPreferences,
        "preferences",
        "get",
        Method::PreferencesGet,
    ),
    (
        Permission::PanelPreferences,
        "preferences",
        "set",
        Method::PreferencesSet,
    ),
    (
        Permission::RepositoryWorkItemsRead,
        "workItems",
        "list",
        Method::WorkItemsList,
    ),
    (
        Permission::RepositoryWorkItemsRead,
        "workItems",
        "open",
        Method::WorkItemsOpen,
    ),
    (
        Permission::RepositoryWorktreesRead,
        "worktrees",
        "list",
        Method::WorktreesList,
    ),
    (
        Permission::RepositoryWorktreesWrite,
        "worktrees",
        "open",
        Method::WorktreesOpen,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "state",
        Method::ViewportState,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "frame",
        Method::ViewportFrame,
    ),
    (
        Permission::IntegrationViewport,
        "viewport",
        "input",
        Method::ViewportInput,
    ),
    (Permission::PanelNotes, "notes", "get", Method::NotesGet),
    (Permission::PanelNotes, "notes", "set", Method::NotesSet),
    (Permission::PanelNotes, "notes", "list", Method::NotesList),
    (
        Permission::PanelNotes,
        "notes",
        "delete",
        Method::NotesDelete,
    ),
    (Permission::PanelNotes, "notes", "open", Method::NotesOpen),
    (
        Permission::PluginData,
        "plugin",
        "getData",
        Method::PluginGetData,
    ),
    (
        Permission::PluginActions,
        "plugin",
        "action",
        Method::PluginAction,
    ),
    (
        Permission::PanelClipboard,
        "clipboard",
        "writeText",
        Method::ClipboardWriteText,
    ),
    (Permission::PanelLinks, "links", "open", Method::LinksOpen),
];

/// What every panel reads: `codenomad.context()`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Context {
    pub session_id: Option<String>,
    pub locale: String,
    pub dark: bool,
    pub floating: bool,
    pub wide: bool,
}

impl Context {
    fn data(&self) -> Data {
        map([
            (
                "sessionId",
                self.session_id.clone().map_or(Data::Nil, Data::String),
            ),
            ("locale", Data::String(self.locale.clone())),
            (
                "appearance",
                Data::from(if self.dark { "dark" } else { "light" }),
            ),
            (
                "layout",
                Data::from(if self.floating { "floating" } else { "docked" }),
            ),
            ("wide", Data::Bool(self.wide)),
        ])
    }
}

/// A JSON answer as the plain value a script receives.
pub fn data(value: &serde_json::Value) -> Data {
    Data::from_json(value)
}

fn map<const N: usize>(fields: [(&str, Data); N]) -> Data {
    Data::Map(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// Live streaming RGBA surface backed by a persistent Rune `Pixels` handle (atlas-slot reuse).
#[derive(Clone, Default)]
pub struct ViewportBuffer(rune::Pixels);

impl ViewportBuffer {
    pub fn new() -> Self {
        Self(rune::Pixels::new())
    }

    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self(rune::Pixels::from_rgba(width, height, rgba))
    }

    pub fn set_rgba(&self, width: u32, height: u32, rgba: Vec<u8>) {
        self.0.set(width, height, rgba);
    }
}

/// Frame backing returned by [`Services::viewport_frame`]: either a live zero-decode RGBA buffer
/// or a fallback decoded `rune::Image`.
#[derive(Clone)]
pub enum ViewportSurface {
    Live(ViewportBuffer, [u32; 2]),
    Encoded(rune::Image),
}

impl ViewportSurface {
    fn resolve(&self) -> Option<(rune::Pixels, [u32; 2])> {
        match self {
            ViewportSurface::Live(buf, size) => Some((buf.0.clone(), *size)),
            ViewportSurface::Encoded(image) => {
                image.size().map(|size| (image.pixels().clone(), size))
            }
        }
    }
}

/// The application's side of the permissions. A call reaches it only from a panel whose
/// manifest holds the method's permission; a `Completer` dropped unfinished answers `null`.
pub trait Services {
    fn call(&self, method: Method, input: Data, done: Completer);
    /// `codenomad.formatTime(ms, style)` for every panel: a time in the user's language, as a
    /// `"date"`, a `"time"` or both (`"medium"`).
    fn format_time(&self, ms: i64, style: &str) -> String;
    /// `session.images.read`: one image of the displayed conversation for `ui.image`, once
    /// the application holds it.
    fn image(&self, target: &Data, thumbnail: bool) -> Option<rune::Image>;
    /// `integration.viewport`: latest live frame surface for `ui.viewport`, once the application
    /// holds one for the named integration.
    fn viewport_frame(&self, _integration: &str) -> Option<ViewportSurface> {
        None
    }
}

const CONTEXT_CHANGED: &str = "codenomad.contextChanged";
const IMAGES_CHANGED: &str = "codenomad.images.changed";
const NOTES_CHANGED: &str = "codenomad.notes.changed";
const PLUGIN_CHANGED: &str = "codenomad.plugin.changed";
const VIEWPORT_CHANGED: &str = "codenomad.viewport.changed";
const WORKTREES_CHANGED: &str = "codenomad.worktrees.changed";
const REDRAW: &str = "codenomad.redraw";

const MAX_CALL_INPUT_DEPTH: usize = 16;
const MAX_CALL_INPUT_NODES: usize = 4_096;
const MAX_CALL_INPUT_BYTES: usize = 256 * 1024;

fn check_js_input_budget(
    ctx: &HostCtx<'_>,
    value: Val,
    depth: usize,
    nodes: &mut usize,
    bytes: &mut usize,
) -> JsResult<()> {
    if depth > MAX_CALL_INPUT_DEPTH {
        return Err(JsError::runtime("panel call input exceeds depth limit"));
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_CALL_INPUT_NODES {
        return Err(JsError::runtime("panel call input exceeds value limit"));
    }
    if let Some(text) = ctx.as_str(value) {
        *bytes = bytes.saturating_add(text.len());
        if *bytes > MAX_CALL_INPUT_BYTES {
            return Err(JsError::runtime("panel call input exceeds byte limit"));
        }
        return Ok(());
    }
    if let Some(raw) = ctx.as_bytes(value) {
        *bytes = bytes.saturating_add(raw.len());
        if *bytes > MAX_CALL_INPUT_BYTES {
            return Err(JsError::runtime("panel call input exceeds byte limit"));
        }
        return Ok(());
    }
    if let Some(len) = ctx.array_len(value) {
        for index in 0..len {
            let item = ctx.array_get(value, index).unwrap_or(Val::UNDEFINED);
            check_js_input_budget(ctx, item, depth + 1, nodes, bytes)?;
        }
        return Ok(());
    }
    if value.is_obj_ref() && !ctx.is_fn(value) {
        let mut failed: Option<JsError> = None;
        ctx.obj_for_each(value, |key, item| {
            if failed.is_some() || item.is_undefined() || ctx.is_fn(item) {
                return;
            }
            *bytes = bytes.saturating_add(key.len());
            if *bytes > MAX_CALL_INPUT_BYTES {
                failed = Some(JsError::runtime("panel call input exceeds byte limit"));
                return;
            }
            if let Err(err) = check_js_input_budget(ctx, item, depth + 1, nodes, bytes) {
                failed = Some(err);
            }
        });
        if let Some(err) = failed {
            return Err(err);
        }
    }
    Ok(())
}

/// The text fields (`ui.field`) of a window's panels, held in the application's state: rune
/// binds a field to a `TextEdit` there. Keyed by panel and field key.
#[derive(Default)]
pub struct Fields(HashMap<(String, String), Field>);

impl Fields {
    fn field(&mut self, panel: &str, key: &str, given: &str) -> &mut Field {
        let field = self
            .0
            .entry((panel.to_owned(), key.to_owned()))
            .or_insert_with(|| Field::new(given));
        field.give(given);
        field
    }

    /// Keeps only the fields of the panels still running.
    pub fn keep(&mut self, running: impl Fn(&str) -> bool) {
        self.0.retain(|(panel, _), _| running(panel));
    }
}

#[derive(Clone, PartialEq)]
struct Field {
    /// The last `value` the script gave.
    given: String,
    edit: rune::TextEdit,
}

impl Field {
    fn new(given: &str) -> Self {
        Field {
            given: given.to_owned(),
            edit: rune::TextEdit::new(given),
        }
    }

    /// A new `value` from the script replaces the text, unless it is the text already typed:
    /// echoing an edit back keeps the caret and the undo history.
    fn give(&mut self, given: &str) {
        if self.given != given {
            if self.edit.text != given {
                let focused = self.edit.focused;
                self.edit = rune::TextEdit::new(given);
                self.edit.focused = focused;
            }
            self.given = given.to_owned();
        }
    }
}

/// What a panel's last render showed of each field, by key: a render cannot read the state.
type Shown = Rc<RefCell<HashMap<String, Field>>>;

/// One running panel script.
pub struct Panel {
    script: Script,
    context: Rc<RefCell<Context>>,
    /// With fields: the panel's name, the key of its fields in `Fields`, and what it showed.
    fields: Option<(String, Shown)>,
    /// Cached false once `badge()` returns `ErrorKind::Missing` so badge-less panels skip VM entry.
    has_badge: std::cell::Cell<bool>,
}

impl Panel {
    /// Starts `sources` in an application whose state is `S`, with the services `permissions`
    /// name. Colours are the theme's roles and controls the theme's own: `ui.button(label,
    /// { onPress, disabled })`, `ui.choice({ label, options, selected, onChange })` (0-based),
    /// and with the images permission `ui.image({ target, thumbnail, label }, fallback)`.
    pub fn new<S: 'static>(
        name: &str,
        sources: Sources,
        permissions: &[Permission],
        context: Context,
        services: Rc<dyn Services>,
    ) -> Self {
        Self::build::<S>(name, sources, permissions, context, services, None)
    }

    /// `Panel::new` with text fields (`ui.field({ key, value, label, placeholder, rows, disabled,
    /// onChange })`), whose edits `fields` reaches in the application's state. The host calls
    /// `sync_fields` with those `Fields` on each poll.
    pub fn with_fields<S: 'static>(
        name: &str,
        sources: Sources,
        permissions: &[Permission],
        context: Context,
        services: Rc<dyn Services>,
        fields: fn(&mut S) -> &mut Fields,
    ) -> Self {
        Self::build::<S>(name, sources, permissions, context, services, Some(fields))
    }

    fn build<S: 'static>(
        name: &str,
        sources: Sources,
        permissions: &[Permission],
        context: Context,
        services: Rc<dyn Services>,
        lens: Option<fn(&mut S) -> &mut Fields>,
    ) -> Self {
        let context = Rc::new(RefCell::new(context));
        let (read, held) = (context.clone(), permissions.to_vec());
        let format = services.clone();
        let mut options = ScriptOptions::new()
            .palette(Rc::new(panel_script::color))
            .node(
                HostNode::new("button", |args| {
                    let name = args.string("label").map(str::to_owned);
                    let caption = args
                        .content()
                        .map(str::to_owned)
                        .or(name.clone())
                        .unwrap_or_default();
                    let press = args.press_later("onPress");
                    let button =
                        layout::button_tx::<S>(&caption, args.flag("disabled"), move |s, tx| {
                            if let Some(press) = &press {
                                press.run(s, tx, Vec::new());
                            }
                        });
                    Ok(match name {
                        Some(name) => button.label(name),
                        None => button,
                    })
                })
                .props(|name| matches!(name, "label" | "onPress")),
            );
        options = options.node(
            HostNode::new("choice", |args| {
                let listed = match args.data("options") {
                    Some(Data::List(items)) => items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect(),
                    _ => Vec::new(),
                };
                let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
                let selected = args
                    .number("selected")
                    .filter(|n| *n >= 0.0)
                    .map(|n| n as usize);
                let press = args.press_later("onChange");
                Ok(panel_script::choice::<S>(
                    args.string("label").unwrap_or_default(),
                    &listed,
                    selected,
                    move |s, index, tx| {
                        if let Some(press) = &press {
                            press.run(s, tx, vec![("index", Data::Integer(index as i64))]);
                        }
                    },
                ))
            })
            .props(|name| matches!(name, "label" | "options" | "selected" | "onChange")),
        );
        options = options.node(
            HostNode::new("badge", |args| {
                let label = args
                    .content()
                    .or_else(|| args.string("label"))
                    .unwrap_or_default();
                let tone = args.string("tone").unwrap_or("neutral");
                Ok(panel_script::badge(label, tone))
            })
            .props(|name| matches!(name, "label" | "tone")),
        );
        options = options.node(
            HostNode::new("section", |args| {
                let title = args
                    .content()
                    .or_else(|| args.string("title"))
                    .unwrap_or_default()
                    .to_owned();
                let open = args.flag("open");
                let count = args.string("count").map(str::to_owned).or_else(|| {
                    args.number("count")
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| (n as u64).to_string())
                });
                let body = std::mem::take(&mut args.children);
                let Some(press) = args.press_later("onToggle") else {
                    let mut header = SectionHeader::new(title).scale(HeaderScale::Label);
                    if let Some(count) = count.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                        header = header.counter(count);
                    }
                    return Ok(rune::col()
                        .separate(Space::Xs)
                        .child(header.build())
                        .children(body));
                };
                Ok(panel_script::section::<S>(
                    &title,
                    open,
                    count.as_deref(),
                    move |s, tx| {
                        press.run(s, tx, Vec::new());
                    },
                    body,
                ))
            })
            .props(|name| matches!(name, "title" | "open" | "count" | "onToggle")),
        );
        if held.contains(&Permission::SessionImagesRead) {
            let lend = services.clone();
            options = options.node(
                HostNode::new("image", move |args| {
                    let target = args.data("target").unwrap_or_default();
                    let image = lend.image(&target, args.flag("thumbnail"));
                    let Some((image, [width, height])) =
                        image.and_then(|image| image.size().map(|size| (image, size)))
                    else {
                        return Ok(rune::col().children(std::mem::take(&mut args.children)));
                    };
                    let picture = rune::el()
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                        .role("img")
                        .label(args.string("label").unwrap_or_default().to_owned());
                    let ratio = width as f32 / height.max(1) as f32;
                    Ok(
                        match args
                            .number("size")
                            .map(|side| side as f32)
                            .filter(|side| side.is_finite() && *side > 0.0)
                        {
                            Some(side) => picture.w(side).h(side),
                            None if args.flag("contain") => picture.w_full().aspect_fit(ratio),
                            None => picture.w_full().aspect_ratio(ratio),
                        },
                    )
                })
                .props(|name| {
                    matches!(name, "target" | "thumbnail" | "label" | "size" | "contain")
                }),
            );
        }
        if held.contains(&Permission::IntegrationViewport) {
            let lend = services.clone();
            options = options.node(
                HostNode::new("viewport", move |args| {
                    let integration = args.string("integration").unwrap_or("default").to_owned();
                    let label = args
                        .string("label")
                        .unwrap_or(integration.as_str())
                        .to_owned();
                    let on_press = args.press_later("onPress");
                    let on_drag = args.press_later("onDrag");
                    let on_zoom = args.press_later("onZoom");
                    let Some((pixels, [width, height])) = lend
                        .viewport_frame(&integration)
                        .and_then(|surface| surface.resolve())
                    else {
                        return Ok(rune::col().children(std::mem::take(&mut args.children)));
                    };
                    let ratio = args
                        .number("aspect")
                        .filter(|value| value.is_finite() && *value > 0.1)
                        .map(|value| value as f32)
                        .unwrap_or_else(|| width as f32 / height.max(1) as f32);
                    let mut picture = rune::el()
                        .pixels_fit(&pixels, rune::SurfaceFit::Fit)
                        .w_full()
                        .aspect_ratio(ratio)
                        .role("img")
                        .label(label);
                    if on_drag.is_some() || on_press.is_some() {
                        let last_delta = std::cell::Cell::new((0.0f32, 0.0f32));
                        picture = picture
                            .pointer_buttons([
                                rune::PointerButton::Secondary,
                                rune::PointerButton::Middle,
                            ])
                            .on_drag(move |s: &mut S, d: &mut rune::Drag, tx| {
                                let w = d.w.max(1.0);
                                let h = d.h.max(1.0);
                                let nx = (d.x / w).clamp(0.0, 1.0) as f64;
                                let ny = (d.y / h).clamp(0.0, 1.0) as f64;
                                let button = match tx.button() {
                                    rune::PointerButton::Secondary => "right",
                                    rune::PointerButton::Middle => "middle",
                                    _ => "left",
                                };
                                let mods = tx.mods();
                                match d.phase {
                                    rune::Phase::Down => {
                                        last_delta.set((0.0, 0.0));
                                        if let Some(drag) = &on_drag {
                                            drag.run(
                                                s,
                                                tx,
                                                vec![
                                                    ("phase", Data::from("down")),
                                                    ("button", Data::from(button)),
                                                    ("shift", Data::Bool(mods.shift)),
                                                    ("alt", Data::Bool(mods.alt)),
                                                    ("ctrl", Data::Bool(mods.ctrl)),
                                                    ("x", Data::Number(nx)),
                                                    ("y", Data::Number(ny)),
                                                    ("dx", Data::Number(0.0)),
                                                    ("dy", Data::Number(0.0)),
                                                    ("totalDx", Data::Number(0.0)),
                                                    ("totalDy", Data::Number(0.0)),
                                                    ("width", Data::Number(w as f64)),
                                                    ("height", Data::Number(h as f64)),
                                                ],
                                            );
                                        }
                                    }
                                    rune::Phase::Move => {
                                        let (prev_x, prev_y) = last_delta.get();
                                        let step_x = d.dx - prev_x;
                                        let step_y = d.dy - prev_y;
                                        last_delta.set((d.dx, d.dy));
                                        if let Some(drag) = &on_drag
                                            && (step_x != 0.0 || step_y != 0.0)
                                        {
                                            drag.run(
                                                s,
                                                tx,
                                                vec![
                                                    ("phase", Data::from("move")),
                                                    ("button", Data::from(button)),
                                                    ("shift", Data::Bool(mods.shift)),
                                                    ("alt", Data::Bool(mods.alt)),
                                                    ("ctrl", Data::Bool(mods.ctrl)),
                                                    ("x", Data::Number(nx)),
                                                    ("y", Data::Number(ny)),
                                                    ("dx", Data::Number(step_x as f64)),
                                                    ("dy", Data::Number(step_y as f64)),
                                                    ("totalDx", Data::Number(d.dx as f64)),
                                                    ("totalDy", Data::Number(d.dy as f64)),
                                                    ("width", Data::Number(w as f64)),
                                                    ("height", Data::Number(h as f64)),
                                                ],
                                            );
                                        }
                                    }
                                    rune::Phase::Up => {
                                        if let Some(drag) = &on_drag {
                                            drag.run(
                                                s,
                                                tx,
                                                vec![
                                                    ("phase", Data::from("up")),
                                                    ("button", Data::from(button)),
                                                    ("shift", Data::Bool(mods.shift)),
                                                    ("alt", Data::Bool(mods.alt)),
                                                    ("ctrl", Data::Bool(mods.ctrl)),
                                                    ("cancelled", Data::Bool(d.cancelled())),
                                                    ("x", Data::Number(nx)),
                                                    ("y", Data::Number(ny)),
                                                    ("dx", Data::Number(0.0)),
                                                    ("dy", Data::Number(0.0)),
                                                    ("totalDx", Data::Number(d.dx as f64)),
                                                    ("totalDy", Data::Number(d.dy as f64)),
                                                    ("width", Data::Number(w as f64)),
                                                    ("height", Data::Number(h as f64)),
                                                ],
                                            );
                                        }
                                        if !d.cancelled()
                                            && button == "left"
                                            && d.dx.hypot(d.dy) <= 4.0
                                            && let Some(press) = &on_press
                                        {
                                            press.run(
                                                s,
                                                tx,
                                                vec![
                                                    ("x", Data::Number(nx)),
                                                    ("y", Data::Number(ny)),
                                                    ("width", Data::Number(w as f64)),
                                                    ("height", Data::Number(h as f64)),
                                                ],
                                            );
                                        }
                                    }
                                }
                            });
                    }
                    if let Some(zoom) = on_zoom {
                        picture = picture.on_wheel(move |s: &mut S, ev: rune::WheelEvent, tx| {
                            let factor = (-ev.dy * 0.0025).exp().clamp(0.5, 2.0) as f64;
                            zoom.run(
                                s,
                                tx,
                                vec![
                                    ("dx", Data::Number(ev.dx as f64)),
                                    ("dy", Data::Number(ev.dy as f64)),
                                    ("factor", Data::Number(factor)),
                                    ("x", Data::Number(ev.x as f64)),
                                    ("y", Data::Number(ev.y as f64)),
                                ],
                            );
                            true
                        });
                    }
                    Ok(picture)
                })
                .props(|name| {
                    matches!(
                        name,
                        "integration" | "label" | "aspect" | "onPress" | "onDrag" | "onZoom"
                    )
                }),
            );
        }
        let shown: Shown = Rc::default();
        if let Some(lens) = lens {
            let (panel, view) = (name.to_owned(), shown.clone());
            options = options.node(
                HostNode::new("field", move |args| {
                    let key = args.string("key").ok_or("ui.field needs a key")?.to_owned();
                    let given = args.string("value").unwrap_or_default().to_owned();
                    let edit = {
                        let mut shown = view.borrow_mut();
                        let field = shown
                            .entry(key.clone())
                            .or_insert_with(|| Field::new(&given));
                        field.give(&given);
                        field.edit.clone()
                    };
                    let rows = args
                        .number("rows")
                        .filter(|n| (1.0..=40.0).contains(n))
                        .map_or(3, |n| n as usize);
                    let press = args.press_later("onChange");
                    let focus_view = view.clone();
                    let focus_key = key.clone();
                    let (bound, changed) = (
                        (panel.clone(), key.clone(), given.clone()),
                        (panel.clone(), key, given),
                    );
                    let view = view.clone();
                    Ok(panel_script::field::<S>(
                        &edit,
                        args.string("label").unwrap_or_default(),
                        args.string("placeholder").unwrap_or_default(),
                        rows,
                        args.flag("disabled"),
                        move |s: &mut S| &mut lens(s).field(&bound.0, &bound.1, &bound.2).edit,
                        move |s: &mut S, tx| {
                            let (panel, key, given) = &changed;
                            let field = lens(s).field(panel, key, given).clone();
                            let text = field.edit.text.clone();
                            view.borrow_mut().insert(key.clone(), field);
                            if let Some(press) = &press {
                                press.run(s, tx, vec![("text", Data::String(text))]);
                            }
                        },
                        move |_, focused, _| {
                            // A redraw can precede sync_fields. A stale focused bit
                            // would ask Rune to restore the editor we just left.
                            if let Some(field) = focus_view.borrow_mut().get_mut(&focus_key) {
                                field.edit.focused = focused;
                            }
                        },
                    ))
                })
                .props(|name| {
                    matches!(
                        name,
                        "value" | "label" | "placeholder" | "rows" | "disabled" | "onChange"
                    )
                }),
            );
        }
        let options = options.setup(move |host| {
            let context_changed = host.signal(CONTEXT_CHANGED)?;
            let redraw_signal = host.signal(REDRAW)?;
            let images_changed = held
                .contains(&Permission::SessionImagesRead)
                .then(|| host.signal(IMAGES_CHANGED))
                .transpose()?;
            let viewport_changed = held
                .contains(&Permission::IntegrationViewport)
                .then(|| host.signal(VIEWPORT_CHANGED))
                .transpose()?;
            let worktrees_changed = held
                .contains(&Permission::RepositoryWorktreesRead)
                .then(|| host.signal(WORKTREES_CHANGED))
                .transpose()?;
            let notes_changed = held
                .contains(&Permission::PanelNotes)
                .then(|| host.signal(NOTES_CHANGED))
                .transpose()?;
            let plugin_changed = held
                .contains(&Permission::PluginData)
                .then(|| host.signal(PLUGIN_CHANGED))
                .transpose()?;

            let mut bound: Vec<(&'static str, &'static str, Val)> = Vec::new();
            for (permission, table, function, method) in METHODS {
                if !held.contains(&permission) {
                    continue;
                }
                let lend = services.clone();
                let call =
                    host.async_function(&format!("{table}.{function}"), move |ctx, args, done| {
                        let input = args.into_iter().next().map_or(
                            Ok::<Data, JsError>(Data::Nil),
                            |value| {
                                let (mut nodes, mut bytes) = (0usize, 0usize);
                                check_js_input_budget(ctx, value, 0, &mut nodes, &mut bytes)?;
                                Ok(Data::from_val(ctx, value))
                            },
                        )?;
                        lend.call(method, input, done);
                        Ok(())
                    })?;
                bound.push((table, function, call));
            }

            let ctx = host.ctx();
            // A connection that does nothing: firing it runs script code, which is what makes
            // the panel draw again when the application holds something new for a host node.
            let connect = ctx
                .obj_get_str(redraw_signal, "Connect")
                .ok_or_else(|| JsError::runtime("redraw signal missing Connect"))?;
            let noop = ctx.new_local_fn("redrawNoop", |_, _| Ok(Val::UNDEFINED));
            ctx.call_fn_val(connect, redraw_signal, &[noop])
                .map_err(|err| JsError::runtime(ctx.format_val(err)))?;

            let module = ctx.new_object(8);
            let read = read.clone();
            let context_fn = ctx.new_local_fn("context", move |ctx, _| {
                Ok(read.borrow().data().to_val(ctx))
            });
            ctx.obj_set_str(module, "context", context_fn);
            ctx.obj_set_str(module, "contextChanged", context_changed);

            let format = format.clone();
            let format_time = ctx.new_local_fn("formatTime", move |ctx, args| {
                let Some(time) = args.get(0).as_f64() else {
                    return Err(ctx.type_error("formatTime expects a numeric timestamp"));
                };
                if !time.is_finite() {
                    return Ok(ctx.new_str(""));
                }
                let style = ctx.as_str(args.get(1));
                let style = style.as_deref().unwrap_or("medium");
                if style == "relative" && time < 1.0 {
                    return Ok(ctx.new_str(""));
                }
                let formatted = format.format_time(time as i64, style);
                Ok(ctx.new_str(&formatted))
            });
            ctx.obj_set_str(module, "formatTime", format_time);

            for (table, function, call) in bound {
                let group = match ctx.obj_get_str(module, table) {
                    Some(group) if !group.is_nullish() => group,
                    _ => {
                        let group = ctx.new_object(4);
                        ctx.obj_set_str(module, table, group);
                        group
                    }
                };
                ctx.obj_set_str(group, function, call);
            }
            if let Some(changed) = images_changed
                && let Some(images) = ctx.obj_get_str(module, "images")
            {
                ctx.obj_set_str(images, "changed", changed);
            }
            if let Some(changed) = viewport_changed
                && let Some(viewport) = ctx.obj_get_str(module, "viewport")
            {
                ctx.obj_set_str(viewport, "changed", changed);
            }
            if let Some(changed) = worktrees_changed
                && let Some(worktrees) = ctx.obj_get_str(module, "worktrees")
            {
                ctx.obj_set_str(worktrees, "changed", changed);
            }
            if let Some(changed) = notes_changed
                && let Some(notes) = ctx.obj_get_str(module, "notes")
            {
                ctx.obj_set_str(notes, "changed", changed);
            }
            if let Some(changed) = plugin_changed
                && let Some(plugin) = ctx.obj_get_str(module, "plugin")
            {
                ctx.obj_set_str(plugin, "changed", changed);
            }

            host.register_module("@codenomad", module);
            Ok(())
        });
        Panel {
            script: Script::with_options(name, sources, options),
            context,
            fields: lens.map(|_| (name.to_owned(), shown)),
            has_badge: std::cell::Cell::new(true),
        }
    }

    /// Brings the fields' last render in line with their edits in `fields` (those
    /// `Panel::with_fields` reaches), and draws again when a caret or a selection moved since.
    /// Called on each poll.
    pub fn sync_fields(&self, fields: &mut Fields) {
        let Some((panel, shown)) = &self.fields else {
            return;
        };
        let mut moved = false;
        for (key, shown) in shown.borrow_mut().iter_mut() {
            let held = fields.field(panel, key, &shown.given);
            if held != shown {
                *shown = held.clone();
                moved = true;
            }
        }
        if moved {
            self.redraw();
        }
    }

    /// The script: its view, poll, waker, error and log.
    pub fn script(&self) -> &Script {
        &self.script
    }

    /// Publishes a new context; an unchanged one wakes nothing.
    pub fn set_context(&self, context: Context) {
        if *self.context.borrow() == context {
            return;
        }
        let data = context.data();
        *self.context.borrow_mut() = context;
        self.script.fire(CONTEXT_CHANGED, [data]);
    }

    /// Draws the panel again: the application holds something new for one of its nodes, such
    /// as an image that arrived.
    pub fn redraw(&self) {
        self.script.fire(REDRAW, []);
    }

    pub fn worktrees_changed(&self) {
        self.script.fire(WORKTREES_CHANGED, []);
    }

    /// Tells the panel what to read again: the gallery from its first page, the status, or both.
    pub fn images_changed(&self, gallery: bool, status: bool) {
        self.script.fire(
            IMAGES_CHANGED,
            [map([
                ("gallery", gallery.into()),
                ("status", status.into()),
            ])],
        );
    }

    /// Tells the panel to read its notes again: one was written, possibly from another window.
    pub fn notes_changed(&self) {
        self.script.fire(NOTES_CHANGED, []);
    }

    /// Tells the panel that an attached integration viewport produced a new frame or state.
    pub fn viewport_changed(&self, integration: &str) {
        self.script.fire(
            VIEWPORT_CHANGED,
            [map([("integration", Data::String(integration.to_owned()))])],
        );
    }

    pub fn viewport_disconnected(&self, integration: &str) {
        self.script.fire(
            VIEWPORT_CHANGED,
            [map([
                ("integration", Data::String(integration.to_owned())),
                ("disconnected", Data::Bool(true)),
            ])],
        );
    }

    /// Delivers a pushed state snapshot from a direct local viewport stream without an HTTP round-trip.
    pub fn viewport_state_pushed(&self, integration: &str, state: Data) {
        self.script.fire(
            VIEWPORT_CHANGED,
            [map([
                ("integration", Data::String(integration.to_owned())),
                ("state", state),
            ])],
        );
    }

    /// Tells a panel with `plugin.data` that its bound OpenCode plugin pushed new data.
    pub fn plugin_data_changed(&self, scope: &str, session_id: Option<&str>) {
        self.script.fire(
            PLUGIN_CHANGED,
            [map([
                ("scope", Data::String(scope.to_owned())),
                (
                    "sessionId",
                    session_id.map_or(Data::Nil, |id| Data::String(id.to_owned())),
                ),
            ])],
        );
    }

    /// Optional short tab badge (at most 8 characters) returned by `module.exports.badge()`.
    pub fn tab_badge(&self) -> Option<String> {
        if !self.has_badge.get() {
            return None;
        }
        let value = match self.script.query("badge", []) {
            Ok(value) => value,
            Err(err) => {
                if matches!(err.kind, rune_psychoscript::ErrorKind::Missing) {
                    self.has_badge.set(false);
                }
                return None;
            }
        };
        let raw = match value {
            Data::String(text) => text,
            Data::Integer(n) if n > 0 => n.to_string(),
            Data::Number(n) if n.is_finite() && n >= 1.0 => (n.trunc() as i64).to_string(),
            _ => return None,
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.chars().take(8).collect())
    }
}

#[cfg(test)]
mod tests {
    use rune::{Cx, Env, Runtime};

    use super::*;

    /// The install review lists each permission by its sentence and skips one it cannot name:
    /// every permission a package may hold, the context aside, must have one.
    #[test]
    fn every_permission_beyond_the_context_has_a_review_sentence() {
        for permission in Permission::ALL {
            if permission == Permission::SessionContext {
                continue;
            }
            let key = format!("panelExtensions.api4.{}", permission.name());
            for locale in [
                "en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans",
            ] {
                assert!(
                    rune_theme_codenomad::catalogue::message(locale, &key).is_some(),
                    "{locale}: {key}"
                );
            }
        }
    }

    #[derive(Default)]
    struct Lent {
        calls: RefCell<Vec<(Method, Data)>>,
        image: RefCell<Option<rune::Image>>,
        viewport: RefCell<Option<ViewportSurface>>,
    }

    impl Services for Lent {
        fn call(&self, method: Method, input: Data, done: Completer) {
            self.calls.borrow_mut().push((method, input));
            done.complete(map([("cursor", Data::from("next"))]));
        }
        fn image(&self, _: &Data, _: bool) -> Option<rune::Image> {
            self.image.borrow().clone()
        }
        fn viewport_frame(&self, _integration: &str) -> Option<ViewportSurface> {
            self.viewport.borrow().clone()
        }
        fn format_time(&self, ms: i64, _: &str) -> String {
            ms.to_string()
        }
    }

    const SOURCE: &str = r#"
        const codenomad = require("@codenomad");
        let page = null;
        const seen = [];
        codenomad.contextChanged.Connect((context) => {
            seen.push(context.sessionId ?? "none");
        });
        module.exports = {
            async load() {
                page = await codenomad.images.list("c1");
            },
            page() {
                return page;
            },
            tables() {
                const found = [];
                for (const name of Object.keys(codenomad)) {
                    const value = codenomad[name];
                    if (value && typeof value === "object" && name !== "contextChanged") {
                        found.push(name);
                    }
                }
                found.sort();
                return found.join(" ");
            },
            session() {
                return codenomad.context().sessionId;
            },
            seen() {
                return seen.join(",");
            },
            reach() {
                const found = [];
                if (typeof process !== "undefined") found.push("process");
                if (typeof fs !== "undefined") found.push("fs");
                if (typeof fetch !== "undefined") found.push("fetch");
                if (typeof XMLHttpRequest !== "undefined") found.push("XMLHttpRequest");
                if (typeof WebSocket !== "undefined") found.push("WebSocket");
                if (typeof Deno !== "undefined") found.push("Deno");
                if (typeof Bun !== "undefined") found.push("Bun");
                for (const mod of ["fs", "os", "child_process", "http", "net"]) {
                    try {
                        require(mod);
                        found.push("require:" + mod);
                    } catch (_) {}
                }
                return found.join(" ");
            },
        };
    "#;

    fn panel(permissions: &[Permission], lent: Rc<Lent>) -> Runtime<Panel> {
        let context = Context {
            session_id: Some("s1".into()),
            locale: "fr".into(),
            dark: true,
            ..Context::default()
        };
        let panel =
            Panel::new::<Panel>("probe", Sources::single(SOURCE), permissions, context, lent);
        assert!(
            panel.script().error().is_none(),
            "{:?}",
            panel.script().error()
        );
        let mut rt = Runtime::new(
            panel,
            |_: &Panel, _: &mut Cx<Panel>| rune::el(),
            (100.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        rt
    }

    fn text(rt: &Runtime<Panel>, export: &str) -> String {
        rt.state
            .script()
            .query(export, [])
            .unwrap()
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn a_script_has_no_way_to_files_processes_or_the_environment() {
        assert_eq!(
            text(
                &panel(&[Permission::SessionContext], Rc::default()),
                "reach"
            ),
            ""
        );
    }

    struct Fielded {
        panel: Panel,
        fields: Fields,
    }

    #[test]
    fn clicking_another_panel_field_moves_keyboard_input() {
        let panel = Panel::with_fields::<Fielded>(
            "form",
            Sources::single(
                r#"
                const ui = require("@rune/ui");
                const values = {};
                function field(key) {
                    return ui.field({ key, label: key, rows: 1, value: values[key] || "",
                        onChange(event) { values[key] = event.text; } });
                }
                module.exports = {
                    render() { return ui.col({ gap: 8 }, [field("first"), field("second")]); },
                    result() { return values.first + ":" + values.second; },
                };
                "#,
            ),
            &[Permission::SessionContext],
            Context::default(),
            Rc::new(Lent::default()),
            |s: &mut Fielded| &mut s.fields,
        );
        let mut rt = Runtime::new(
            Fielded {
                panel,
                fields: Fields::default(),
            },
            |s: &Fielded, cx: &mut Cx<Fielded>| {
                rune_theme_codenomad::layout::render(cx, |_| {
                    s.panel.script().render_uncached::<Fielded>("render", true)
                })
            },
            (240.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|s, now, tx| {
            s.panel.sync_fields(&mut s.fields);
            s.panel.script().poll(now, tx)
        });
        rt.frame(0.0);
        for (key, text) in [("first", "1"), ("second", "2")] {
            let [left, top, width, height] = rt
                .elements()
                .into_iter()
                .find(|e| e.label.as_deref() == Some(key))
                .expect("visible field")
                .rect;
            let (x, y) = (left + width / 2.0, top + height / 2.0);
            // A pointer press can redraw the panel before the next host poll.
            let poll = rt.poll.take();
            rt.pointer_down(x, y);
            rt.frame(0.0);
            rt.poll = poll;
            rt.pointer_up(x, y);
            rt.frame(0.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Text(text.into()),
                mods: rune::Mods::default(),
            });
            rt.frame(0.0);
        }
        let result = rt.state.panel.script().query("result", []).unwrap();
        assert_eq!(result.as_str(), Some("1:2"));
    }

    #[test]
    fn a_field_shows_its_value_reports_each_edit_and_keeps_the_caret_when_echoed() {
        let panel = Panel::with_fields::<Fielded>(
            "notes",
            Sources::single(
                r#"
                const ui = require("@rune/ui");
                let text = "Hi";
                const seen = [];
                module.exports = {
                    render() {
                        return ui.field({ key: "note", value: text, label: "Note",
                            onChange(event) { text = event.text; seen.push(event.text); } });
                    },
                    seen() { return seen.join("|"); },
                    replace() { text = "Fresh"; },
                };
                "#,
            ),
            &[Permission::SessionContext],
            Context::default(),
            Rc::new(Lent::default()),
            |s: &mut Fielded| &mut s.fields,
        );
        let mut rt = Runtime::new(
            Fielded {
                panel,
                fields: Fields::default(),
            },
            |s: &Fielded, cx: &mut Cx<Fielded>| {
                rune_theme_codenomad::layout::render(cx, |cx| s.panel.script().view(cx))
            },
            (240.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|s, now, tx| {
            s.panel.sync_fields(&mut s.fields);
            s.panel.script().poll(now, tx)
        });
        rt.frame(0.0);
        assert!(rt.accessibility_json().to_string().contains("Hi"));
        let (x, y) = rt.find("input").expect("the field is drawn");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        for typed in ["!", "?"] {
            rt.key(rune::KeyEvent {
                key: rune::Key::Text(typed.into()),
                mods: rune::Mods::default(),
            });
            rt.frame(0.0);
        }
        let seen = rt.state.panel.script().query("seen", []).unwrap();
        assert_eq!(
            seen.as_str(),
            Some("Hi!|Hi!?"),
            "each edit reaches the script"
        );
        let held = &rt.state.fields.0[&("notes".to_owned(), "note".to_owned())];
        assert_eq!(
            (held.edit.text.as_str(), held.edit.focus),
            ("Hi!?", 4),
            "the echo keeps the caret"
        );

        rt.update(|s, _| s.panel.script().call("replace", []).unwrap());
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(
            rt.accessibility_json().to_string().contains("Fresh"),
            "a new value replaces the text"
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Text("s".into()),
            mods: rune::Mods::default(),
        });
        rt.frame(0.0);
        let held = rt.state.fields.0[&("notes".to_owned(), "note".to_owned())]
            .edit
            .text
            .clone();
        assert!(held.len() == 6 && held.contains("Fresh"), "{held}");
        let seen = rt.state.panel.script().query("seen", []).unwrap();
        let expected = format!("Hi!|Hi!?|{held}");
        assert_eq!(
            seen.as_str(),
            Some(expected.as_str()),
            "typing goes on after a replacement"
        );
    }

    #[test]
    fn a_script_button_names_its_glyph_with_the_explicit_accessible_label() {
        let panel = Panel::new::<Panel>(
            "design",
            Sources::single(
                r#"
                const ui = require("@rune/ui");
                module.exports = {
                    render() {
                        return ui.button("↻", { label: "Actualiser", onPress() {} });
                    },
                };
                "#,
            ),
            &[Permission::SessionContext],
            Context {
                session_id: Some("s1".into()),
                locale: "fr".into(),
                dark: true,
                ..Context::default()
            },
            Rc::new(Lent::default()),
        );
        let mut rt = Runtime::new(
            panel,
            |panel, cx| rune_theme_codenomad::layout::render(cx, |cx| panel.script().view(cx)),
            (160.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.label.as_deref() == Some("Actualiser"))
        );
        assert!(rt.accessibility_json().to_string().contains("Actualiser"));
    }

    #[test]
    fn a_panel_holds_only_the_services_its_permissions_name() {
        assert_eq!(
            text(
                &panel(&[Permission::SessionContext], Rc::default()),
                "tables"
            ),
            ""
        );
        let design = [
            Permission::SessionContext,
            Permission::SessionImagesRead,
            Permission::PanelPreferences,
        ];
        assert_eq!(
            text(&panel(&design, Rc::default()), "tables"),
            "images preferences"
        );
        assert_eq!(
            text(&panel(&Permission::ALL, Rc::default()), "tables"),
            "clipboard composer conversation images links notes plugin preferences viewport workItems worktrees"
        );
    }

    #[test]
    fn a_section_without_a_toggle_handler_keeps_its_content_reachable() {
        let panel = Panel::new::<Panel>(
            "sections",
            Sources::single(
                r#"
                const ui = require("@rune/ui");
                module.exports = {
                    render() {
                        return ui.col([
                            ui.section("Notes", {}, [ui.text("Meeting notes")]),
                            ui.section("Files", { open: true, count: 7 }, [ui.text("Project files")]),
                            ui.section("Tasks", { open: false }, [ui.text("Review draft")]),
                        ]);
                    }
                };
                "#,
            ),
            &[Permission::SessionContext],
            Context::default(),
            Rc::new(Lent::default()),
        );
        let mut rt = Runtime::new(
            panel,
            |panel, cx| rune_theme_codenomad::layout::render(cx, |cx| panel.script().view(cx)),
            (320.0, 240.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Meeting notes"), "{a11y}");
        assert!(a11y.contains("Project files"), "{a11y}");
        assert!(a11y.contains("Tasks"), "{a11y}");
        assert!(a11y.contains("Review draft"), "{a11y}");
        assert!(a11y.contains(r#""name":"7""#), "{a11y}");
        assert!(!rt.elements().iter().any(|el| el.role == "button"));
    }

    #[test]
    fn badge_section_tab_badge_clipboard_and_links_work_end_to_end() {
        let lent = Rc::new(Lent::default());
        let src = r#"
            const ui = require("@rune/ui");
            const codenomad = require("@codenomad");
            let open = true;
            let count = 3;
            module.exports = {
                badge() { return String(count); },
                render() {
                    return ui.col([
                        ui.badge("consumed 2026-12-10", { tone: "success" }),
                        ui.section("Handoffs", {
                            open,
                            count: "2",
                            onToggle() { open = !open; },
                        }, [
                            ui.text("CodeNomad Rust Rewrite Impact"),
                        ]),
                    ]);
                },
                async actions() {
                    await codenomad.clipboard.writeText("docs/plan.md");
                    await codenomad.links.open({ file: "docs/plan.md", line: 12 });
                    count = 123456789;
                },
            };
        "#;
        let p = Panel::new::<Panel>(
            "session-docs",
            Sources::single(src),
            &[
                Permission::SessionContext,
                Permission::PanelClipboard,
                Permission::PanelLinks,
            ],
            Context::default(),
            lent.clone(),
        );
        assert!(p.script().error().is_none(), "{:?}", p.script().error());
        assert_eq!(p.tab_badge().as_deref(), Some("3"));
        let mut rt = Runtime::new(
            p,
            |panel: &Panel, cx: &mut Cx<Panel>| panel.script().view(cx),
            (320.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("consumed 2026-12-10"));
        assert!(a11y.contains("Handoffs"));
        assert!(a11y.contains("CodeNomad Rust Rewrite Impact"));

        let [x, y, w, h] = rt
            .elements()
            .iter()
            .find(|el| el.role == "button" && el.label.as_deref() == Some("Handoffs (2)"))
            .expect("the section has a toggle")
            .rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.05);
        let collapsed = rt.accessibility_json().to_string();
        assert!(collapsed.contains("Handoffs"));
        assert!(!collapsed.contains("CodeNomad Rust Rewrite Impact"));

        rt.state.script().call("actions", []).unwrap();
        rt.frame(0.1);
        rt.frame(0.2);
        rt.frame(0.3);
        assert_eq!(rt.state.tab_badge().as_deref(), Some("12345678"));
        let calls: Vec<Method> = lent
            .calls
            .borrow()
            .iter()
            .map(|(method, _)| *method)
            .collect();
        assert_eq!(calls, [Method::ClipboardWriteText, Method::LinksOpen]);
    }

    #[test]
    fn session_docs_starter_example_compiles_and_renders_cleanly() {
        let src = include_str!("../examples/session-docs/init.tsx");
        let p = Panel::new::<Panel>(
            "example.session-docs",
            Sources::new().with("init.tsx", src),
            &[
                Permission::SessionContext,
                Permission::PanelClipboard,
                Permission::PanelLinks,
            ],
            Context::default(),
            Rc::new(Lent::default()),
        );
        assert!(p.script().error().is_none(), "{:?}", p.script().error());
        assert_eq!(p.tab_badge().as_deref(), Some("5"));
        let mut rt = Runtime::new(
            p,
            |panel: &Panel, cx: &mut Cx<Panel>| panel.script().view(cx),
            (360.0, 640.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Session Docs"));
        assert!(a11y.contains("HANDOFFS"));
        assert!(a11y.contains("consumed 2026-12-10"));
    }

    #[test]
    fn notes_permission_exposes_the_note_calls_and_their_changed_signal() {
        let lent = Rc::new(Lent::default());
        let src = r#"
            const codenomad = require("@codenomad");
            let told = 0;
            codenomad.notes.changed.Connect(() => { told += 1; });
            module.exports = {
                async write() {
                    await codenomad.notes.set({ text: "Plan", revision: 0 });
                    await codenomad.notes.open("s2");
                },
                told() { return String(told); },
                calls() { return Object.keys(codenomad.notes).sort().join(" "); },
            };
        "#;
        let p = Panel::new::<Panel>(
            "notes",
            Sources::single(src),
            &[Permission::SessionContext, Permission::PanelNotes],
            Context::default(),
            lent.clone(),
        );
        assert!(p.script().error().is_none(), "{:?}", p.script().error());
        let mut rt = Runtime::new(
            p,
            |_: &Panel, _: &mut Cx<Panel>| rune::el(),
            (100.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        assert_eq!(text(&rt, "calls"), "changed delete get list open set");
        rt.state.script().call("write", []).unwrap();
        rt.state.notes_changed();
        rt.frame(0.1);
        assert_eq!(text(&rt, "told"), "1");
        let calls: Vec<Method> = lent
            .calls
            .borrow()
            .iter()
            .map(|(method, _)| *method)
            .collect();
        assert_eq!(calls, [Method::NotesSet, Method::NotesOpen]);
    }

    #[test]
    fn viewport_permission_exposes_node_methods_and_changed_signal() {
        let lent = Rc::new(Lent::default());
        let src = r#"
            const ui = require("@rune/ui");
            const codenomad = require("@codenomad");
            let notified = "";
            codenomad.viewport.changed.Connect((e) => {
                notified = e.integration || "";
                if (e.disconnected === true && e.state === undefined) notified += ":offline";
            });
            module.exports = {
                async sendOrbit() {
                    return await codenomad.viewport.input({ kind: "orbit", dx: 4, dy: -2 });
                },
                notified() {
                    return notified;
                },
                render() {
                    return ui.viewport({ integration: "usd", label: "USD RTX" }, [
                        ui.text("Waiting for host"),
                    ]);
                },
            };
        "#;
        let p = Panel::new::<Panel>(
            "usd",
            Sources::single(src),
            &[Permission::SessionContext, Permission::IntegrationViewport],
            Context {
                session_id: Some("s1".into()),
                locale: "fr".into(),
                dark: true,
                ..Context::default()
            },
            lent.clone(),
        );
        assert!(p.script().error().is_none(), "{:?}", p.script().error());
        let mut rt = Runtime::new(
            p,
            |panel: &Panel, _: &mut Cx<Panel>| {
                panel.script().render_uncached::<Panel>("render", true)
            },
            (320.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        rt.state.script().call("sendOrbit", []).unwrap();
        rt.state.viewport_changed("usd");
        rt.frame(0.1);
        assert_eq!(text(&rt, "notified"), "usd");
        rt.state.viewport_disconnected("usd");
        rt.frame(0.2);
        assert_eq!(text(&rt, "notified"), "usd:offline");
        assert!(
            lent.calls
                .borrow()
                .iter()
                .any(|(m, _)| *m == Method::ViewportInput)
        );
    }

    #[test]
    fn viewport_dispatches_drag_wheel_and_normalized_click() {
        let lent = Rc::new(Lent::default());
        let rgba = vec![255u8; 4 * 4 * 4];
        *lent.viewport.borrow_mut() = Some(ViewportSurface::Live(
            ViewportBuffer::from_rgba(4, 4, rgba),
            [4, 4],
        ));
        let src = r#"
            const ui = require("@rune/ui");
            const events = [];
            module.exports = {
                events() {
                    return events.join("|");
                },
                render() {
                    return ui.col({}, [
                        ui.viewport({
                            integration: "usd",
                            label: "USD RTX",
                            aspect: 2.0,
                            onPress(e) {
                                events.push(`press:${e.x.toFixed(2)},${e.y.toFixed(2)}`);
                            },
                            onDrag(e) {
                                events.push(`drag:${e.phase}:${Math.round(e.dx)},${Math.round(e.dy)}`);
                            },
                            onZoom(e) {
                                events.push(`zoom:${e.factor > 1 ? "in" : "out"}`);
                            },
                        }),
                    ]);
                },
            };
        "#;
        let p = Panel::new::<Panel>(
            "usd-input",
            Sources::single(src),
            &[Permission::SessionContext, Permission::IntegrationViewport],
            Context {
                session_id: Some("s1".into()),
                locale: "fr".into(),
                dark: true,
                floating: true,
                wide: true,
            },
            lent.clone(),
        );
        assert!(p.script().error().is_none(), "{:?}", p.script().error());
        let mut rt = Runtime::new(
            p,
            |panel: &Panel, _: &mut Cx<Panel>| {
                panel.script().render_uncached::<Panel>("render", true)
            },
            (200.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        // Short click at (100, 50) on a 200x100 viewport -> normalized (0.50, 0.50).
        rt.pointer_down(100.0, 50.0);
        rt.pointer_up(100.0, 50.0);
        rt.frame(0.05);
        // Continuous drag of (+20, -10).
        rt.pointer_down(40.0, 40.0);
        rt.pointer_move(60.0, 30.0);
        rt.pointer_up(60.0, 30.0);
        rt.frame(0.1);
        // Wheel zoom in (negative dy).
        rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(100.0, 50.0));
        rt.frame(0.15);
        let log = text(&rt, "events");
        assert!(
            log.contains("press:0.50,0.50"),
            "expected normalized click: {log}"
        );
        assert!(
            log.contains("drag:move:20,-10"),
            "expected drag step delta: {log}"
        );
        assert!(log.contains("zoom:in"), "expected wheel zoom: {log}");
    }

    #[test]
    fn a_permitted_call_reaches_the_application_and_answers_the_script() {
        let lent = Rc::new(Lent::default());
        let mut rt = panel(
            &[Permission::SessionContext, Permission::SessionImagesRead],
            lent.clone(),
        );
        rt.state.script().call("load", []).unwrap();
        rt.frame(0.1);
        assert_eq!(
            *lent.calls.borrow(),
            [(Method::ImagesList, Data::from("c1"))]
        );
        assert_eq!(
            rt.state
                .script()
                .query("page", [])
                .unwrap()
                .get("cursor")
                .as_str(),
            Some("next")
        );
    }

    #[test]
    fn a_panel_follows_the_displayed_session() {
        let mut rt = panel(&[Permission::SessionContext], Rc::default());
        assert_eq!(text(&rt, "session"), "s1");
        rt.state.set_context(Context {
            session_id: None,
            locale: "fr".into(),
            dark: true,
            ..Context::default()
        });
        rt.state.set_context(Context {
            session_id: None,
            locale: "fr".into(),
            dark: true,
            ..Context::default()
        });
        rt.frame(0.1);
        assert_eq!(rt.state.script().query("session", []).unwrap(), Data::Nil);
        assert_eq!(text(&rt, "seen"), "none");
    }

    #[test]
    fn rejects_repeated_string_references_exceeding_input_byte_budget() {
        let lent = Rc::new(Lent::default());
        let src = r#"
            const codenomad = require("@codenomad");
            let failed = false;
            module.exports = {
                async bomb() {
                    const chunk = "x".repeat(32768);
                    const items = [];
                    for (let i = 0; i < 16; i += 1) {
                        items.push(chunk);
                    }
                    try {
                        await codenomad.images.list({ items });
                    } catch (_) {
                        failed = true;
                    }
                },
                did_fail() {
                    return failed;
                },
                render() {
                    return require("@rune/ui").col({});
                },
            };
        "#;
        let panel = Panel::new::<()>(
            "budget",
            Sources::single(src),
            &[Permission::SessionImagesRead],
            Context {
                session_id: Some("s1".into()),
                locale: "en".into(),
                dark: false,
                ..Context::default()
            },
            lent.clone(),
        );
        panel.script().call("bomb", []).unwrap();
        assert_eq!(
            panel.script().query("did_fail", []).unwrap(),
            Data::Bool(true)
        );
        assert!(lent.calls.borrow().is_empty());
    }

    #[test]
    fn ui_image_ignores_non_finite_and_non_positive_size() {
        // Minimal valid 1x1 RGBA PNG.
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
        let image = cache.load(PNG_1X1.to_vec());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !image.is_ready() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(image.is_ready(), "1x1 PNG must decode for test");

        let lent = Rc::new(Lent::default());
        *lent.image.borrow_mut() = Some(image);
        let src = r#"
            const ui = require("@rune/ui");
            module.exports = {
                render() {
                    return ui.col({}, [
                        ui.image({ target: { digest: "a" }, label: "neg", size: -10 }),
                        ui.image({ target: { digest: "a" }, label: "nan", size: NaN }),
                        ui.image({ target: { digest: "a" }, label: "zero", size: 0 }),
                        ui.image({ target: { digest: "a" }, label: "overflow", size: 1e308 }),
                        ui.image({ target: { digest: "a" }, label: "underflow", size: 1e-50 }),
                        ui.image({ target: { digest: "a" }, label: "valid", size: 64 }),
                    ]);
                },
            };
        "#;
        let panel = Panel::new::<Panel>(
            "img-size",
            Sources::single(src),
            &[Permission::SessionContext, Permission::SessionImagesRead],
            Context {
                session_id: Some("s1".into()),
                locale: "en".into(),
                dark: false,
                ..Context::default()
            },
            lent,
        );
        let mut rt = Runtime::new(
            panel,
            |panel: &Panel, _: &mut Cx<Panel>| {
                panel.script().render_uncached::<Panel>("render", false)
            },
            (200.0, 1400.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let img_rect = |label: &str| {
            elements
                .iter()
                .find(|el| el.role == "img" && el.label.as_deref() == Some(label))
                .unwrap_or_else(|| panic!("missing img element labeled `{label}`"))
                .rect
        };
        for invalid in ["neg", "nan", "zero", "overflow", "underflow"] {
            let r = img_rect(invalid);
            assert_eq!(
                (r[2], r[3]),
                (200.0, 200.0),
                "invalid size `{invalid}` must fall back to full-width aspect-ratio layout, got {r:?}"
            );
        }
        let valid = img_rect("valid");
        assert_eq!(
            (valid[2], valid[3]),
            (64.0, 64.0),
            "valid size must render at 64x64, got {valid:?}"
        );
    }

    #[test]
    fn plugin_data_and_actions_respect_permissions_and_signal_updates() {
        let lent = Rc::new(Lent::default());
        let src = r#"
            const codenomad = require("@codenomad");
            let events = [];
            codenomad.plugin.changed.Connect((e) => {
                events.push(`${e.scope}:${e.sessionId ?? "none"}`);
            });
            module.exports = {
                trigger() {
                    codenomad.plugin.getData({ scope: "session" });
                    codenomad.plugin.action({ action: "refresh", payload: { force: true } });
                },
                seen() { return events.join(","); },
                render() { return null; },
            };
        "#;
        let panel = Panel::new::<Panel>(
            "plugin-bridge",
            Sources::single(src),
            &[
                Permission::SessionContext,
                Permission::PluginData,
                Permission::PluginActions,
            ],
            Context::default(),
            lent.clone(),
        );
        panel.plugin_data_changed("session", Some("ses_1"));
        panel.plugin_data_changed("global", None);
        panel.script().call("trigger", []).unwrap();
        assert_eq!(
            panel.script().query("seen", []).unwrap(),
            Data::from("session:ses_1,global:none")
        );
        let calls = lent.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, Method::PluginGetData);
        assert_eq!(calls[1].0, Method::PluginAction);

        // Without PluginData/PluginActions, `codenomad.plugin` is not exposed.
        let ungranted = Panel::new::<Panel>(
            "plugin-denied",
            Sources::single(
                r#"
                const codenomad = require("@codenomad");
                module.exports = { hasPlugin() { return codenomad.plugin !== undefined; }, render() { return null; } };
                "#,
            ),
            &[Permission::SessionContext],
            Context::default(),
            Rc::new(Lent::default()),
        );
        assert_eq!(
            ungranted.script().query("hasPlugin", []).unwrap(),
            Data::Bool(false)
        );
    }
}
