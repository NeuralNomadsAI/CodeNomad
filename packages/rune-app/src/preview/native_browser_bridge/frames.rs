//! A visual command keeps its viewport through completion, including across tab switches.
use super::{Lease, PageOp, PlatformHost, WebViewError, native_browser_page::is_mutation};

pub(super) fn prepare(
    host: &PlatformHost,
    lease: &mut Lease,
    op: &PageOp,
) -> Result<(), WebViewError> {
    let input = match op {
        // A selection can finish without ever dispatching a pointer or a key.
        PageOp::Call { function, .. } => is_mutation(function).is_some(),
        _ => matches!(
            op,
            PageOp::Pointer(_) | PageOp::Wheel(_) | PageOp::Keyboard(_) | PageOp::InsertText { .. }
        ),
    };
    if input
        || matches!(
            op,
            PageOp::Viewport
                | PageOp::Geometry { .. }
                | PageOp::ScrollIntoView { .. }
                | PageOp::Screenshot
        )
    {
        let doc = host.document();
        lease
            .measured_input
            .get_or_insert_with(|| doc.geometry.clone());
        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "android"))]
        {
            doc.frames.set(doc.frames.get().request(input));
            if !doc.visible
                && let Some(view) = host.webview()
            {
                view.set_hidden_rendering(true)?;
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "android"))]
pub(super) use clock::{Demand, sync};

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "android"))]
mod clock {
    use super::PlatformHost;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
    pub(in super::super) enum Demand {
        #[default]
        Idle,
        Capture,
        Input,
        Settling(Instant),
    }

    impl Demand {
        pub(super) fn request(self, input: bool) -> Self {
            if input {
                Self::Input
            } else if self == Self::Idle {
                Self::Capture
            } else {
                self
            }
        }

        fn after_command(self, now: Instant) -> Self {
            match self {
                // Input can be acknowledged before the page draws its first changed frame.
                Self::Input => Self::Settling(now + Duration::from_millis(500)),
                Self::Settling(until) if until > now => self,
                _ => Self::Idle,
            }
        }
    }

    pub(in super::super) fn sync(host: &PlatformHost, tx: &mut rune::Tx) {
        let doc = host.document();
        let mut demand = doc.frames.get();
        if demand == Demand::Idle {
            return;
        }
        if !doc.geometry_held() {
            if doc.visible {
                doc.frames.set(Demand::Idle);
                return;
            }
            let now = Instant::now();
            demand = demand.after_command(now);
            doc.frames.set(demand);
            if let Demand::Settling(until) = demand {
                tx.wake_after(until.saturating_duration_since(now));
            }
        }
        if !doc.visible
            && let Some(view) = host.webview()
        {
            let _ = view.set_hidden_rendering(demand != Demand::Idle);
        }
    }

    #[test]
    fn a_capture_neither_starts_nor_extends_a_gestures_settling_time() {
        let now = Instant::now();
        let capture = Demand::Idle.request(false);
        assert_eq!(capture.after_command(now), Demand::Idle);
        let scroll = capture.request(true).after_command(now);
        let Demand::Settling(until) = scroll else {
            panic!("wheel lost its frame clock");
        };
        assert!(until > now);
        assert_eq!(scroll.request(false).after_command(now), scroll);
        assert_eq!(scroll.request(false).after_command(until), Demand::Idle);
        assert_ne!(scroll.request(true).after_command(until), Demand::Idle);
    }
}
