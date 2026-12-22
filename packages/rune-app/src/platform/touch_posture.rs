//! Rune's Windows touch posture probe cannot tell touch hardware from the OS input-injection
//! digitizer. Any process that creates a touch or pen injection device (remote-desktop and
//! streaming companions, browser touch emulation) makes Windows expose a `TOUCH` pointer device
//! whose product string is `\??\VIRTUAL_DIGITIZER`, and it sets the same system metrics as real
//! hardware. On a machine with a mouse and no touch hardware the posture is therefore wrong
//! until the first mouse move; [`init`] withholds it until the first pointer or touch input.

use rune::WindowEvent;
use rune_theme_codenomad::layout;

/// Product string of the pointer device Windows creates for touch and pen injection.
pub(crate) const VIRTUAL_DIGITIZER: &str = r"\??\VIRTUAL_DIGITIZER";

pub(crate) fn is_hardware_touch(product: &str) -> bool {
    !product.eq_ignore_ascii_case(VIRTUAL_DIGITIZER)
}

/// Whether Rune's startup touch posture can be trusted. `touch_products` lists the product
/// strings of the session's touch devices, or `None` when they could not be read.
pub(crate) fn posture_trusted(touch_products: Option<&[String]>, mouse_present: bool) -> bool {
    let Some(products) = touch_products else {
        return true;
    };
    products.iter().any(|product| is_hardware_touch(product)) || !mouse_present
}

/// Whether a window event is pointer or touch input, as opposed to keyboard, focus or geometry.
pub(crate) fn pointer_or_touch(event: &WindowEvent) -> bool {
    matches!(
        event,
        WindowEvent::PointerMoved { .. }
            | WindowEvent::PointerEntered { .. }
            | WindowEvent::PointerButton { .. }
            | WindowEvent::Wheel { .. }
            | WindowEvent::Touch { .. }
            | WindowEvent::PinchGesture { .. }
            | WindowEvent::RotationGesture { .. }
            | WindowEvent::DoubleTapGesture { .. }
    )
}

/// Hands the coarse-touch mode back to Rune before the window's first pointer or touch input
/// is routed.
pub(crate) fn window_event(event: &WindowEvent) {
    if pointer_or_touch(event) {
        layout::trust_startup_touch_posture();
    }
}

/// Hands the coarse-touch mode back to Rune on touch input in a secondary window. Pointer input
/// there does not count: the policy is one flag for the UI thread while Rune keeps its primary
/// pointer per window, and the main window may still hold Rune's construction-time touch mode.
pub(crate) fn secondary_window_event(event: &WindowEvent) {
    if matches!(event, WindowEvent::Touch { .. }) {
        layout::trust_startup_touch_posture();
    }
}

/// Withholds Rune's startup touch posture when the machine has no touch hardware and a mouse.
pub(crate) fn init() {
    #[cfg(windows)]
    {
        let (touch_products, mouse_present) = native::posture_facts();
        if !posture_trusted(touch_products.as_deref(), mouse_present) {
            layout::distrust_startup_touch_posture();
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    /// `POINTER_DEVICE_INFO` (winuser.h).
    #[derive(Clone)]
    #[repr(C)]
    struct PointerDeviceInfo {
        display_orientation: u32,
        device: isize,
        pointer_device_type: i32,
        monitor: isize,
        starting_cursor_id: u32,
        max_active_contacts: u16,
        product_string: [u16; POINTER_DEVICE_PRODUCT_STRING_MAX],
    }

    impl PointerDeviceInfo {
        fn zeroed() -> Self {
            Self {
                display_orientation: 0,
                device: 0,
                pointer_device_type: 0,
                monitor: 0,
                starting_cursor_id: 0,
                max_active_contacts: 0,
                product_string: [0; POINTER_DEVICE_PRODUCT_STRING_MAX],
            }
        }
    }

    const POINTER_DEVICE_PRODUCT_STRING_MAX: usize = 520;
    const POINTER_DEVICE_TYPE_TOUCH: i32 = 3;
    const SM_MOUSEPRESENT: i32 = 19;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetPointerDevices(
            device_count: *mut u32,
            pointer_devices: *mut PointerDeviceInfo,
        ) -> i32;
        fn GetSystemMetrics(n_index: i32) -> i32;
    }

    /// Product strings of the session's touch devices (`None` when they cannot be read) and
    /// whether a mouse is present.
    pub(super) fn posture_facts() -> (Option<Vec<String>>, bool) {
        fn product(info: &PointerDeviceInfo) -> String {
            let end = info
                .product_string
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(info.product_string.len());
            String::from_utf16_lossy(&info.product_string[..end])
        }

        // SAFETY: the first call only asks for the count, which `GetPointerDevices` documents
        // as allowed with a null array; the second call passes an array with room for exactly
        // that many elements.
        let touch_products = unsafe {
            let mut count = 0u32;
            if GetPointerDevices(&mut count, std::ptr::null_mut()) == 0 {
                None
            } else {
                let mut devices = vec![PointerDeviceInfo::zeroed(); count as usize];
                if GetPointerDevices(&mut count, devices.as_mut_ptr()) == 0 {
                    None
                } else {
                    Some(
                        devices
                            .iter()
                            .take(count as usize)
                            .filter(|device| {
                                device.pointer_device_type == POINTER_DEVICE_TYPE_TOUCH
                            })
                            .map(product)
                            .collect(),
                    )
                }
            }
        };
        // SAFETY: `GetSystemMetrics` is a pure query of a documented metric.
        let mouse_present = unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } != 0;
        (touch_products, mouse_present)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Mods, TouchPhase, WindowEvent};
    use rune_theme_codenomad::layout;

    struct TrustedOnDrop;

    impl Drop for TrustedOnDrop {
        fn drop(&mut self) {
            layout::trust_startup_touch_posture();
        }
    }

    fn touch() -> WindowEvent {
        WindowEvent::Touch {
            id: 1,
            phase: TouchPhase::Started,
            x: 10.0,
            y: 10.0,
            physical_x: 10.0,
            physical_y: 10.0,
        }
    }

    #[test]
    fn posture_trusted_needs_touch_hardware_or_no_mouse() {
        let virtual_only = [VIRTUAL_DIGITIZER.to_string()];
        assert!(
            posture_trusted(None, true),
            "a failed enumeration changes nothing"
        );
        assert!(!posture_trusted(Some(&virtual_only), true));
        assert!(
            posture_trusted(Some(&virtual_only), false),
            "a tablet without a mouse is never vetoed"
        );
        let with_hardware = [
            VIRTUAL_DIGITIZER.to_string(),
            "HID-compliant touch screen".to_string(),
        ];
        assert!(posture_trusted(Some(&with_hardware), true));
        assert!(!posture_trusted(Some(&[]), true));
        assert!(posture_trusted(Some(&[]), false));
    }

    #[test]
    fn only_the_injection_digitizer_is_not_hardware_touch() {
        assert!(!is_hardware_touch(r"\??\VIRTUAL_DIGITIZER"));
        assert!(!is_hardware_touch(r"\??\virtual_digitizer"));
        assert!(is_hardware_touch("HID-compliant touch screen"));
        assert!(is_hardware_touch(""));
    }

    #[test]
    fn pointer_and_touch_events_establish_input_and_others_do_not() {
        let moved = WindowEvent::PointerMoved {
            x: 1.0,
            y: 1.0,
            physical_x: 1.0,
            physical_y: 1.0,
            mods: Mods::default(),
        };
        assert!(pointer_or_touch(&moved));
        assert!(pointer_or_touch(&WindowEvent::PointerEntered {
            mods: Mods::default()
        }));
        // The style policy lets the app name only reviewed Rune input types, and `PointerButton`
        // is not among them; its derived default is `Primary`.
        assert!(pointer_or_touch(&WindowEvent::PointerButton {
            button: Default::default(),
            pressed: true,
            position: None,
            mods: Mods::default(),
        }));
        assert!(pointer_or_touch(&WindowEvent::DoubleTapGesture {
            mods: Mods::default()
        }));
        assert!(pointer_or_touch(&touch()));
        assert!(!pointer_or_touch(&WindowEvent::PointerLeft {
            mods: Mods::default()
        }));
        assert!(!pointer_or_touch(&WindowEvent::Focused(true)));
        assert!(!pointer_or_touch(&WindowEvent::ModifiersChanged(
            Mods::default()
        )));
        assert!(!pointer_or_touch(&WindowEvent::Resized {
            width: 1000,
            height: 1600
        }));
        assert!(!pointer_or_touch(&WindowEvent::Ime(rune::Ime::Commit(
            "a".into()
        ))));
    }

    #[test]
    fn touch_input_ends_the_distrusted_startup_posture() {
        let _trusted = TrustedOnDrop;
        layout::distrust_startup_touch_posture();
        assert!(!layout::resolve_touch_controls(true));
        window_event(&WindowEvent::Focused(true));
        assert!(
            !layout::resolve_touch_controls(true),
            "a focus change is not input"
        );
        window_event(&touch());
        assert!(
            layout::resolve_touch_controls(true),
            "touch hands the mode back to Rune"
        );
    }

    #[test]
    fn touch_input_in_a_secondary_window_hands_the_mode_back_but_pointer_input_does_not() {
        let _trusted = TrustedOnDrop;
        layout::distrust_startup_touch_posture();
        secondary_window_event(&WindowEvent::PointerMoved {
            x: 1.0,
            y: 1.0,
            physical_x: 1.0,
            physical_y: 1.0,
            mods: Mods::default(),
        });
        secondary_window_event(&WindowEvent::Focused(true));
        assert!(
            !layout::resolve_touch_controls(true),
            "the main window keeps desktop layout until its own first pointer input"
        );
        secondary_window_event(&touch());
        assert!(
            layout::resolve_touch_controls(true),
            "touch anywhere hands the mode back to Rune"
        );
    }
}
