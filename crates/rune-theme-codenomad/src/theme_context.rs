//! Subtree-scoped render context backed by Rune's `Provided` and Rune Kit's `KitTheme`.
use crate::palettes::{PaletteKey, ResolvedPalette};
use rune::{Cx, Provided};
use rune_kit::{KitCx, KitTheme};
use std::cell::RefCell;

#[derive(Clone)]
pub(crate) struct ThemeScope {
    pub(crate) dark: bool,
    pub(crate) touch: bool,
    pub(crate) source_palette: bool,
    pub(crate) palette: Option<ResolvedPalette>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScopeKey {
    dark: bool,
    touch: bool,
    source_palette: bool,
    palette: Option<PaletteKey>,
}

#[derive(Clone)]
struct CachedScope {
    scope: Provided<ThemeScope>,
    kit: KitTheme,
}

const SCOPE_CACHE_LIMIT: usize = 8;

/// Closure-local overrides for callers without `&mut Cx` (standalone helpers, `with_source_palette`
/// subtrees, and unit tests). Cleared while inside a `Cx`-provided render scope and restored on
/// return or panic unwind.
#[derive(Clone, Default)]
pub(crate) struct LocalOverrides {
    dark: Option<bool>,
    touch: Option<bool>,
    source_palette: Option<bool>,
    palette: Option<Option<ResolvedPalette>>,
}

impl LocalOverrides {
    fn is_empty(&self) -> bool {
        self.dark.is_none()
            && self.touch.is_none()
            && self.source_palette.is_none()
            && self.palette.is_none()
    }
}

thread_local! {
    static OVERRIDES: RefCell<LocalOverrides> = const {
        RefCell::new(LocalOverrides {
            dark: None,
            touch: None,
            source_palette: None,
            palette: None,
        })
    };
    static SCOPE_CACHE: RefCell<Vec<(ScopeKey, CachedScope)>> = const { RefCell::new(Vec::new()) };
    static WINDOW_SIZE: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    // Whether a reported coarse-touch mode is honored on this UI thread. Distrusted only
    // between startup and the first pointer or touch input, by the app's OS posture probe.
    static STARTUP_TOUCH_POSTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

struct RestoreWindowSize((f32, f32));

impl Drop for RestoreWindowSize {
    fn drop(&mut self) {
        WINDOW_SIZE.with(|cell| cell.set(self.0));
    }
}

pub(crate) fn window_size() -> (f32, f32) {
    WINDOW_SIZE.with(std::cell::Cell::get)
}

struct RestoreOverrides(LocalOverrides);

impl Drop for RestoreOverrides {
    fn drop(&mut self) {
        let prev = std::mem::take(&mut self.0);
        OVERRIDES.with_borrow_mut(|slot| *slot = prev);
    }
}

fn replace_overrides<T>(next: LocalOverrides, render: impl FnOnce() -> T) -> T {
    let prev = OVERRIDES.with_borrow_mut(|slot| std::mem::replace(slot, next));
    let _restore = RestoreOverrides(prev);
    render()
}

pub(crate) fn dark() -> bool {
    if let Some(dark) = OVERRIDES.with_borrow(|o| o.dark) {
        return dark;
    }
    rune::provided::<ThemeScope>().is_some_and(|scope| scope.dark)
}

pub(crate) fn touch_controls() -> bool {
    if let Some(touch) = OVERRIDES.with_borrow(|o| o.touch) {
        return touch;
    }
    rune::provided::<ThemeScope>().is_some_and(|scope| scope.touch)
}

/// Rune's coarse-touch mode after the startup touch posture policy. `reported` is what the
/// window reports (`Cx::touch_controls`, plus `Cx::hover_none` where a caller already reads it).
pub(crate) fn resolve_touch_controls(reported: bool) -> bool {
    reported && STARTUP_TOUCH_POSTURE.with(|trusted| trusted.get())
}

/// Stops honoring a reported coarse-touch mode: the OS posture behind it may be reading an
/// input-injection device instead of touch hardware. Effective until
/// [`trust_startup_touch_posture`] latches.
pub(crate) fn distrust_startup_touch_posture() {
    STARTUP_TOUCH_POSTURE.with(|trusted| trusted.set(false));
}

/// Restores Rune's reported mode for the rest of the UI thread, on the first pointer or touch
/// input.
pub(crate) fn trust_startup_touch_posture() {
    STARTUP_TOUCH_POSTURE.with(|trusted| trusted.set(true));
}

#[cfg(test)]
pub(crate) fn reset_startup_touch_posture() {
    trust_startup_touch_posture();
}

pub(crate) fn source_palette() -> bool {
    if let Some(source) = OVERRIDES.with_borrow(|o| o.source_palette) {
        return source;
    }
    rune::provided::<ThemeScope>().is_some_and(|scope| scope.source_palette)
}

pub(crate) fn current_palette() -> Option<ResolvedPalette> {
    if let Some(palette) = OVERRIDES.with_borrow(|o| o.palette.clone()) {
        return palette;
    }
    rune::provided::<ThemeScope>().and_then(|scope| scope.palette.clone())
}

pub(crate) fn with_dark<T>(dark: bool, render: impl FnOnce() -> T) -> T {
    let mut next = OVERRIDES.with_borrow(Clone::clone);
    next.dark = Some(dark);
    replace_overrides(next, render)
}

pub(crate) fn with_touch_controls<T>(touch: bool, render: impl FnOnce() -> T) -> T {
    let mut next = OVERRIDES.with_borrow(Clone::clone);
    next.touch = Some(touch);
    replace_overrides(next, render)
}

pub(crate) fn with_source_palette<T>(render: impl FnOnce() -> T) -> T {
    let mut next = OVERRIDES.with_borrow(Clone::clone);
    next.source_palette = Some(true);
    replace_overrides(next, render)
}

pub(crate) fn with_palette<T>(palette: Option<ResolvedPalette>, render: impl FnOnce() -> T) -> T {
    let mut next = OVERRIDES.with_borrow(Clone::clone);
    next.palette = Some(palette);
    replace_overrides(next, render)
}

/// Captures active closure-local overrides for deferred virtual-row builders.
/// Returns `None` with zero allocations in the normal `Cx::provide` fast path.
pub(crate) fn capture_overrides() -> Option<LocalOverrides> {
    OVERRIDES.with_borrow(|o| (!o.is_empty()).then(|| o.clone()))
}

pub(crate) fn with_captured_overrides<T>(
    overrides: Option<&LocalOverrides>,
    render: impl FnOnce() -> T,
) -> T {
    match overrides {
        Some(overrides) => replace_overrides(overrides.clone(), render),
        None if OVERRIDES.with_borrow(LocalOverrides::is_empty) => render(),
        None => replace_overrides(LocalOverrides::default(), render),
    }
}

fn cached_scope(scope: ThemeScope) -> CachedScope {
    let key = ScopeKey {
        dark: scope.dark,
        touch: scope.touch,
        source_palette: scope.source_palette,
        palette: scope.palette.as_ref().map(ResolvedPalette::cache_key),
    };
    let hit = SCOPE_CACHE.with_borrow_mut(|entries| {
        let pos = entries.iter().position(|(k, _)| *k == key)?;
        let entry = entries.remove(pos);
        let cloned = entry.1.clone();
        entries.push(entry);
        Some(cloned)
    });
    if let Some(entry) = hit {
        return entry;
    }
    let built_kit = replace_overrides(
        LocalOverrides {
            dark: Some(scope.dark),
            touch: Some(scope.touch),
            source_palette: Some(scope.source_palette),
            palette: Some(scope.palette.clone()),
        },
        || crate::kit(scope.dark).clone(),
    );
    let entry = CachedScope {
        scope: Provided::new(scope),
        kit: KitTheme::fixed(built_kit),
    };
    SCOPE_CACHE.with_borrow_mut(|entries| {
        if let Some(pos) = entries.iter().position(|(k, _)| *k == key) {
            entries.remove(pos);
        }
        if entries.len() >= SCOPE_CACHE_LIMIT {
            entries.remove(0);
        }
        entries.push((key, entry.clone()));
    });
    entry
}

/// Installs Rune's subtree `ThemeScope`, Rune Kit's `KitTheme`, inherited ink, shared keyboard
/// focus mode, and CodeNomad's anchored help look for a window or subtree render.
pub(crate) fn render_with_scope<S, T>(
    cx: &mut Cx<S>,
    dark: bool,
    palette: Option<ResolvedPalette>,
    build: impl FnOnce(&mut Cx<S>) -> T,
) -> T {
    let touch = resolve_touch_controls(cx.touch_controls() || cx.hover_none());
    let prev_size = WINDOW_SIZE.with(|cell| cell.replace(cx.window_size()));
    let _restore_size = RestoreWindowSize(prev_size);
    let source = source_palette();
    let entry = cached_scope(ThemeScope {
        dark,
        touch,
        source_palette: source,
        palette,
    });
    replace_overrides(LocalOverrides::default(), || {
        cx.web_focus();
        cx.provide(&entry.scope, |cx| {
            cx.with_kit(&entry.kit, |cx| {
                cx.foreground(crate::tokens(dark).color("text-primary"));
                cx.help_look(crate::layout::tooltip_look(dark).on_focus(!touch));
                build(cx)
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palettes::{ColorField, PaletteKey, built_in, custom, increased_contrast};
    use rune::{Env, Runtime, ScrollSpec, col, memo, text};
    use std::{
        borrow::Cow,
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[test]
    fn render_provides_theme_scope_and_kit_theme_across_virtual_rows_and_memos() {
        struct App {
            dark: bool,
            palette: Option<ResolvedPalette>,
            memo_builds: Rc<Cell<usize>>,
            kit_seen: Rc<RefCell<Vec<(bool, rune::Color)>>>,
            row_seen: Rc<RefCell<Vec<(bool, bool, Option<PaletteKey>)>>>,
        }

        let memo_builds = Rc::new(Cell::new(0));
        let kit_seen = Rc::new(RefCell::new(Vec::new()));
        let row_seen = Rc::new(RefCell::new(Vec::new()));

        let first = built_in()
            .iter()
            .find(|p| p.dark)
            .expect("built-in dark palette");
        let contrast = increased_contrast(Some(first), true).expect("high-contrast dark palette");
        let custom_palette = custom(
            Some("scoped-custom"),
            true,
            false,
            first
                .colors()
                .with(ColorField::SurfaceBase, "#102820")
                .expect("valid hex"),
        );

        let mut rt = Runtime::new(
            App {
                dark: true,
                palette: Some(ResolvedPalette::BuiltIn(first)),
                memo_builds: Rc::clone(&memo_builds),
                kit_seen: Rc::clone(&kit_seen),
                row_seen: Rc::clone(&row_seen),
            },
            |s: &App, cx: &mut Cx<App>| {
                crate::settings::render(cx, s.dark, s.palette.clone(), |cx| {
                    let provided_kit = cx.kit();
                    assert_eq!(provided_kit.dark, s.dark);
                    assert_eq!(
                        provided_kit.c.layer_01,
                        crate::kit(s.dark).c.layer_01,
                        "KitCx::kit must match CodeNomad kit for active palette"
                    );
                    s.kit_seen
                        .borrow_mut()
                        .push((provided_kit.dark, provided_kit.c.layer_01));

                    let builds = Rc::clone(&s.memo_builds);
                    let card = memo("scoped-card", 0u8, move || {
                        builds.set(builds.get() + 1);
                        text("card")
                    });

                    let list = col()
                        .key("rows-viewport")
                        .size(200.0, 120.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            crate::layout::session_rows(
                                1,
                                |_: &App, _, key| key.push_str("row-0"),
                                |s: &App, _| {
                                    let dark = crate::layout::dark();
                                    let touch = crate::layout::touch_controls();
                                    let key = crate::palettes::active(dark).map(|p| p.cache_key());
                                    s.row_seen.borrow_mut().push((dark, touch, key));
                                    text("row").h(28.0)
                                },
                            )
                            .key("session-rows"),
                        );

                    col().w_full().h_full().child(card).child(list)
                })
            },
            (240.0, 200.0),
            // Host OS is light while app preference is dark.
            Env::new(false, 1.0),
        );

        rt.frame(0.0);
        assert_eq!(memo_builds.get(), 1);
        assert_eq!(
            row_seen.borrow().last().copied(),
            Some((true, false, Some(PaletteKey::BuiltIn(first.id, false))))
        );

        // Unchanged scope reuses cached Provided/KitTheme ids so plain rune::memo hits.
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert_eq!(memo_builds.get(), 1);

        // Switching to high contrast invalidates memo and propagates into virtual rows.
        rt.update(|s, _| s.palette = Some(ResolvedPalette::BuiltIn(contrast)));
        rt.frame(2.0 / 60.0);
        assert_eq!(memo_builds.get(), 2);
        assert_eq!(
            row_seen.borrow().last().copied(),
            Some((true, false, Some(PaletteKey::BuiltIn(contrast.id, true))))
        );

        // Switching to a custom palette invalidates memo and updates KitCx::kit + virtual rows.
        let custom_key = custom_palette.cache_key();
        rt.update(move |s, _| s.palette = Some(custom_palette));
        rt.frame(3.0 / 60.0);
        assert_eq!(memo_builds.get(), 3);
        assert_eq!(
            row_seen.borrow().last().copied(),
            Some((true, false, Some(custom_key)))
        );

        // Toggling touch controls propagates through Provided into deferred virtual rows.
        rt.set_touch_controls(true);
        rt.frame(4.0 / 60.0);
        assert_eq!(memo_builds.get(), 4);
        assert_eq!(
            row_seen.borrow().last().copied(),
            Some((true, true, Some(custom_key)))
        );

        // Switching app dark preference to light updates scope and KitCx::kit.
        rt.update(|s, _| {
            s.dark = false;
            s.palette = None;
        });
        rt.frame(5.0 / 60.0);
        assert_eq!(memo_builds.get(), 5);
        assert_eq!(row_seen.borrow().last().copied(), Some((false, true, None)));
        assert_eq!(kit_seen.borrow().last().map(|&(d, _)| d), Some(false));
    }

    #[test]
    fn local_overrides_compose_inside_and_outside_provided_scope_and_into_virtual_rows() {
        struct App {
            inner_override: bool,
            row_seen: Rc<RefCell<Vec<(bool, bool, bool)>>>,
        }

        let row_seen = Rc::new(RefCell::new(Vec::new()));
        let mut rt = Runtime::new(
            App {
                inner_override: false,
                row_seen: Rc::clone(&row_seen),
            },
            |s: &App, cx: &mut Cx<App>| {
                let build_tree = || {
                    col()
                        .key("tree-viewport")
                        .size(200.0, 120.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            crate::workspace_tree::rows(
                                1,
                                |_: &App, i| Cow::Owned(format!("node-{i}")),
                                |s: &App, _| {
                                    s.row_seen.borrow_mut().push((
                                        crate::layout::dark(),
                                        crate::layout::touch_controls(),
                                        crate::layout::source_palette(),
                                    ));
                                    text("file").h(24.0)
                                },
                            )
                            .key("tree-rows"),
                        )
                };
                if s.inner_override {
                    crate::layout::render(cx, |_| {
                        crate::layout::with_touch_controls(true, || {
                            crate::layout::with_source_palette(build_tree)
                        })
                    })
                } else {
                    crate::layout::with_source_palette(|| {
                        crate::layout::render(cx, |_| build_tree())
                    })
                }
            },
            (240.0, 200.0),
            Env::new(true, 1.0),
        );

        // Outer with_source_palette -> inner layout::render propagates into Provided + virtual rows.
        rt.frame(0.0);
        assert_eq!(row_seen.borrow().last().copied(), Some((true, false, true)));

        // Inner with_touch_controls + with_source_palette inside layout::render overrides Provided
        // and reaches deferred workspace_tree::rows.
        rt.update(|s, _| s.inner_override = true);
        rt.frame(1.0 / 60.0);
        assert_eq!(row_seen.borrow().last().copied(), Some((true, true, true)));

        // Panic inside closure overrides restores outer state cleanly.
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::layout::with_appearance(true, || {
                assert!(crate::layout::dark());
                panic!("unwind override");
            });
        }));
        assert!(caught.is_err());
        assert!(!crate::layout::dark());

        // Deferred callbacks captured with no overrides must mask an active outer override.
        with_dark(true, || {
            assert!(dark());
            with_captured_overrides(None, || {
                assert!(!dark());
            });
            assert!(dark());
        });
    }

    struct ResetStartupPosture;

    impl Drop for ResetStartupPosture {
        fn drop(&mut self) {
            reset_startup_touch_posture();
        }
    }

    #[test]
    fn startup_posture_is_trusted_on_a_fresh_thread() {
        std::thread::spawn(|| {
            assert!(crate::layout::resolve_touch_controls(true));
            assert!(!crate::layout::resolve_touch_controls(false));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_distrusted_startup_posture_withholds_a_reported_coarse_touch_mode_until_trusted() {
        let _reset = ResetStartupPosture;
        crate::layout::distrust_startup_touch_posture();
        assert!(!crate::layout::resolve_touch_controls(true));
        assert!(!crate::layout::resolve_touch_controls(false));
        crate::layout::trust_startup_touch_posture();
        assert!(crate::layout::resolve_touch_controls(true));
    }

    #[test]
    fn a_distrusted_startup_posture_keeps_the_rendered_scope_in_desktop_mode_until_trusted() {
        struct App {
            seen: Rc<RefCell<Vec<bool>>>,
        }
        let _reset = ResetStartupPosture;
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut rt = Runtime::new(
            App {
                seen: Rc::clone(&seen),
            },
            |s: &App, cx: &mut Cx<App>| {
                crate::layout::render(cx, |_| {
                    s.seen.borrow_mut().push(crate::layout::touch_controls());
                    text("probe")
                })
            },
            (200.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.set_touch_controls(true);
        rt.frame(0.0);
        assert_eq!(seen.borrow().last(), Some(&true));

        crate::layout::distrust_startup_touch_posture();
        rt.invalidate();
        rt.frame(0.1);
        assert_eq!(
            seen.borrow().last(),
            Some(&false),
            "frame 0 of a distrusted posture must render desktop controls"
        );

        crate::layout::trust_startup_touch_posture();
        rt.invalidate();
        rt.frame(0.2);
        assert_eq!(
            seen.borrow().last(),
            Some(&true),
            "after input the reported mode returns"
        );
    }
}
