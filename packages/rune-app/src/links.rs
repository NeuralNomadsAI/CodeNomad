//! Link helpers shared by the transcript and the file reader.

mod external;
mod scoped;

pub(crate) use external::{open_external, openable_http};
pub(crate) use scoped::{
    decode, is_windows_drive, local_file_url_path, non_file, resolve, resolve_scoped,
    trim_trailing_slashes,
};
