use super::*;
use std::sync::Mutex;

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn caption_labels_match_solid_in_every_locale() {
    use rune::labels::Label;
    let locales = crate::catalogue::SUPPORTED_LOCALES;
    for locale in locales {
        for (label, suffix) in [
            (Label::Minimize, "minimize"),
            (Label::Maximize, "maximize"),
            (Label::Restore, "maximize"),
            (Label::Close, "close"),
        ] {
            let key = format!("window.controls.{suffix}");
            let expected = crate::catalogue::message(locale, &key).unwrap();
            assert_eq!(
                native_label(locale, label),
                Some(expected),
                "{locale} {key}"
            );
            if *locale != "en" {
                assert_ne!(Some(expected), crate::catalogue::message("en", &key));
            }
        }
    }
    assert_eq!(
        native_label("fr", Label::Maximize),
        Some("Agrandir ou restaurer la fenêtre")
    );
    for locale in locales {
        for (name, key) in [
            ("File", "window.menu.file"),
            ("Edit", "window.menu.edit"),
            ("View", "window.menu.view"),
            ("Window", "window.menu.window"),
            ("Help", "window.menu.help"),
        ] {
            assert_eq!(
                native_label(locale, Label::Menu(name)),
                crate::catalogue::message(locale, key),
                "{locale} {key}"
            );
        }
        for (label, key) in [
            (Label::TextInput, "window.input.text"),
            (Label::PasswordInput, "window.input.password"),
        ] {
            let expected = crate::catalogue::message(locale, key).unwrap();
            assert!(!expected.trim().is_empty(), "{locale} {key} empty");
            assert_eq!(
                native_label(locale, label),
                Some(expected),
                "{locale} {key}"
            );
            if *locale != "en" {
                assert_ne!(Some(expected), crate::catalogue::message("en", key));
            }
        }
    }
    let _locale_guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct RestoreEn;
    impl Drop for RestoreEn {
        fn drop(&mut self) {
            native_locale("en");
        }
    }
    let _restore = RestoreEn;
    let _app = app(
        AppSpec::new("test", (100.0, 100.0), || (), |_, _| rune::el()),
        |_, _| CloseResponse::Close,
        |_, _| {},
        false,
        "fr",
    );
    assert_eq!(
        rune::labels::label(Label::Close),
        crate::catalogue::message("fr", "window.controls.close").unwrap()
    );
    assert_eq!(
        rune::labels::label(Label::TextInput),
        crate::catalogue::message("fr", "window.input.text").unwrap()
    );
    assert_eq!(
        rune::labels::label(Label::PasswordInput),
        crate::catalogue::message("fr", "window.input.password").unwrap()
    );
}

#[test]
fn macos_default_menu_labels_match_catalogue_in_every_locale() {
    use rune::labels::Label;
    let items = [
        (
            Label::About("codenomad-rune"),
            "commands.openAbout.label",
            false,
        ),
        (
            Label::Hide("codenomad-rune"),
            "window.menu.native.hide",
            false,
        ),
        (Label::HideOthers, "window.menu.native.hideOthers", false),
        (Label::ShowAll, "window.menu.native.showAll", false),
        (
            Label::Quit("codenomad-rune"),
            "window.menu.native.quit",
            false,
        ),
        // Spanish and Portuguese legitimately translate "Zoom" as "Zoom".
        (Label::Zoom, "window.menu.native.zoom", true),
        (
            Label::BringAllToFront,
            "window.menu.native.bringAllToFront",
            false,
        ),
    ];
    for locale in crate::catalogue::SUPPORTED_LOCALES {
        for (label, key, allow_same_as_en) in items {
            let expected = crate::catalogue::message(locale, key).unwrap();
            assert!(!expected.trim().is_empty(), "{locale} {key} empty");
            assert_eq!(
                native_label(locale, label),
                Some(expected),
                "{locale} {key}"
            );
            if *locale != "en" && !allow_same_as_en {
                assert_ne!(
                    Some(expected),
                    crate::catalogue::message("en", key),
                    "{locale} {key}"
                );
            }
        }
    }
    let _locale_guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct RestoreEn;
    impl Drop for RestoreEn {
        fn drop(&mut self) {
            native_locale("en");
        }
    }
    let _restore = RestoreEn;
    native_locale("fr");
    for (label, key, _) in items {
        assert_eq!(
            rune::labels::label(label),
            crate::catalogue::message("fr", key).unwrap(),
            "fr {key}"
        );
    }
}

#[test]
fn secondary_windows_use_standard_chrome_without_full_size_traffic_light_overlap() {
    let spec = AppSpec::new(
        "Settings",
        (640.0, 480.0),
        || std::cell::Cell::new(None::<f32>),
        |slot, cx| {
            slot.set(Some(cx.titlebar_inset()));
            rune::el()
        },
    );
    let win = window(rune::WindowSpec::new("settings", spec));
    assert_eq!(
        win.app.release_gpu_minimized,
        Some(MINIMIZED_GPU_RELEASE_DELAY)
    );
    let mut rt = win
        .app
        .headless_runtime((640.0, 480.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert_eq!(rt.state.get(), Some(0.0));
}

#[test]
fn main_app_releases_gpu_when_minimized() {
    let _locale_guard = LOCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let built = app(
        AppSpec::new("CodeNomad", (800.0, 600.0), || (), |_, _| rune::el()),
        |_, _| CloseResponse::Close,
        |_, _| {},
        false,
        "en",
    );
    assert_eq!(
        built.release_gpu_minimized,
        Some(MINIMIZED_GPU_RELEASE_DELAY)
    );
}

#[test]
fn enter_activates_a_caption_menu() {
    let mut rt = rune::Runtime::new(
        0_usize,
        |_, _| titlebar_menu("View", |count: &mut usize, _| *count += 1).key("view-menu"),
        (180.0, 100.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("view-menu", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.01);
    assert_eq!(rt.state, 1);
}

#[test]
fn panel_tabs_web_mirror_groups_tabs_under_tablist() {
    let mut rt = rune::Runtime::new(
        0_usize,
        |chosen, _| {
            panel_tabs("Right panel", &["Status", "Files"], *chosen, |s, i, _| {
                *s = i;
            })
        },
        (280.0, 60.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    let tablist_index = items
        .iter()
        .position(|e| e["o"] == "tablist" && e["t"] == "Right panel")
        .unwrap_or_else(|| panic!("missing panel tablist in web mirror: {}", rt.a11y_json()));
    let tabs: Vec<_> = items.iter().filter(|e| e["o"] == "tab").collect();
    assert_eq!(tabs.len(), 2, "real web mirror: {}", rt.a11y_json());
    assert!(
        tabs.iter().all(|tab| {
            let mut ancestor = tab["a"].as_u64().map(|index| index as usize);
            while let Some(index) = ancestor {
                if index == tablist_index {
                    return true;
                }
                ancestor = items[index]["a"].as_u64().map(|next| next as usize);
            }
            false
        }),
        "panel tabs must be grouped inside tablist: {}",
        rt.a11y_json()
    );
    assert!(
        tabs.iter()
            .any(|tab| tab["t"] == "Status" && tab["se"] == true)
    );
    assert!(
        tabs.iter()
            .any(|tab| tab["t"] == "Files" && tab["se"] == false)
    );
}
