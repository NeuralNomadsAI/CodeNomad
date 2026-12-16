//! Right-panel extensions written in JavaScript/TypeScript (PsychoScript): a script describes its
//! panel with Rune's own elements and reaches the application only through `require("@codenomad")`,
//! which holds what its manifest's permissions name and nothing else.

mod api;
mod fields;
mod host;
mod nodes;
#[cfg(test)]
mod tests;

use std::{cell::RefCell, rc::Rc};

pub use rune_psychoscript::{Completer, Data, Script, Sources};

pub use api::{Method, Permission};
pub use fields::Fields;
pub use host::{Context, Services, ViewportBuffer, ViewportSurface, data};

use fields::Shown;
use host::{
    CONTEXT_CHANGED, IMAGES_CHANGED, NOTES_CHANGED, PLUGIN_CHANGED, REDRAW, VIEWPORT_CHANGED,
    WORKTREES_CHANGED, attach_codenomad_module, map,
};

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
        let held = permissions.to_vec();
        let shown: Shown = Rc::default();
        let options = nodes::build_options::<S>(name, &held, &services, &shown, lens);
        let options = attach_codenomad_module(options, context.clone(), held, services);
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
