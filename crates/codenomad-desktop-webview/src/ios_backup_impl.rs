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

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use std::fs;

    #[test]
    fn excludes_directory_from_ios_backups() {
        let dir = std::env::temp_dir().join(format!("cn-ios-backup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        exclude(&dir).expect("exclude from backup");
        let excluded = autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(dir.to_str().unwrap()));
            let mut value: Option<Retained<AnyObject>> = None;
            // SAFETY: NSURLIsExcludedFromBackupKey is a Foundation constant returning an NSNumber.
            unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsExcludedFromBackupKey) }
                .expect("read backup exclusion");
            value
                .and_then(|obj| obj.downcast::<NSNumber>().ok())
                .is_some_and(|flag| flag.boolValue())
        });
        let _ = fs::remove_dir_all(&dir);
        assert!(excluded, "NSURLIsExcludedFromBackupKey must read back true");
    }
}
