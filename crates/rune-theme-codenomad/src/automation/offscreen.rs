use super::{ArmedReadback, LiveChannel, PendingScreenshotRequest};
use rune::{
    Compositor, Frame, Runtime,
    compose::OffscreenUpdate,
    render::{Gpu, Offscreen, Renderer, cpu_boot},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

#[derive(Clone, Copy)]
struct Viewport {
    logical: (f32, f32),
    scale: f32,
}

impl Viewport {
    fn read<S: 'static>(rt: &Runtime<S>) -> Option<Self> {
        let logical = rt.window_viewport();
        let scale = rt.window_scale();
        [logical.0, logical.1, scale]
            .into_iter()
            .all(|n| n.is_finite() && n > 0.0)
            .then_some(Self { logical, scale })
    }

    fn physical_size(self) -> (u32, u32) {
        (
            (self.logical.0 * self.scale).round().max(1.0) as u32,
            (self.logical.1 * self.scale).round().max(1.0) as u32,
        )
    }
}

type PublishTree<S> = Box<dyn Fn(&Runtime<S>)>;

pub struct AutomationCompositor<S: 'static> {
    channel: Arc<LiveChannel>,
    tree_requested: Box<dyn Fn() -> bool>,
    publish_tree: PublishTree<S>,
    wake: Box<dyn Fn()>,
    viewport: Option<Viewport>,
    last_step: Option<Instant>,
}

impl<S: 'static> AutomationCompositor<S> {
    pub fn new(
        channel: Arc<LiveChannel>,
        tree_requested: impl Fn() -> bool + 'static,
        publish_tree: impl Fn(&Runtime<S>) + 'static,
        wake: impl Fn() + 'static,
    ) -> Self {
        Self {
            channel,
            tree_requested: Box::new(tree_requested),
            publish_tree: Box::new(publish_tree),
            wake: Box::new(wake),
            viewport: None,
            last_step: None,
        }
    }
}

impl<S: 'static> Compositor<S> for AutomationCompositor<S> {
    fn draws_own(&self) -> bool {
        false
    }

    fn render(&mut self, f: &mut Frame<'_, S>) {
        self.viewport = Viewport::read(f.rt).or(self.viewport);
        f.draw_ui();
    }

    fn offscreen_work_pending(&self) -> bool {
        (self.tree_requested)() || self.channel.has_live_work()
    }

    fn offscreen_wake(
        &mut self,
        rt: &mut Runtime<S>,
        gpu: Option<(&Gpu, &mut Renderer)>,
    ) -> Option<OffscreenUpdate> {
        if !self.offscreen_work_pending() {
            return None;
        }
        let current = Viewport::read(rt);
        self.viewport = current.or(self.viewport);
        let Some(viewport) = self.viewport else {
            self.channel
                .abort_all("CodeNomad window has no layout size");
            return None;
        };
        if current.is_none() {
            rt.set_viewport(viewport.logical, viewport.scale);
        }

        let now = Instant::now();
        let dt = self.last_step.replace(now).map_or(0.0, |before| {
            now.duration_since(before).as_secs_f64().min(0.1)
        });
        rt.frame(dt);

        let screenshot = {
            let mut slot = self.channel.slot.lock().unwrap_or_else(|p| p.into_inner());
            let request = slot.screenshot_request.take();
            if request.is_some() {
                self.channel
                    .screenshot_pending
                    .store(false, Ordering::Release);
            }
            request
        };
        let used_window_renderer = screenshot.is_some() && gpu.is_some();
        if let Some(request) = screenshot {
            capture(rt, viewport.physical_size(), gpu, request);
        }
        let redraw = self.channel.live_pending.load(Ordering::Acquire)
            && self.channel.advance_pending_job(rt);
        Some(OffscreenUpdate {
            redraw,
            used_window_renderer,
        })
    }

    fn offscreen_wake_finished(&mut self, rt: &Runtime<S>) {
        (self.publish_tree)(rt);
        self.channel.complete_frame_settled();
        if self.channel.live_pending.load(Ordering::Acquire) {
            (self.wake)();
        }
    }

    fn release_gpu(&mut self) {
        self.channel.on_gpu_released();
    }
}

fn capture<S: 'static>(
    rt: &mut Runtime<S>,
    (width, height): (u32, u32),
    gpu: Option<(&Gpu, &mut Renderer)>,
    request: PendingScreenshotRequest,
) {
    let build = || {
        if u64::from(width) * u64::from(height) > 32 * 1024 * 1024 {
            return Err("CodeNomad screenshot exceeds the pixel limit".to_owned());
        }
        let read_pixels: Box<dyn FnOnce() -> Vec<u8> + Send>;
        let format_debug;
        if let Some((gpu, renderer)) = gpu {
            let limit = gpu.device.limits().max_texture_dimension_2d;
            if width > limit || height > limit {
                return Err("CodeNomad screenshot exceeds the graphics texture limit".to_owned());
            }
            let format = renderer.format();
            let target = Offscreen::with_format(&gpu.device, width, height, format);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
            let device = gpu.device.clone();
            read_pixels = Box::new(move || target.read(&device));
            format_debug = format!("{format:?}");
        } else {
            let scene = cpu_boot::Scene::new(
                &rt.instances,
                &rt.text.atlas,
                &rt.images,
                (width, height),
                rt.clear_color(),
            )
            .fade_stops(rt.fade_stops())
            .srgb_blend(rt.srgb_blend())
            .font_smoothing(rt.font_smoothing())
            .degraded(true);
            let mut pixels = vec![0; width as usize * height as usize * 4];
            let mut target = cpu_boot::Target::new(&mut pixels, width, height);
            cpu_boot::paint(&scene, &mut target, 2)
                .map_err(|err| format!("Could not render CodeNomad offscreen: {err:?}"))?;
            read_pixels = Box::new(move || pixels);
            format_debug = "Bgra8Unorm".to_owned();
        }
        Ok((read_pixels, format_debug))
    };
    match build() {
        Ok((read_pixels, format_debug)) => ArmedReadback {
            width,
            height,
            format_debug,
            read_pixels,
            request,
        }
        .complete(),
        Err(message) => request.fail(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Env, ImageCache, el};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn gpu_capture_paints_live_pixels_and_invalidates_onscreen_damage() {
        let Some(gpu) = Gpu::test_headless() else {
            eprintln!("No headless GPU adapter; software capture is tested separately");
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
        let channel = Arc::new(LiveChannel::new());
        let mut compositor = AutomationCompositor::new(channel.clone(), || false, |_| {}, || {});
        let mut rt = Runtime::new(
            Color::BLACK,
            |color, _| el().size(32.0, 24.0).fill(*color),
            (32.0, 24.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|color, tx| {
            *color = Color::WHITE;
            tx.instant();
        });
        let (tx, rx) = mpsc::sync_channel(1);
        channel.install_screenshot(tx).unwrap();
        let update = compositor
            .offscreen_wake(&mut rt, Some((&gpu, &mut renderer)))
            .expect("capture turn");
        assert!(update.used_window_renderer);
        assert!(!update.redraw, "a screenshot does not request presentation");
        assert_eq!(rt.elements().first().unwrap().fill, Color::WHITE);
        compositor.offscreen_wake_finished(&rt);

        let png = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let cache = ImageCache::new(Arc::new(|| {}));
        let image = cache.load(png);
        assert_eq!(image.wait(), Ok([32, 24]));
        let (_, _, rgba) = image.pixels().to_rgba().expect("decoded screenshot pixels");
        let middle = (12 * 32 + 16) * 4;
        assert_eq!(&rgba[middle..middle + 4], &[255, 255, 255, 255]);
    }
}
