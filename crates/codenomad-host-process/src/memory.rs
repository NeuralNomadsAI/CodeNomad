//! Host physical memory inspection for sizing native desktop caches and budgets.
use std::sync::OnceLock;

static TOTAL_PHYSICAL_MEMORY: OnceLock<Option<u64>> = OnceLock::new();

/// Returns total installed physical memory in bytes on the current host, cached for the process.
pub fn total_physical_memory_bytes() -> Option<u64> {
    *TOTAL_PHYSICAL_MEMORY.get_or_init(query_total_physical_memory_bytes)
}

#[cfg(windows)]
fn query_total_physical_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is properly aligned, zero-initialized, and `dwLength` matches its size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn query_total_physical_memory_bytes() -> Option<u64> {
    let mut mib = [libc::CTL_HW, libc::HW_MEMSIZE];
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: `mib` has two elements and `bytes` is valid writable storage of `len` bytes.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            (&raw mut bytes).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == std::mem::size_of::<u64>() && bytes > 0).then_some(bytes)
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
fn query_total_physical_memory_bytes() -> Option<u64> {
    // SAFETY: `sysconf` with `_SC_PHYS_PAGES` and `_SC_PAGESIZE` has no memory-safety preconditions.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if pages <= 0 || page_size <= 0 {
        return None;
    }
    (pages as u64).checked_mul(page_size as u64)
}

#[cfg(not(any(windows, unix)))]
fn query_total_physical_memory_bytes() -> Option<u64> {
    None
}
