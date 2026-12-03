use objc2::rc::autoreleasepool;
use objc2_foundation::{NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey};
use std::path::Path;

/// Keeps `path` out of the device's iCloud and computer backups; on a directory, with everything
/// in it.
pub fn exclude(path: &Path) -> Result<(), String> {
    let path = path.to_str().ok_or("backup exclusion needs a UTF-8 path")?;
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let yes = NSNumber::numberWithBool(true);
        // SAFETY: NSURLIsExcludedFromBackupKey is a Foundation constant that lives for the
        // process, and the key takes an NSNumber boolean.
        unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) }
            .map_err(|error| error.localizedDescription().to_string())
    })
}
