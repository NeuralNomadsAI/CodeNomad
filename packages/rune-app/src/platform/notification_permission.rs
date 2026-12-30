// Variants constructed per platform and matched cross-platform.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Permission {
    Unsupported,
    #[cfg(unix)]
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

/// The Direct thread a tapped system notification points to, and the server it lives on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirectTap {
    pub thread_id: String,
    pub server_id: Option<String>,
    pub server_url: Option<String>,
    pub profile_id: Option<String>,
    pub is_home: bool,
}
