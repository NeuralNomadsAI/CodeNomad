//! Exercise the two native WebKit adapters with the same page. See scripts/rune/QUALIFICATION.md.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod guest;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

fn main() {
    #[cfg(target_os = "linux")]
    linux::run();
    #[cfg(target_os = "macos")]
    macos::run();
}
