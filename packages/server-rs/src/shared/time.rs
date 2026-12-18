//! Shared UTC timestamp formatting helpers (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
use std::time::SystemTime;

use jiff::Timestamp;

/// Formats a UTC timestamp in RFC 3339 with fixed millisecond precision (`Z` suffix),
/// matching JavaScript `Date.prototype.toISOString()`.
pub fn rfc3339_millis(ts: Timestamp) -> String {
    format!("{ts:.3}")
}

/// Current UTC time formatted in RFC 3339 with fixed millisecond precision.
pub fn now_rfc3339_millis() -> String {
    rfc3339_millis(Timestamp::now())
}

/// Formats a `SystemTime` in RFC 3339 with fixed millisecond precision, falling back to Unix epoch
/// if the timestamp is outside Jiff's representable range.
pub fn system_time_rfc3339_millis(time: SystemTime) -> String {
    rfc3339_millis(Timestamp::try_from(time).unwrap_or(Timestamp::UNIX_EPOCH))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_millis_pads_zero_and_truncates_submillis() {
        assert_eq!(rfc3339_millis(Timestamp::UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let ts = Timestamp::new(1_700_000_000, 123_987_654).unwrap();
        assert_eq!(rfc3339_millis(ts), "2023-11-14T22:13:20.123Z");
        assert_eq!(system_time_rfc3339_millis(SystemTime::UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    }
}
