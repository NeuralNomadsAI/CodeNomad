//! The readable server OS shown in Settings and diagnostics.

#[cfg(windows)]
pub fn read() -> Option<String> {
    use windows_sys::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        },
        core::{PCWSTR, w},
    };

    fn query(field: PCWSTR, kind: u32, buffer: &mut [u8]) -> Option<usize> {
        let mut size = buffer.len() as u32;
        // The name is a static UTF-16 literal and size is the writable byte count.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                field,
                kind,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (result == ERROR_SUCCESS).then_some(size as usize)
    }

    fn number(field: PCWSTR) -> Option<u32> {
        let mut data = [0; 4];
        (query(field, RRF_RT_REG_DWORD, &mut data)? == data.len()).then(|| u32::from_le_bytes(data))
    }

    fn string(field: PCWSTR) -> Option<String> {
        let mut data = [0; 512];
        let size = query(field, RRF_RT_REG_SZ, &mut data)?;
        let chars: Vec<_> = data
            .get(..size)?
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&ch| ch != 0)
            .collect();
        String::from_utf16(&chars).ok()
    }

    let major = number(w!("CurrentMajorVersionNumber"))?;
    let minor = number(w!("CurrentMinorVersionNumber"))?;
    let build = string(w!("CurrentBuildNumber"))?.trim().parse().ok()?;
    let product = string(w!("ProductName")).unwrap_or_default();
    let is_client = string(w!("InstallationType")).is_some_and(|kind| kind == "Client");
    Some(windows_name(&product, is_client, major, minor, build))
}

#[cfg(any(windows, test))]
fn windows_name(product: &str, is_client: bool, major: u32, minor: u32, build: u32) -> String {
    let marketing = if build >= 22000 { "Windows 11" } else { "Windows 10" };
    let product = product.trim();
    // Windows 11 can keep the Windows 10 registry product name for compatibility.
    let product = if is_client && major == 10 && build >= 22000 {
        match product.strip_prefix("Windows 10 ") {
            Some(edition) => format!("{marketing} {edition}"),
            None if matches!(product, "" | "Windows 10") => marketing.to_owned(),
            None => product.to_owned(),
        }
    } else if product.is_empty() {
        if is_client && major == 10 { marketing.to_owned() } else { "Windows".to_owned() }
    } else {
        product.to_owned()
    };
    format!("{product} ({major}.{minor}.{build})")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn kernel_release() -> Option<String> {
    let mut system = std::mem::MaybeUninit::<libc::utsname>::uninit();
    // Successful uname initializes the struct and supplies NUL-terminated fields.
    unsafe {
        if libc::uname(system.as_mut_ptr()) != 0 {
            return None;
        }
        std::ffi::CStr::from_ptr(system.assume_init_ref().release.as_ptr()).to_str().ok().map(str::to_owned)
    }
}

#[cfg(target_os = "linux")]
pub fn read() -> Option<String> {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|release| {
            let name = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
            let name = name.trim().trim_matches(['"', '\'']).trim();
            (!name.is_empty()).then(|| name.to_owned())
        })
        .or_else(|| kernel_release().map(|release| format!("Linux {release}")))
}

#[cfg(target_os = "macos")]
pub fn read() -> Option<String> {
    let release = kernel_release()?;
    let mut version = release.split('.');
    let darwin: u32 = version.next()?.parse().ok()?;
    let minor: u32 = version.next()?.parse().ok()?;
    Some(match darwin {
        25.. => {
            if minor == 0 {
                format!("macOS {}", darwin + 1)
            } else {
                format!("macOS {}.{minor}", darwin + 1)
            }
        }
        23..=24 => {
            if minor == 0 {
                format!("macOS {}", darwin - 9)
            } else {
                format!("macOS {}.{minor}", darwin - 9)
            }
        }
        20..=22 => format!("macOS {}", darwin - 9),
        _ => format!("macOS (Darwin {release})"),
    })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn read() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_name_preserves_edition_and_distinguishes_client_from_server() {
        assert_eq!(windows_name("Windows 10 Pro", true, 10, 0, 26300), "Windows 11 Pro (10.0.26300)");
        assert_eq!(windows_name("Windows 10 Enterprise", true, 10, 0, 19045), "Windows 10 Enterprise (10.0.19045)");
        assert_eq!(
            windows_name("Windows Server 2025 Datacenter", false, 10, 0, 26100),
            "Windows Server 2025 Datacenter (10.0.26100)"
        );
    }
}
