//! Right-panel extensions written in Luau: a script describes its panel with Rune's own
//! elements and reaches the application only through `require("@codenomad")`, which holds
//! what its manifest's permissions name and nothing else.

use std::{cell::RefCell, rc::Rc};

use rune_luau::mlua::FromLua;
pub use rune_luau::{Completer, Data, HostNode, Script, ScriptOptions, Sources};

/// One capability of the application, by the name a manifest's `permissions` gives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    SessionContext,
    SessionAssetsRead,
}

impl Permission {
    pub fn name(self) -> &'static str {
        match self {
            Permission::SessionContext => "session.context",
            Permission::SessionAssetsRead => "session.assets.read",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Permission::SessionContext, Permission::SessionAssetsRead].into_iter().find(|p| p.name() == name)
    }
}

/// What every panel reads: `codenomad.context()`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Context {
    pub session_id: Option<String>,
    pub locale: String,
    pub dark: bool,
}

impl Context {
    fn data(&self) -> Data {
        Data::Map(
            [
                ("sessionId", self.session_id.clone().map_or(Data::Nil, Data::String)),
                ("locale", Data::String(self.locale.clone())),
                ("appearance", Data::from(if self.dark { "dark" } else { "light" })),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        )
    }
}

/// The application's side of each permission. A call reaches it only from a panel whose
/// manifest holds that permission; a `Completer` dropped unfinished answers `nil`.
pub trait Services {
    /// `session.assets.read`: one page of the displayed session's tool-result assets, newest
    /// first, as `{ entries = { { target, name, tool, mime, available } }, cursor }`.
    fn assets_list(&self, cursor: Option<String>, done: Completer);
    /// `session.assets.read`: one asset's text.
    fn asset_text(&self, target: Data, done: Completer);
}

const CONTEXT_CHANGED: &str = "codenomad.contextChanged";
const ASSETS_CHANGED: &str = "codenomad.assets.changed";

/// One running panel script.
pub struct Panel {
    script: Script,
    context: Rc<RefCell<Context>>,
}

impl Panel {
    /// Starts `sources` with the services `permissions` name. `options` carries the
    /// application's palette, text style and host nodes; its `setup` belongs to the panel.
    pub fn new(
        name: &str,
        sources: Sources,
        permissions: &[Permission],
        context: Context,
        services: Rc<dyn Services>,
        options: ScriptOptions,
    ) -> Self {
        let context = Rc::new(RefCell::new(context));
        let (read, assets) = (context.clone(), permissions.contains(&Permission::SessionAssetsRead));
        let options = options.setup(move |host| {
            let lua = host.lua();
            let module = lua.create_table()?;
            let read = read.clone();
            module.set("context", lua.create_function(move |_, ()| Ok(read.borrow().data()))?)?;
            module.set("contextChanged", host.signal(CONTEXT_CHANGED)?)?;
            if assets {
                let table = lua.create_table()?;
                let lend = services.clone();
                let list = host.async_function("assets.list", move |lua, args, done| {
                    let cursor = args.into_iter().next().and_then(|value| String::from_lua(value, lua).ok());
                    lend.assets_list(cursor, done);
                    Ok(())
                })?;
                table.set("list", list)?;
                let lend = services.clone();
                let text = host.async_function("assets.text", move |lua, args, done| {
                    let target = args.into_iter().next().map_or(Ok(Data::Nil), |value| Data::from_lua(value, lua))?;
                    lend.asset_text(target, done);
                    Ok(())
                })?;
                table.set("text", text)?;
                table.set("changed", host.signal(ASSETS_CHANGED)?)?;
                module.set("assets", table)?;
            }
            host.register_module("@codenomad", module)
        });
        Panel { script: Script::with_options(name, sources, options), context }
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

    /// Tells the panel the displayed session's assets changed.
    pub fn assets_changed(&self) {
        self.script.fire(ASSETS_CHANGED, []);
    }
}

#[cfg(test)]
mod tests {
    use rune::{Cx, Env, Runtime};

    use super::*;

    #[derive(Default)]
    struct Lent(RefCell<Vec<Option<String>>>);

    impl Services for Lent {
        fn assets_list(&self, cursor: Option<String>, done: Completer) {
            self.0.borrow_mut().push(cursor);
            done.complete(Data::Map([("cursor".to_owned(), Data::from("next"))].into_iter().collect()));
        }
        fn asset_text(&self, _: Data, done: Completer) {
            done.complete("text");
        }
    }

    const SOURCE: &str = r#"
        local codenomad = require("@codenomad")
        local page, seen = nil, {}
        codenomad.contextChanged:Connect(function(context) table.insert(seen, context.sessionId or "none") end)
        return {
            load = function() page = codenomad.assets.list("c1") end,
            page = function() return page end,
            assets = function() return codenomad.assets ~= nil end,
            session = function() return codenomad.context().sessionId end,
            seen = function() return table.concat(seen, ",") end,
            reach = function()
                local found = {}
                for _, name in { "io", "package", "dofile", "loadfile" } do
                    if getfenv(0)[name] ~= nil then table.insert(found, name) end
                end
                for _, name in { "execute", "getenv", "remove", "rename", "exit", "tmpname" } do
                    if os[name] ~= nil then table.insert(found, "os." .. name) end
                end
                return table.concat(found, " ")
            end,
        }
    "#;

    fn panel(permissions: &[Permission], lent: Rc<Lent>) -> Runtime<Panel> {
        let context = Context { session_id: Some("s1".into()), locale: "fr".into(), dark: true };
        let panel = Panel::new("probe", Sources::single(SOURCE), permissions, context, lent, ScriptOptions::new());
        assert!(panel.script().error().is_none(), "{:?}", panel.script().error());
        let mut rt = Runtime::new(panel, |_: &Panel, _: &mut Cx<Panel>| rune::el(), (100.0, 100.0), Env::new(true, 1.0));
        rt.poll = Some(|panel, now, tx| panel.script().poll(now, tx));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn a_script_has_no_way_to_files_processes_or_the_environment() {
        let rt = panel(&[Permission::SessionContext], Rc::default());
        assert_eq!(rt.state.script().query("reach", []).unwrap(), Data::String(String::new()));
    }

    #[test]
    fn a_panel_without_the_assets_permission_gets_no_assets_service() {
        let lent = Rc::new(Lent::default());
        let rt = panel(&[Permission::SessionContext], lent.clone());
        assert_eq!(rt.state.script().query("assets", []).unwrap(), Data::Bool(false));
        assert!(lent.0.borrow().is_empty());
    }

    #[test]
    fn a_permitted_panel_reads_a_page_through_the_application() {
        let lent = Rc::new(Lent::default());
        let mut rt = panel(&[Permission::SessionContext, Permission::SessionAssetsRead], lent.clone());
        rt.state.script().call("load", []).unwrap();
        rt.frame(0.1);
        assert_eq!(*lent.0.borrow(), [Some("c1".to_owned())]);
        assert_eq!(rt.state.script().query("page", []).unwrap().get("cursor").as_str(), Some("next"));
    }

    #[test]
    fn a_panel_follows_the_displayed_session() {
        let mut rt = panel(&[Permission::SessionContext], Rc::default());
        assert_eq!(rt.state.script().query("session", []).unwrap().as_str(), Some("s1"));
        rt.state.set_context(Context { session_id: None, locale: "fr".into(), dark: true });
        rt.state.set_context(Context { session_id: None, locale: "fr".into(), dark: true });
        rt.frame(0.1);
        assert_eq!(rt.state.script().query("session", []).unwrap(), Data::Nil);
        assert_eq!(rt.state.script().query("seen", []).unwrap().as_str(), Some("none"));
    }
}
