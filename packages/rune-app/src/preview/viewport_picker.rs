#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Preset {
    Responsive,
    Desktop,
    Tablet,
    TabletLandscape,
    Mobile,
    MobileLandscape,
}

impl Default for Preset {
    fn default() -> Self {
        Self::Responsive
    }
}

impl Preset {
    const ALL: [Self; 6] = [
        Self::Responsive,
        Self::Desktop,
        Self::Tablet,
        Self::TabletLandscape,
        Self::Mobile,
        Self::MobileLandscape,
    ];

    pub(super) fn dimensions(self) -> Option<[f64; 2]> {
        match self {
            Self::Responsive => None,
            Self::Desktop => Some([1440.0, 900.0]),
            Self::Tablet => Some([768.0, 1024.0]),
            Self::TabletLandscape => Some([1024.0, 768.0]),
            Self::Mobile => Some([390.0, 844.0]),
            Self::MobileLandscape => Some([844.0, 390.0]),
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(super) fn mobile(self) -> Option<[u32; 2]> {
        match self {
            Self::Mobile | Self::MobileLandscape => {
                self.dimensions().map(|size| size.map(|px| px as u32))
            }
            _ => None,
        }
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn fit(self, canvas: [f32; 4], clip: Option<[f32; 4]>) -> Option<Frame> {
        let [x, y, w, h] = canvas.map(f64::from);
        if ![x, y, w, h].into_iter().all(f64::is_finite) || w < 1.0 || h < 1.0 {
            return None;
        }
        let [width, height] = self.dimensions().unwrap_or([w, h]);
        let scale = (w / width).min(h / height).min(1.0);
        let x = x + (w - width * scale) / 2.0;
        let mut insets = [0.0; 4];
        if let Some(clip) = clip {
            let [left, top, clip_w, clip_h] = clip.map(f64::from);
            if ![left, top, clip_w, clip_h].into_iter().all(f64::is_finite)
                || clip_w < 1.0
                || clip_h < 1.0
            {
                return None;
            }
            // clip-path is evaluated in the iframe's unscaled coordinates.
            insets = [
                (top - y).max(0.0),
                (x + width * scale - (left + clip_w)).max(0.0),
                (y + height * scale - (top + clip_h)).max(0.0),
                (left - x).max(0.0),
            ]
            .map(|inset| inset / scale);
            if insets[1] + insets[3] >= width || insets[0] + insets[2] >= height {
                return None;
            }
        }
        Some(Frame {
            rect: [x, y, width, height],
            scale,
            insets,
        })
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) rect: [f64; 4],
    pub(super) scale: f64,
    pub(super) insets: [f64; 4],
}

fn build_picker(
    entry: &super::SessionPreview,
    open: bool,
    toggle: impl Fn(&mut crate::State, &mut rune::Tx) + 'static,
    dismiss: impl Fn(&mut crate::State, &mut rune::Tx) + 'static,
    choose: impl Fn(&mut crate::State, Preset, &mut rune::Tx) + Clone + 'static,
    layers: Option<&mut Vec<rune::El>>,
) -> Option<rune::El> {
    use crate::{State, strings::t};
    use rune_theme_codenomad::web_preview::{ViewportIcon, viewport_picker};
    const KEYS: [&str; 6] = [
        "browserFrame.viewport.responsive",
        "browserFrame.viewport.desktop",
        "browserFrame.viewport.tablet",
        "browserFrame.viewport.tabletLandscape",
        "browserFrame.viewport.mobile",
        "browserFrame.viewport.mobileLandscape",
    ];
    let labels = KEYS.map(t);
    let selected = Preset::ALL
        .iter()
        .position(|&preset| preset == entry.viewport)?;
    let device = match entry.viewport {
        Preset::Responsive => ViewportIcon::Responsive,
        Preset::Desktop => ViewportIcon::Desktop,
        Preset::Tablet => ViewportIcon::Tablet,
        Preset::Mobile => ViewportIcon::Mobile,
        Preset::TabletLandscape | Preset::MobileLandscape => ViewportIcon::Landscape,
    };
    let hint = if cfg!(target_os = "windows") {
        "browser.viewport.emulationHint"
    } else if cfg!(any(target_os = "macos", target_os = "linux")) {
        "browser.viewport.webkitEmulationHint"
    } else {
        "browser.viewport.dimensionsOnly"
    };
    Some(viewport_picker(
        t("browserFrame.viewport"),
        t(hint),
        &labels,
        (labels[selected], device),
        open,
        toggle,
        dismiss,
        move |s: &mut State, label: &str, tx| {
            if let Some(i) = labels.iter().position(|&choice| choice == label) {
                choose(s, Preset::ALL[i], tx);
            }
        },
        layers,
    ))
}

pub(super) fn view(
    s: &crate::State,
    entry: &super::SessionPreview,
    layers: Option<&mut Vec<rune::El>>,
) -> Option<rune::El> {
    use crate::screen;
    let scope = &s.input_scope;
    let select_scope = scope.clone();
    build_picker(
        entry,
        super::viewport_picker_open(s),
        screen::action_tx(scope, |s, tx| {
            s.preview.viewport_picker_scope =
                (!super::viewport_picker_open(s)).then(|| s.input_scope.clone());
            super::sync(s);
            tx.instant();
        }),
        screen::action_tx(scope, |s, tx| {
            s.preview.viewport_picker_scope = None;
            super::sync(s);
            tx.instant();
        }),
        move |s, preset, tx| {
            if !s.current_scope(&select_scope) || !super::viewport_picker_open(s) {
                return;
            }
            if let Some(session) = super::active_session_id(s)
                && let Some(entry) = s.preview.sessions.get_mut(&session)
            {
                entry.viewport = preset;
            }
            s.preview.viewport_picker_scope = None;
            super::sync(s);
            tx.instant();
        },
        layers,
    )
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn view_detached(
    entry: &super::SessionPreview,
    open: bool,
    layers: Option<&mut Vec<rune::El>>,
) -> Option<rune::El> {
    build_picker(
        entry,
        open,
        |s, tx| {
            if let Some(detached) = &mut s.preview.detached {
                detached.viewport_picker_open = !detached.viewport_picker_open;
            }
            super::sync(s);
            tx.instant();
        },
        |s, tx| {
            if let Some(detached) = &mut s.preview.detached {
                detached.viewport_picker_open = false;
            }
            super::sync(s);
            tx.instant();
        },
        |s, preset, tx| {
            let Some(session_id) = s.preview.detached.as_mut().map(|detached| {
                detached.viewport_picker_open = false;
                detached.session_id.clone()
            }) else {
                return;
            };
            if let Some(entry) = s.preview.sessions.get_mut(&session_id) {
                entry.viewport = preset;
            }
            super::sync(s);
            tx.instant();
        },
        layers,
    )
}

pub(crate) fn overlays(s: &crate::State, layers: &mut Vec<rune::El>) {
    if super::viewport_picker_open(s)
        && !super::is_active_sidecar(s)
        && super::is_showing_for_active_session(s)
        && !super::is_occluded(s)
        && super::conflict_for_active(s).is_none()
        && !crate::shell::launcher_replaces_project(s)
        && let Some(id) = super::active_session_id(s)
        && let Some(entry) = s.preview.sessions.get(&id)
    {
        let _ = view(s, entry, Some(layers));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_viewports_keep_css_pixels_inside_the_canvas_and_responsive_restores_it() {
        let canvas = [48.0, 96.0, 320.0, 410.0];
        for (preset, css) in Preset::ALL.into_iter().zip([
            [320.0, 410.0],
            [1440.0, 900.0],
            [768.0, 1024.0],
            [1024.0, 768.0],
            [390.0, 844.0],
            [844.0, 390.0],
        ]) {
            let frame = preset.fit(canvas, None).unwrap();
            let [x, y, width, height] = frame.rect;
            assert_eq!([width, height], css);
            assert_eq!(y, 96.0);
            assert!(x >= 48.0 && x + width * frame.scale <= 368.0 + 1e-12);
            assert!(height * frame.scale <= 410.0 + 1e-12);
            assert!(frame.scale <= 1.0);
        }
        assert_eq!(
            Preset::Responsive.fit(canvas, None).unwrap().rect,
            canvas.map(f64::from)
        );
        assert_eq!(
            Preset::Mobile
                .fit([0.0, 0.0, 500.0, 900.0], None)
                .unwrap()
                .scale,
            1.0
        );
        assert!(Preset::Mobile.fit([0.0, 0.0, 500.0, 0.0], None).is_none());
    }

    #[test]
    fn scrolled_frame_clips_without_resizing_its_page() {
        let canvas = [0.0, 40.0, 390.0, 422.0];
        let frame = Preset::Mobile
            .fit(canvas, Some([0.0, 90.0, 390.0, 350.0]))
            .unwrap();
        assert_eq!(frame.rect, [97.5, 40.0, 390.0, 844.0]);
        assert_eq!(frame.scale, 0.5);
        assert_eq!(frame.insets, [100.0, 0.0, 44.0, 0.0]);
        assert!(
            Preset::Mobile
                .fit(canvas, Some([0.0, 462.0, 390.0, 400.0]))
                .is_none()
        );
    }
}
