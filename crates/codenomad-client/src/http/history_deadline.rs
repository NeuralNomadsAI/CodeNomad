// Interactive pages release the UI on timeout; the broker has its own stage limits.
pub(crate) const HISTORY_NAVIGATION_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(25);
