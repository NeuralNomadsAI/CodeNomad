// Variants constructed per platform and matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Permission {
    Unsupported,
    #[cfg(any(
        target_os = "macos",
        all(unix, not(target_os = "macos"), not(target_os = "android"))
    ))]
    Checking,
    Ask,
    Denied,
    Granted,
}

impl Default for Permission {
    fn default() -> Self {
        Self::Unsupported
    }
}
