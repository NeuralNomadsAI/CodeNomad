#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Count(u32);

impl Count {
    pub(crate) fn update(&mut self, unread: usize) -> bool {
        let next = Self(unread.min(100) as u32);
        std::mem::replace(self, next) != next
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn get(self) -> u32 {
        self.0
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
    pub(crate) fn label(self) -> Option<String> {
        match self.0 {
            0 => None,
            100 => Some("99+".into()),
            count => Some(count.to_string()),
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    fn taskbar_description(self, sessions: bool) -> String {
        let key = if sessions {
            "settings.notifications.icon.count"
        } else {
            "toastHistory.unread"
        };
        let count = self.label().unwrap_or_else(|| "0".into());
        crate::strings::t(key).replace("{count}", &count)
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    /// `sessions` counts conversations needing the person instead of unread notifications.
    pub(crate) fn taskbar(self, sessions: bool) -> rune::Taskbar {
        rune::Taskbar::new().badge(self.0, self.taskbar_description(sessions))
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

#[cfg(test)]
#[test]
fn badge_labels_are_bounded_and_zero_clears_the_platform_count() {
    let mut count = Count::default();
    assert!(!count.update(0));
    assert_eq!(count.label(), None);
    for unread in 1..=99 {
        assert!(count.update(unread));
        assert_eq!(count.label(), Some(unread.to_string()));
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        assert_eq!(count.taskbar(false).count(), unread as u32);
    }
    assert!(count.update(100));
    assert_eq!(count.label().as_deref(), Some("99+"));
    assert_eq!(
        count.taskbar_description(false),
        crate::strings::t("toastHistory.unread").replace("{count}", "99+")
    );
    assert_eq!(
        count.taskbar_description(true),
        crate::strings::t("settings.notifications.icon.count").replace("{count}", "99+")
    );
    assert!(!count.update(usize::MAX));
    assert_eq!(count.get(), 100);
    assert!(count.update(0));
    assert_eq!(count.label(), None);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    assert_eq!(count.taskbar(false).count(), 0);
}
