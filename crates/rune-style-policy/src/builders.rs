//! Track the Kit builders returned by the theme, not unrelated methods with the same names.
use super::{ident_name, path_names};
use std::{collections::HashMap, rc::Rc};
use syn::{Block, Expr, ExprMethodCall, Ident, Local, Pat, Stmt};

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Theme,
    Layout,
    Constructor,
    Builder,
}

#[derive(Clone, Default)]
pub struct Bindings(HashMap<String, Origin>, Option<Rc<Bindings>>);

impl Bindings {
    pub(super) fn child(&self) -> Self {
        Self(HashMap::new(), Some(Rc::new(self.clone())))
    }

    fn scope<'a, 'p>(&'a self, mut path: &'p [String]) -> Option<(&'a Self, &'p [String])> {
        let mut scope = self;
        while let Some((segment, rest)) = path.split_first() {
            match segment.as_str() {
                "crate" => {
                    while let Some(parent) = scope.1.as_deref() {
                        scope = parent;
                    }
                }
                "super" => scope = scope.1.as_deref()?,
                "self" => {}
                _ => break,
            }
            path = rest;
        }
        Some((scope, path))
    }

    pub(super) fn glob(&mut self, prefix: &[String]) {
        if let Some((scope, [])) = self.scope(prefix) {
            let names = scope.0.clone();
            self.0.extend(names);
        }
    }

    fn resolve(&self, path: &[String]) -> Option<Origin> {
        let (scope, path) = self.scope(path)?;
        let (first, rest) = path.split_first()?;
        let mut origin = match first.as_str() {
            "rune_theme_codenomad" => Origin::Theme,
            _ => *scope.0.get(first)?,
        };
        for segment in rest {
            origin = match (origin, segment.as_str()) {
                (_, "self") => origin,
                (Origin::Theme, "layout") => Origin::Layout,
                (
                    Origin::Layout,
                    "field"
                    | "hinted_field"
                    | "literal_field"
                    | "hinted_literal_field"
                    | "textarea"
                    | "hinted_textarea"
                    | "dialog"
                    | "waiting_dialog",
                ) => Origin::Constructor,
                _ => return None,
            };
        }
        Some(origin)
    }

    pub(super) fn import(&mut self, path: &[String], alias: &syn::Ident) {
        let name = ident_name(alias);
        let name = if name == "self" && path.len() > 1 {
            path[path.len() - 2].clone()
        } else {
            name
        };
        if let Some(origin) = self.resolve(path) {
            self.0.insert(name, origin);
        } else {
            self.0.remove(&name);
        }
    }

    fn tail(&self, block: &Block) -> Option<Origin> {
        let (Stmt::Expr(expr, None), preceding) = block.stmts.split_last()? else {
            return None;
        };
        let mut scope = self.clone();
        for stmt in preceding {
            if let Stmt::Local(local) = stmt {
                scope.bind(local);
            }
        }
        scope.origin(expr)
    }

    fn origin(&self, expr: &Expr) -> Option<Origin> {
        match expr {
            Expr::Block(b) => self.tail(&b.block),
            Expr::If(i) => self
                .tail(&i.then_branch)
                .or_else(|| self.origin(&i.else_branch.as_ref()?.1)),
            Expr::Match(m) => m.arms.iter().find_map(|arm| self.origin(&arm.body)),
            Expr::Paren(p) => self.origin(&p.expr),
            Expr::Group(g) => self.origin(&g.expr),
            Expr::Path(p) => self.resolve(&path_names(&p.path)),
            Expr::Call(c) if self.origin(&c.func) == Some(Origin::Constructor) => {
                Some(Origin::Builder)
            }
            Expr::MethodCall(m) if m.method != "build" => self.origin(&m.receiver),
            _ => None,
        }
    }

    pub(super) fn bind(&mut self, local: &Local) {
        let mut pat = &local.pat;
        while let Pat::Type(t) = pat {
            pat = &t.pat;
        }
        if let Pat::Ident(pat) = pat {
            self.assign(&pat.ident, local.init.as_ref().map(|i| i.expr.as_ref()));
        }
    }

    pub(super) fn assign(&mut self, ident: &Ident, value: Option<&Expr>) {
        let name = ident_name(ident);
        if let Some(origin) = value.and_then(|expr| self.origin(expr)) {
            self.0.insert(name, origin);
        } else {
            self.0.remove(&name);
        }
    }

    pub(super) fn visual_override(&self, call: &ExprMethodCall) -> bool {
        matches!(
            ident_name(&call.method).as_str(),
            "width"
                | "fit"
                | "large"
                | "plain"
                | "scroll_bar"
                | "header"
                | "close_button"
                | "close_variant"
                | "body_padded"
                | "height"
                | "max_height"
                | "rows"
                | "auto_grow"
                | "text_style"
                | "leading_icon_size"
                | "scroll_bar_styled"
                | "layer_margin"
                | "footer_fill"
        ) && self.origin(&call.receiver) == Some(Origin::Builder)
    }
}

#[cfg(test)]
mod tests {
    use crate::{check, check_module};

    #[test]
    fn builder_dimensions_follow_imports_and_local_bindings() {
        for code in [
            "use rune_theme_codenomad::layout as ui; fn v(){ui::textarea(e).label(name).rows(8);}",
            "use rune_theme_codenomad::{layout::{field as f}}; fn v(){let input=f(e); input.width(Some(w));}",
            "fn v(){let dialog=rune_theme_codenomad::layout::waiting_dialog(k,t); dialog.height(h);}",
            "use rune_theme_codenomad::layout; fn v(){layout::dialog(k,t,c,f).open(true).fit();}",
            "pub use rune_theme_codenomad::tokens as palette;",
            "fn v(){ <rune::El>::padding(el, pad); }",
            "fn v(){ matches!(x, _ if { use rune_theme_codenomad::layout as ui; ui::field(e).height(h); true }); }",
            "fn v(){ custom::vec!(item); }",
            "fn v(){ el.mirror_in_rtl(); }",
            "fn v(){ el.scale(factor); }",
            "use rune_theme_codenomad::layout; mod m {use super::layout; fn v(){layout::field(e).large();}}",
            "use rune_theme_codenomad::layout; mod m {use super::*; fn v(){layout::textarea(e).plain();}}",
            "use rune_theme_codenomad::layout; mod m {fn v(){crate::layout::field(e).large();}}",
            "use rune_theme_codenomad::layout; mod m {use crate::*; fn v(){layout::field(e).height(h);}}",
            "use rune_theme_codenomad::layout; mod m {mod n {use super::super::*; fn v(){layout::textarea(e).rows(n);}}}",
            "use rune_theme_codenomad::layout; fn v(){let f: _ = if x {layout::field(e)} else {layout::literal_field(e)}; f.width(w);}",
            "use rune_theme_codenomad::layout; fn v(){let f; f = match x { _ => {layout::field(e)} }; f.height(h);}",
            "fn v(){let _ = vec![rune_theme_codenomad::tokens(true); 1];}",
            "use rune_theme_codenomad::layout; fn v(){ matches!(x, _ if layout::field(e).height(h).valid()); }",
        ] {
            assert!(!check(code).unwrap().is_empty(), "{code}");
        }
        let domain = "use rune_theme_codenomad::layout; fn v(){let input=layout::field(e);
            {let input=model.field(e); input.width(3);} model.rows(8); grid.height(h);}";
        assert!(check(domain).unwrap().is_empty());
        assert!(
            check("use rune_theme_codenomad::layout::field; mod m {fn v(){field().width(w);}}")
                .unwrap()
                .is_empty()
        );
        assert!(check("use rune_theme_codenomad::layout; fn v(){let f=layout::field(e);let f: Model=model;f.width(w);}").unwrap().is_empty());
        assert!(
            check("fn v(){ header.scale(HeaderScale::Title); button.mirror_in_rtl(true); }")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn git_controls_are_domain_scoped() {
        let check_file =
            |path, source: &str| check_module(path, source, None).map(|(errors, _)| errors);
        for code in [
            "use rune_theme_codenomad::{git_panel as theme};",
            "fn v(){rune_theme_codenomad::git_panel::file_row(false);}",
        ] {
            assert!(
                check_file("src/git/view.rs".as_ref(), code)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                !check_file("src/files/view.rs".as_ref(), code)
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(!check("use rune_theme_codenomad as ui;").unwrap().is_empty());
        assert!(
            !check_file(
                "src/git/view.rs".as_ref(),
                "pub use rune_theme_codenomad::git_panel as shared;"
            )
            .unwrap()
            .is_empty()
        );
    }
}
