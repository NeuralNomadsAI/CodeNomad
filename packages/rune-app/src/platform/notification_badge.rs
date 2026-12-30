#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Count(u32);

impl Count {
    pub(crate) fn update(&mut self, unread: usize) -> bool {
        let next = Self(u32::try_from(unread).unwrap_or(u32::MAX));
        std::mem::replace(self, next) != next
    }

    #[cfg(any(target_arch = "wasm32", target_os = "ios", test))]
    pub(crate) fn get(self) -> u32 {
        self.0
    }

    /// `sessions` counts conversations needing the person instead of unread notifications.
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(crate) fn taskbar(self, sessions: bool) -> rune::Taskbar {
        let key = if sessions {
            "settings.notifications.icon.count"
        } else {
            "toastHistory.unread"
        };
        let description = crate::strings::t(key).replace("{count}", &self.0.to_string());
        rune::Taskbar::new().badge(self.0, description)
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(crate) struct Favicon(Option<(web_sys::Element, Option<String>)>);

#[cfg(target_arch = "wasm32")]
impl Favicon {
    pub(crate) fn set(&mut self, unread: bool) {
        if !unread {
            self.restore();
        } else if self.0.is_none()
            && let Some(link) = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.get_element_by_id("rune-favicon"))
            && let Some(badged) = link.get_attribute("data-unread-href")
        {
            let original = link.get_attribute("href");
            if link.set_attribute("href", &badged).is_ok() {
                self.0 = Some((link, original));
            }
        }
    }

    fn restore(&mut self) {
        if let Some((link, original)) = self.0.take() {
            let _ = match original {
                Some(href) => link.set_attribute("href", &href),
                None => link.remove_attribute("href"),
            };
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for Favicon {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(all(
    test,
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
#[test]
fn the_taskbar_gets_the_exact_count_and_zero_clears_it() {
    let mut count = Count::default();
    assert!(!count.update(0));
    for unread in [1, 150, 0] {
        assert!(count.update(unread));
        assert!(!count.update(unread));
        assert_eq!(count.taskbar(false).count(), unread as u32);
    }
}
