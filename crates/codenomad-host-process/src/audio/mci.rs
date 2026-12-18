use std::{
    io::Write,
    ptr,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use windows_sys::Win32::Media::Multimedia::mciSendStringW;

use super::output_available;

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn mci_command(cmd: &str, reply: Option<&mut [u16]>) -> bool {
    let wide = wide_null(cmd);
    let (out_ptr, out_len) = match reply {
        Some(buf) => (buf.as_mut_ptr(), buf.len() as u32),
        None => (ptr::null_mut(), 0),
    };
    // SAFETY: `wide` is NUL-terminated UTF-16; `out_ptr` is either null or valid for `out_len` u16s.
    unsafe { mciSendStringW(wide.as_ptr(), out_ptr, out_len, ptr::null_mut()) == 0 }
}

/// Plays MP3 audio bytes synchronously on the current thread via Windows MCI (`mpegvideo`),
/// polling `cancelled()` every 25 ms and removing the temporary file unconditionally on return.
pub fn play_mp3_bytes(bytes: &[u8], cancelled: impl Fn() -> bool) -> Result<(), ()> {
    static SEQ: AtomicU64 = AtomicU64::new(1);

    if bytes.is_empty() || !output_available() {
        return Err(());
    }
    if cancelled() {
        return Ok(());
    }
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut created: Option<(u64, std::path::PathBuf, std::fs::File)> = None;
    for _ in 0..8 {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("codenomad-rune-tts-{pid}-{nonce:x}-{id}.mp3"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                created = Some((id, path, file));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(()),
        }
    }
    let Some((id, path, mut file)) = created else {
        return Err(());
    };
    let alias = format!("cnrune_tts_{pid}_{id}");

    struct TempFileGuard(std::path::PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _temp_guard = TempFileGuard(path.clone());
    file.write_all(bytes).map_err(|_| ())?;
    drop(file);

    let path_str = path.to_string_lossy();
    let open_cmd = format!("open \"{path_str}\" type mpegvideo alias {alias}");
    if !mci_command(&open_cmd, None) {
        return Err(());
    }
    let _ = mci_command(&format!("set {alias} time format milliseconds"), None);
    let mut len_buf = [0u16; 64];
    let fallback_ms = ((bytes.len() as u64) / 4).clamp(60_000, 3_600_000);
    let reported_ms = if mci_command(&format!("status {alias} length"), Some(&mut len_buf)) {
        let len = len_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(len_buf.len());
        String::from_utf16_lossy(&len_buf[..len])
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&ms| ms > 0)
    } else {
        None
    };
    let max_duration = Duration::from_millis(
        reported_ms
            .unwrap_or(fallback_ms)
            .clamp(10_000, 3_600_000)
            .saturating_add(30_000),
    );
    let result = if mci_command(&format!("play {alias}"), None) {
        let mut status_buf = [0u16; 64];
        let status_cmd = format!("status {alias} mode");
        let start_deadline = Instant::now() + Duration::from_secs(3);
        let max_deadline = Instant::now() + max_duration;
        let mut saw_playing = false;
        let mut failed = false;
        loop {
            if cancelled() {
                break;
            }
            status_buf.fill(0);
            if !mci_command(&status_cmd, Some(&mut status_buf)) {
                failed = !saw_playing;
                break;
            }
            let len = status_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(status_buf.len());
            let mode = String::from_utf16_lossy(&status_buf[..len]);
            if mode.eq_ignore_ascii_case("playing") {
                saw_playing = true;
            } else if mode.eq_ignore_ascii_case("stopped") {
                break;
            } else if !saw_playing && Instant::now() >= start_deadline {
                failed = true;
                break;
            }
            if Instant::now() >= max_deadline {
                failed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if failed { Err(()) } else { Ok(()) }
    } else {
        Err(())
    };

    let _ = mci_command(&format!("stop {alias}"), None);
    let _ = mci_command(&format!("close {alias}"), None);
    result
}
