//! Track the Kit builders returned by the theme, not unrelated methods with the same names.
use super::{ident_name, path_names};
use std::collections::HashMap;
use syn::{Expr, ExprMethodCall, Local, Pat};

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Theme,
    Layout,
    Constructor,
    Builder,
}

#[derive(Clone, Default)]
pub(super) struct Bindings(HashMap<String, Origin>);

impl Bindings {
    fn resolve(&self, path: &[String]) -> Option<Origin> {
        let (first, rest) = path.split_first()?;
        let mut origin = match first.as_str() {
            "rune_theme_codenomad" => Origin::Theme,
            _ => *self.0.get(first)?,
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

    fn origin(&self, expr: &Expr) -> Option<Origin> {
        match expr {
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
        let Pat::Ident(pat) = &local.pat else { return };
        let name = ident_name(&pat.ident);
        if let Some(origin) = local.init.as_ref().and_then(|i| self.origin(&i.expr)) {
            self.0.insert(name, origin);
        } else {
            self.0.remove(&name);
        }
    }

    pub(super) fn visual_override(&self, call: &ExprMethodCall) -> bool {
        matches!(
            ident_name(&call.method).as_str(),
            "width"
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
    use crate::{check, check_file};

    #[test]
    fn builder_dimensions_follow_imports_and_local_bindings() {
        for code in [
            "use rune_theme_codenomad::layout as ui; fn v(){ui::textarea(e).label(name).rows(8);}",
            "use rune_theme_codenomad::{layout::{field as f}}; fn v(){let input=f(e); input.width(Some(w));}",
            "fn v(){let dialog=rune_theme_codenomad::layout::waiting_dialog(k,t); dialog.height(h);}",
            "pub use rune_theme_codenomad::tokens as palette;",
            "fn v(){ <rune::El>::padding(el, pad); }",
            "fn v(){ matches!(x, _ if { use rune_theme_codenomad::layout as ui; ui::field(e).height(h); true }); }",
            "fn v(){ custom::vec!(item); }",
            "fn v(){ el.mirror_in_rtl(); }",
            "fn v(){ el.scale(factor); }",
        ] {
            assert!(!check(code).unwrap().is_empty(), "{code}");
        }
        let domain = "use rune_theme_codenomad::layout; fn v(){let input=layout::field(e);
            {let input=model.field(e); input.width(3);} model.rows(8); grid.height(h);}";
        assert!(check(domain).unwrap().is_empty());
        assert!(
            check("fn v(){ header.scale(HeaderScale::Title); button.mirror_in_rtl(true); }")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn git_controls_are_domain_scoped() {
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
