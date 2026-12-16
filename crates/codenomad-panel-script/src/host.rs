//! Host context, viewport surfaces, `Services` trait, input-budget guard, and `@codenomad` setup.

use std::{cell::RefCell, rc::Rc};

use rune_psychoscript::{Completer, Data, HostCtx, JsError, JsResult, ScriptOptions, Val};

use crate::api::{METHODS, Method, Permission};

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
    pub(crate) fn data(&self) -> Data {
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

pub(crate) fn map<const N: usize>(fields: [(&str, Data); N]) -> Data {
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
    pub(crate) fn resolve(&self) -> Option<(rune::Pixels, [u32; 2])> {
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

pub(crate) const CONTEXT_CHANGED: &str = "codenomad.contextChanged";
pub(crate) const IMAGES_CHANGED: &str = "codenomad.images.changed";
pub(crate) const NOTES_CHANGED: &str = "codenomad.notes.changed";
pub(crate) const PLUGIN_CHANGED: &str = "codenomad.plugin.changed";
pub(crate) const VIEWPORT_CHANGED: &str = "codenomad.viewport.changed";
pub(crate) const WORKTREES_CHANGED: &str = "codenomad.worktrees.changed";
pub(crate) const REDRAW: &str = "codenomad.redraw";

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

/// Attaches the permission-filtered `@codenomad` JS module and its signals to `options`.
pub(crate) fn attach_codenomad_module(
    options: ScriptOptions,
    read: Rc<RefCell<Context>>,
    held: Vec<Permission>,
    services: Rc<dyn Services>,
) -> ScriptOptions {
    let format = services.clone();
    options.setup(move |host| {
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
    })
}
