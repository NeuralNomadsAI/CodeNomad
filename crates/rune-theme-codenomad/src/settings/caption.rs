use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    tokens,
    window_control::{CloseKind, close_button},
};
use rune::{Cx, El, Icon, Titlebar, Tx, text};
use rune_kit::WindowTitlebar;

pub fn spec() -> Titlebar {
    Titlebar::new(height()).controls(false)
}

fn height() -> f32 {
    tokens(layout::dark()).length(Length::Chrome).px()
}

pub fn bar<S: 'static>(
    cx: &mut Cx<S>,
    locale: &str,
    title: &str,
    [minimize, maximize, close]: [&str; 3],
    on_close: fn(&mut S, &mut Tx),
) -> Option<El> {
    let insets = cx.chrome_insets();
    if insets.height <= 0.0 {
        return None;
    }
    let dark = layout::dark();
    let t = tokens(dark);
    let button = |icon: &'static Icon, label: &str, action: fn(&mut S, &mut Tx)| {
        super::header_icon_button(icon, label, label, false, action)
    };
    Some(
        WindowTitlebar::from_insets(insets)
            .key("preferences-caption")
            .height(height())
            .leading_padding(t.space(Space::Md).px())
            .direction(if crate::catalogue::direction(locale) == "rtl" {
                rune::Direction::Rtl
            } else {
                rune::Direction::Ltr
            })
            .fill(t.color("surface-shade-strong"))
            .leading(text(title).text_role(TextRole::Small).truncate())
            .trailing(button(&MINUS, minimize, |_, tx| {
                if !crate::automation::refuse_native_activation(
                    "Automation cannot minimize Settings",
                ) {
                    tx.minimize();
                }
            }))
            .trailing(
                button(&MAXIMIZE, maximize, |_, tx| {
                    if !crate::automation::refuse_native_activation(
                        "Automation cannot maximize or restore Settings",
                    ) {
                        tx.toggle_maximized();
                    }
                })
                .key("preferences-maximize"),
            )
            .trailing(
                close_button(CloseKind::Window, close, on_close).key("preferences-caption-close"),
            )
            .build(&crate::kit(dark)),
    )
}

static MINUS: Icon = Icon {
    name: "lucide-minus",
    view: 24.0,
    body: r#"<path d="M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

static MAXIMIZE: Icon = Icon {
    name: "lucide-maximize-2",
    view: 24.0,
    body: r#"<path d="M15 3h6v6m0-6-7 7M9 21H3v-6m0 6 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximize_uses_the_localized_name_and_solid_glyph() {
        let caption = spec();
        assert!(!caption.has_controls());
        assert_eq!(MAXIMIZE.name, "lucide-maximize-2");
        let mut rt = rune::Runtime::new(
            (),
            |_, cx| {
                let labels = ["minimize", "maximize", "close"].map(|action| {
                    crate::catalogue::message("fr", &format!("window.controls.{action}")).unwrap()
                });
                let title = crate::catalogue::message("fr", "settings.title").unwrap();
                layout::render(cx, |cx| {
                    bar(cx, "fr", title, labels, |_, _| {}).unwrap_or_else(rune::el)
                })
            },
            (760.0, 560.0),
            rune::Env::new(true, 1.0),
        );
        let mut insets = rune::ChromeInsets::default();
        insets.height = caption.height();
        rt.set_chrome_insets(insets);
        rt.frame(0.0);
        let controls = rt.elements();
        let maximize = controls
            .iter()
            .find(|el| el.key.as_deref() == Some("preferences-maximize"))
            .unwrap();
        assert_eq!(maximize.role, "button");
        assert_eq!(
            maximize.label.as_deref(),
            crate::catalogue::message("fr", "window.controls.maximize")
        );
    }
}
