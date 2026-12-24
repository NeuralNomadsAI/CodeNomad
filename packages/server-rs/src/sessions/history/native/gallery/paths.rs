//! The lexical rules of Node's `path` that the gallery proof applies to stored file names, in the
//! daemon's style. A name of a shape not reproduced here is left unnamed.
use super::super::project::ReadError;

const UNUSUAL: ReadError = ReadError::Fallback("gallery_path");

pub(super) struct Paths {
    windows: bool,
    /// The location's directory, which every relative name starts from.
    directory: String,
}

impl Paths {
    pub(super) fn new(directory: &str, windows: bool) -> Result<Self, ReadError> {
        let paths = Self { windows, directory: directory.to_owned() };
        if !paths.rooted(directory) || paths.segments(directory).any(|part| part == "..") {
            return Err(UNUSUAL);
        }
        Ok(paths)
    }

    fn separator(&self, c: char) -> bool {
        c == '/' || (self.windows && c == '\\')
    }

    fn joiner(&self) -> &'static str {
        if self.windows { "\\" } else { "/" }
    }

    fn segments<'a>(&self, path: &'a str) -> impl Iterator<Item = &'a str> {
        let windows = self.windows;
        path.split(move |c: char| c == '/' || (windows && c == '\\')).filter(|part| !part.is_empty() && *part != ".")
    }

    /// The `\\server\share\` a Windows name starts with, and what follows. `\\?\` and `\\.\` name devices.
    fn share<'a>(&self, path: &'a str) -> Option<(String, &'a str)> {
        let separator = |c: char| self.separator(c);
        let rest = path.strip_prefix(separator).filter(|_| self.windows)?.strip_prefix(separator)?;
        let mut parts = rest.splitn(3, separator);
        let (server, share) = (parts.next()?, parts.next()?);
        if matches!(server, "" | "?" | ".") || share.is_empty() {
            return None;
        }
        Some((format!("\\\\{server}\\{share}\\"), parts.next().unwrap_or("")))
    }

    /// Whether `path` starts at a drive or a share on Windows, at the root elsewhere.
    fn rooted(&self, path: &str) -> bool {
        if self.share(path).is_some() {
            return true;
        }
        if !self.windows {
            return path.starts_with('/');
        }
        let bytes = path.as_bytes();
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
    }

    /// `path.isAbsolute`
    pub(super) fn is_absolute(&self, path: &str) -> bool {
        path.starts_with(|c: char| self.separator(c)) || self.rooted(path)
    }

    /// `path.normalize`
    pub(super) fn normalize(&self, path: &str) -> Result<String, ReadError> {
        if path.is_empty() {
            return Ok(".".into());
        }
        let separator = |c: char| self.separator(c);
        let (root, rest) = if let Some(share) = self.share(path) {
            share
        } else if self.windows && self.rooted(path) {
            (format!("{}\\", &path[..2]), &path[3..])
        } else if let Some(rest) = path.strip_prefix(separator) {
            // A second separator starts a share or a device, and this one is not a share.
            if self.windows && rest.starts_with(separator) {
                return Err(UNUSUAL);
            }
            (self.joiner().to_owned(), rest)
        } else {
            (String::new(), path)
        };
        // Node reads a colon as a drive or a device, and keeps a trailing separator.
        if (self.windows && rest.contains(':')) || rest.ends_with(separator) {
            return Err(UNUSUAL);
        }
        let mut parts: Vec<&str> = Vec::new();
        for part in self.segments(rest) {
            match part {
                ".." if parts.last().is_some_and(|&last| last != "..") => {
                    parts.pop();
                }
                ".." if !root.is_empty() => {}
                _ => parts.push(part),
            }
        }
        let joined = parts.join(self.joiner());
        Ok(if root.is_empty() && joined.is_empty() { ".".into() } else { root + &joined })
    }

    /// `resolveName`: the file a stored name designates, `None` for an empty one.
    pub(super) fn resolve(&self, name: &str) -> Result<Option<String>, ReadError> {
        if name.is_empty() {
            return Ok(None);
        }
        // Node's `resolveName` only normalizes an absolute name: without a drive it stays without one.
        if self.is_absolute(name) {
            return self.normalize(name).map(Some);
        }
        let base = self.directory.trim_end_matches(|c: char| self.separator(c));
        self.normalize(&format!("{base}{}{name}", self.joiner())).map(Some)
    }

    /// `norm`: the form two names of one file compare in.
    pub(super) fn norm(&self, path: &str) -> Result<String, ReadError> {
        let path = self.normalize(path)?;
        Ok(if self.windows { path.to_lowercase() } else { path })
    }

    /// `sameFile` of two normalized names.
    pub(super) fn same(&self, a: &str, b: &str) -> bool {
        if self.windows { a.to_lowercase() == b.to_lowercase() } else { a == b }
    }

    fn base_name<'a>(&self, file: &'a str) -> &'a str {
        file.rsplit(|c: char| self.separator(c)).find(|part| !part.is_empty()).unwrap_or("")
    }

    /// `path.extname`
    fn extension<'a>(&self, file: &'a str) -> &'a str {
        let name = self.base_name(file);
        match name.rfind('.') {
            Some(at) if at > 0 && name != ".." => &name[at..],
            _ => "",
        }
    }

    /// `stemOf`: the compared form of the file without its extension.
    pub(super) fn stem_of(&self, file: &str) -> Result<String, ReadError> {
        if file.ends_with(|c: char| self.separator(c)) {
            return Err(UNUSUAL);
        }
        self.norm(&file[..file.len() - self.extension(file).len()])
    }

    /// `labelOf`: the file's name without its extension.
    pub(super) fn label<'a>(&self, file: &'a str) -> &'a str {
        let name = self.base_name(file);
        cut_utf16(&name[..name.len() - self.extension(file).len()], 128)
    }

    /// `relativeInside`: the path of the absolute, normalized `file` under the directory, when it is
    /// under it.
    pub(super) fn inside(&self, file: &str) -> Option<String> {
        let mut parts = self.segments(file);
        for name in self.segments(&self.directory) {
            let part = parts.next()?;
            let same = if self.windows { part.to_lowercase() == name.to_lowercase() } else { part == name };
            if !same {
                return None;
            }
        }
        let rest: Vec<&str> = parts.collect();
        (!rest.is_empty()).then(|| rest.join(self.joiner()))
    }
}

/// `input.path` starting at the home folder: `/^~(?:[\\/]|$)/`.
pub(super) fn home_relative(path: &str) -> bool {
    path == "~" || path.starts_with("~/") || path.starts_with("~\\")
}

/// `sliceUtf16Safe` from the start: at most `limit` UTF-16 units, never half a character.
pub(super) fn cut_utf16(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > limit {
            return &text[..at];
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::Paths;

    /// Such a name, `/tmp/a.png` from a POSIX shell on Windows, must not cost the whole gallery.
    #[test]
    fn a_name_from_the_root_without_a_drive_keeps_no_drive() {
        let paths = Paths::new("D:\\project", true).ok().unwrap();
        assert_eq!(paths.resolve("/tmp/a.png").ok().flatten().as_deref(), Some("\\tmp\\a.png"));
    }

    #[test]
    fn a_project_on_a_share_names_its_files() {
        let paths = Paths::new(r"\\nas\team\project", true).ok().unwrap();
        let file = paths.resolve("out/../a.png").ok().flatten().unwrap();
        assert_eq!(file, r"\\nas\team\project\a.png");
        assert_eq!(paths.inside(&file).as_deref(), Some("a.png"));
    }
}
