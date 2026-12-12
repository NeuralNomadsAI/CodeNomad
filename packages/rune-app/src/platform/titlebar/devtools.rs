use crate::{State, strings};
use rune::{Cx, El, ScrollSpec, Tx, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
};
use std::{fmt::Write, rc::Rc};

pub(super) type Window = (rune::WindowHandle, Rc<()>);

#[derive(Default)]
struct Snapshot {
    lifetime: Rc<()>,
    tree: String,
    locale: &'static str,
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    if rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot open or close the developer tools window",
    ) {
        return;
    }
    if let Some((window, lifetime)) = s.titlebar_menu.devtools.take()
        && Rc::strong_count(&lifetime) > 1
    {
        window.close();
        return;
    }
    tx.read_elements(|s: &mut State, elements, _| {
        let locale = crate::settings::app_locale(s);
        let mut snapshot = Snapshot {
            locale,
            ..Snapshot::default()
        };
        for el in elements
            .iter()
            .filter(|el| el.key.is_some() && !el.exiting)
            .take(1000)
        {
            let [x, y, width, height] = el.rect;
            let _ = snapshot.tree.write_fmt(format_args!(
                "{}  [{}]  ({x:.1}, {y:.1})  {width:.1} × {height:.1}\n",
                el.path, el.role,
            ));
        }
        let title = strings::with_locale(locale, || strings::t("window.menu.native.devTools"));
        let spec = rune_theme_codenomad::settings::spec(title, Snapshot::default, view);
        let lifetime = snapshot.lifetime.clone();
        let window = rune::open_window(
            rune_theme_codenomad::shell::window(rune::WindowSpec::new("developer-tools", spec))
                .state(snapshot),
        );
        s.titlebar_menu.devtools = Some((window, lifetime));
    });
}

fn view(snapshot: &Snapshot, cx: &mut Cx<Snapshot>) -> El {
    layout::render(cx, |_| {
        col()
            .full_width()
            .full_height()
            .reading_surface()
            .pad(Space::Lg)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rune_theme_codenomad::settings::log_block(&snapshot.tree))
            .hover_scrollbar()
    })
    .locale_direction(snapshot.locale)
}
