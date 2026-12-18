#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use rune::{El, Tx};

/// Extract the native Win32 parent `HWND` from a Rune window handle.
#[cfg(target_os = "windows")]
pub fn win32_hwnd(window: &rune::WindowHandle) -> Result<isize, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::Win32(win32) => Ok(win32.hwnd.get()),
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Extract the native macOS AppKit parent `NSView` pointer from a Rune window handle.
#[cfg(target_os = "macos")]
pub fn macos_ns_view(window: &rune::WindowHandle) -> Result<usize, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::AppKit(appkit) => {
            Ok(appkit.ns_view.as_ptr() as usize)
        }
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Native Linux parent window handle extracted from Rune's `WindowHandle`.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxWindowHandle {
    X11(u64),
    Wayland,
}

/// Extract the native Linux parent window handle (X11 XID or Wayland marker).
#[cfg(target_os = "linux")]
pub fn linux_window_handle(window: &rune::WindowHandle) -> Result<LinuxWindowHandle, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::Xlib(xlib) => {
            Ok(LinuxWindowHandle::X11(xlib.window as u64))
        }
        rune::raw_window_handle::RawWindowHandle::Xcb(xcb) => {
            Ok(LinuxWindowHandle::X11(u64::from(xcb.window.get())))
        }
        rune::raw_window_handle::RawWindowHandle::Wayland(_) => Ok(LinuxWindowHandle::Wayland),
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Read the current DPI display scale factor for a Rune window.
pub fn display_scale(window: &rune::WindowHandle) -> f64 {
    window.scale().unwrap_or(1.0)
}

/// Shared floating window specification for a detached desktop Web Preview.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
pub fn floating_window_spec<S: 'static>(
    key: &'static str,
    title: impl Into<String>,
    default_size: (f32, f32),
    min_size: (f32, f32),
    main: Option<&rune::WindowHandle>,
    view: fn(&S, &mut rune::Cx<S>) -> El,
    on_ready: impl FnMut(&rune::WindowHandle) + Send + 'static,
    on_visibility: fn(&mut S, bool, &mut Tx),
    on_close: fn(&mut S, &mut Tx),
    on_created: Option<Box<dyn FnOnce(rune::WindowHandle) + Send + 'static>>,
) -> rune::SharedWindowSpec<S> {
    let spec =
        crate::shell::shared_window(rune::SharedWindowSpec::new(key, title, default_size, view))
            .min_size(min_size)
            .keep_running()
            .on_ready(on_ready)
            .on_visibility(on_visibility)
            .on_close(on_close);
    let spec = match main {
        Some(main) if cfg!(target_os = "linux") => {
            spec.options(rune::WindowOptions::default().transient_for(main.clone()))
        }
        _ => spec,
    };
    if let Some(on_created) = on_created {
        spec.on_created(move |window| on_created(window))
    } else {
        spec
    }
}
