//! Node `path.win32`/`path.posix`: the subset the reference's location rules rely on.
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Win32,
    Posix,
}
impl Style {
    pub fn host() -> Style {
        if cfg!(windows) { Style::Win32 } else { Style::Posix }
    }
    /// `experimental-layers.ts` `pathsFor`: drive or UNC prefix.
    pub fn of(path: &str) -> Style {
        let b = path.as_bytes();
        let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
        if drive || path.starts_with("\\\\") { Style::Win32 } else { Style::Posix }
    }
    fn is_sep(self, c: char) -> bool {
        c == '/' || self == Style::Win32 && c == '\\'
    }
    fn is_sep_byte(self, b: u8) -> bool {
        b == b'/' || self == Style::Win32 && b == b'\\'
    }
    fn eq_fold(self, a: &str, b: &str) -> bool {
        if self == Style::Win32 {
            if a.is_ascii() && b.is_ascii() { a.eq_ignore_ascii_case(b) } else { a.to_lowercase() == b.to_lowercase() }
        } else {
            a == b
        }
    }
    fn sep(self) -> &'static str {
        if self == Style::Win32 { "\\" } else { "/" }
    }
    /// (root, absolute, rest)
    fn root<'a>(self, p: &'a str) -> (Cow<'a, str>, bool, Cow<'a, str>) {
        if self == Style::Posix {
            let abs = p.starts_with('/');
            return (Cow::Borrowed(if abs { "/" } else { "" }), abs, Cow::Borrowed(p.trim_start_matches('/')));
        }
        let b = p.as_bytes();
        let sep = |i: usize| b.get(i).is_some_and(|&ch| self.is_sep_byte(ch));
        if sep(0) && sep(1) {
            let mut parts = p.split(['\\', '/']).filter(|s| !s.is_empty());
            if let (Some(host), Some(share)) = (parts.next(), parts.next()) {
                let tail: Vec<&str> = parts.collect();
                let rest = if tail.is_empty() { Cow::Borrowed("") } else { Cow::Owned(tail.join("\\")) };
                return (Cow::Owned(format!("\\\\{host}\\{share}\\")), true, rest);
            }
        }
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            let abs = sep(2);
            let rest = Cow::Borrowed(&p[if abs { 3 } else { 2 }..]);
            let root = if !abs {
                Cow::Borrowed(&p[..2])
            } else if b[2] == b'\\' {
                Cow::Borrowed(&p[..3])
            } else {
                Cow::Owned(format!("{}:\\", b[0] as char))
            };
            return (root, abs, rest);
        }
        if sep(0) {
            (Cow::Borrowed("\\"), true, Cow::Borrowed(&p[1..]))
        } else {
            (Cow::Borrowed(""), false, Cow::Borrowed(p))
        }
    }
    pub fn is_absolute(self, p: &str) -> bool {
        match self {
            Style::Posix => p.starts_with('/'),
            Style::Win32 => {
                let b = p.as_bytes();
                b.first().is_some_and(|&ch| self.is_sep_byte(ch))
                    || b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && self.is_sep_byte(b[2])
            }
        }
    }
    fn segments<'a>(self, rest: &'a str, absolute: bool) -> Vec<&'a str> {
        let mut out: Vec<&'a str> = Vec::new();
        for s in rest.split(|c| self.is_sep(c)) {
            match s {
                "" | "." => {}
                ".." if out.last().is_some_and(|&l| l != "..") => {
                    out.pop();
                }
                ".." if absolute => {}
                s => out.push(s),
            }
        }
        out
    }
    pub fn normalize(self, p: &str) -> String {
        if p.is_empty() {
            return ".".into();
        }
        let (root, absolute, rest) = self.root(p);
        let mut tail = self.segments(&rest, absolute).join(self.sep());
        if tail.is_empty() && !absolute {
            tail = ".".into();
        }
        if !tail.is_empty() && p.as_bytes().last().is_some_and(|&c| self.is_sep_byte(c)) {
            tail.push_str(self.sep());
        }
        if root.is_empty() { tail } else { format!("{root}{tail}") }
    }
    pub fn join(self, a: &str, b: &str) -> String {
        if a.is_empty() { self.normalize(b) } else { self.normalize(&format!("{a}{}{b}", self.sep())) }
    }
    pub fn dirname(self, p: &str) -> String {
        let (root, _, rest) = self.root(p);
        let rest = rest.trim_end_matches(|c| self.is_sep(c));
        match rest.rfind(|c| self.is_sep(c)) {
            None if root.is_empty() => ".".into(),
            None => root.into_owned(),
            Some(i) => {
                let head = rest[..i].trim_end_matches(|c| self.is_sep(c));
                if head.is_empty() { root.into_owned() } else { format!("{root}{head}") }
            }
        }
    }
    pub fn basename(self, p: &str) -> String {
        let (_, _, rest) = self.root(p);
        let rest = rest.trim_end_matches(|c| self.is_sep(c));
        rest.rsplit(|c| self.is_sep(c)).next().unwrap_or("").into()
    }
    pub fn fold(self, s: &str) -> String {
        if self == Style::Win32 { s.to_lowercase() } else { s.into() }
    }
    pub fn relative(self, from: &str, to: &str) -> String {
        let norm_from = self.normalize(from);
        let norm_to = self.normalize(to);
        let (fr, fa, frest) = self.root(&norm_from);
        let (tr, ta, trest) = self.root(&norm_to);
        if !self.eq_fold(&fr, &tr) {
            return norm_to.trim_end_matches(|c| self.is_sep(c)).to_owned();
        }
        let f = self.segments(&frest, fa);
        let t = self.segments(&trest, ta);
        let common = f.iter().zip(&t).take_while(|(a, b)| self.eq_fold(a, b)).count();
        let mut parts = vec![".."; f.len() - common];
        parts.extend_from_slice(&t[common..]);
        parts.join(self.sep())
    }
    /// `containsPath`.
    pub fn contains(self, candidate: &str, directory: &str) -> bool {
        let relative = self.relative(candidate, directory);
        let parent = if self == Style::Win32 { "..\\" } else { "../" };
        relative.is_empty() || !relative.starts_with(parent) && relative != ".." && !self.is_absolute(&relative)
    }
    /// `samePath` of `plugin-controls.ts`.
    pub fn same(self, a: &str, b: &str) -> bool {
        fn trim(s: &str) -> &str {
            s.strip_suffix(['\\', '/']).unwrap_or(s)
        }
        let na = self.normalize(a);
        let nb = self.normalize(b);
        self.eq_fold(trim(&na), trim(&nb))
    }
    pub fn valid_absolute(self, p: &str) -> bool {
        self.is_absolute(p) && !p.bytes().any(|b| b < 0x20 || b == 0x7f)
    }
}

#[cfg(test)]
mod tests {
    use super::Style;

    struct Old(Style);

    impl Old {
        fn is_sep(&self, c: char) -> bool {
            c == '/' || self.0 == Style::Win32 && c == '\\'
        }
        fn sep(&self) -> &'static str {
            if self.0 == Style::Win32 { "\\" } else { "/" }
        }
        fn root(&self, p: &str) -> (String, bool, String) {
            let c: Vec<char> = p.chars().collect();
            if self.0 == Style::Posix {
                let abs = c.first() == Some(&'/');
                return (if abs { "/".into() } else { String::new() }, abs, p.trim_start_matches('/').into());
            }
            let sep = |i: usize| c.get(i).is_some_and(|ch| self.is_sep(*ch));
            if sep(0) && sep(1) {
                let parts: Vec<String> = p.split(['\\', '/']).filter(|s| !s.is_empty()).map(String::from).collect();
                if parts.len() >= 2 {
                    return (format!("\\\\{}\\{}\\", parts[0], parts[1]), true, parts[2..].join("\\"));
                }
            }
            if c.len() >= 2 && c[0].is_ascii_alphabetic() && c[1] == ':' {
                let abs = sep(2);
                let rest: String = c[if abs { 3 } else { 2 }..].iter().collect();
                return (format!("{}:{}", c[0], if abs { "\\" } else { "" }), abs, rest);
            }
            if sep(0) { ("\\".into(), true, c[1..].iter().collect()) } else { (String::new(), false, p.into()) }
        }
        fn is_absolute(&self, p: &str) -> bool {
            let c: Vec<char> = p.chars().collect();
            match self.0 {
                Style::Posix => p.starts_with('/'),
                Style::Win32 => {
                    c.first().is_some_and(|ch| self.is_sep(*ch))
                        || c.len() >= 3 && c[0].is_ascii_alphabetic() && c[1] == ':' && self.is_sep(c[2])
                }
            }
        }
        fn segments(&self, rest: &str, absolute: bool) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for s in rest.split(|c| self.is_sep(c)) {
                match s {
                    "" | "." => {}
                    ".." if out.last().is_some_and(|l| l != "..") => {
                        out.pop();
                    }
                    ".." if absolute => {}
                    s => out.push(s.into()),
                }
            }
            out
        }
        fn normalize(&self, p: &str) -> String {
            if p.is_empty() {
                return ".".into();
            }
            let (root, absolute, rest) = self.root(p);
            let mut tail = self.segments(&rest, absolute).join(self.sep());
            if tail.is_empty() && !absolute {
                tail = ".".into();
            }
            if !tail.is_empty() && p.chars().last().is_some_and(|c| self.is_sep(c)) {
                tail.push_str(self.sep());
            }
            format!("{root}{tail}")
        }
        fn join(&self, a: &str, b: &str) -> String {
            if a.is_empty() { self.normalize(b) } else { self.normalize(&format!("{a}{}{b}", self.sep())) }
        }
        fn dirname(&self, p: &str) -> String {
            let (root, _, rest) = self.root(p);
            let rest = rest.trim_end_matches(|c| self.is_sep(c));
            match rest.rfind(|c| self.is_sep(c)) {
                None if root.is_empty() => ".".into(),
                None => root,
                Some(i) => {
                    let head = rest[..i].trim_end_matches(|c| self.is_sep(c));
                    if head.is_empty() { root } else { format!("{root}{head}") }
                }
            }
        }
        fn basename(&self, p: &str) -> String {
            let (_, _, rest) = self.root(p);
            let rest = rest.trim_end_matches(|c| self.is_sep(c));
            rest.rsplit(|c| self.is_sep(c)).next().unwrap_or("").into()
        }
        fn fold(&self, s: &str) -> String {
            if self.0 == Style::Win32 { s.to_lowercase() } else { s.into() }
        }
        fn relative(&self, from: &str, to: &str) -> String {
            let (fr, fa, frest) = self.root(&self.normalize(from));
            let (tr, ta, trest) = self.root(&self.normalize(to));
            let f = self.segments(&frest, fa);
            let t = self.segments(&trest, ta);
            if self.fold(&fr) != self.fold(&tr) {
                return self.normalize(to).trim_end_matches(|c| self.is_sep(c)).to_string();
            }
            let common = f.iter().zip(&t).take_while(|(a, b)| self.fold(a) == self.fold(b)).count();
            let mut parts: Vec<String> = vec!["..".into(); f.len() - common];
            parts.extend(t[common..].iter().cloned());
            parts.join(self.sep())
        }
        fn contains(&self, candidate: &str, directory: &str) -> bool {
            let relative = self.relative(candidate, directory);
            relative.is_empty()
                || !relative.starts_with(&format!("..{}", self.sep()))
                    && relative != ".."
                    && !self.is_absolute(&relative)
        }
        fn same(&self, a: &str, b: &str) -> bool {
            let n = |v: &str| {
                let mut s = self.normalize(v);
                if s.ends_with(['\\', '/']) {
                    s.pop();
                }
                self.fold(&s)
            };
            n(a) == n(b)
        }
        fn valid_absolute(&self, p: &str) -> bool {
            self.is_absolute(p) && !p.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
        }
    }

    const SAMPLES: &[&str] = &[
        "",
        ".",
        "..",
        "./a",
        "../a",
        "a/b",
        r"a\b",
        "C:",
        "C:foo",
        r"C:foo\bar",
        "C:a/b/../c",
        r"C:\",
        "c:/",
        "C:/foo/bar",
        r"c:\FOO\BAR",
        r"D:\a",
        "d:/a",
        r"\\host\share",
        r"\\host\share\",
        r"\\host\share\a\b",
        r"\\HOST\SHARE\A",
        r"\\host\share\a\..\b",
        r"\\",
        r"\\host",
        r"\\host\",
        "//",
        "//host",
        "//host/",
        r"\/",
        r"/\",
        "//host/share",
        r"//host/share\a/b",
        r"\/host\share/a\b",
        r"\\host/share\a/b/",
        r"\\host/share\..\x",
        r"\\\host\\share\a",
        r"\foo",
        r"\foo\bar",
        r"\",
        "/foo",
        "/foo/bar",
        "/",
        r"C:\..\..",
        r"C:\..\a",
        "/../../a",
        r"\\host\share\..\..\a",
        r"\..\..\a",
        "../../a",
        r"C:..\..\a",
        r"C:\\\a\\\b\\\",
        "///a///b///",
        "a//b/",
        r"a\\b\\",
        r"C:\a\\",
        r"\\host\\share\\\\a\\",
        "é",
        "Été",
        r"C:\Users\Été\café",
        r"c:\users\été\CAFÉ",
        "/é/à/ç",
        "İ",
        "İ:foo",
        r"İ\a",
        "İ/a",
        r"C:\İ\a",
        "c:\\i\u{307}\\a",
        "😀",
        "😀:foo",
        "😀/a",
        r"😀\a",
        r"😀\a\..\b",
        r"C:\😀\x",
        r"\😀\x",
        r"\\host\share\😀",
        "k",
        "\u{212a}",
        r"C:\k\x",
        "c:\\\u{212a}\\x",
        "/a\0b",
        "C:\\a\x1fb",
        "C:\\a\x7fb",
    ];

    #[test]
    fn matches_previous_implementation_across_win32_and_posix() {
        for style in [Style::Win32, Style::Posix] {
            let old = Old(style);
            for &p in SAMPLES {
                assert_eq!(style.is_absolute(p), old.is_absolute(p), "{style:?} is_absolute({p:?})");
                assert_eq!(style.normalize(p), old.normalize(p), "{style:?} normalize({p:?})");
                assert_eq!(style.dirname(p), old.dirname(p), "{style:?} dirname({p:?})");
                assert_eq!(style.basename(p), old.basename(p), "{style:?} basename({p:?})");
                assert_eq!(style.fold(p), old.fold(p), "{style:?} fold({p:?})");
                assert_eq!(style.valid_absolute(p), old.valid_absolute(p), "{style:?} valid_absolute({p:?})");
            }
            for &a in SAMPLES {
                for &b in SAMPLES {
                    assert_eq!(style.join(a, b), old.join(a, b), "{style:?} join({a:?}, {b:?})");
                    assert_eq!(style.relative(a, b), old.relative(a, b), "{style:?} relative({a:?}, {b:?})");
                    assert_eq!(style.contains(a, b), old.contains(a, b), "{style:?} contains({a:?}, {b:?})");
                    assert_eq!(style.same(a, b), old.same(a, b), "{style:?} same({a:?}, {b:?})");
                }
            }
        }
    }

    #[test]
    fn preserves_full_unicode_folding_and_first_char_rules() {
        assert_eq!(Style::Win32.fold("C:\\Users\\Été\\İ\\ΟΔΥΣΣΕΥΣ"), "c:\\users\\été\\i\u{307}\\οδυσσευς");
        assert_eq!(Style::Posix.fold("Été\\İ"), "Été\\İ");
        assert!(Style::Win32.same("C:\\İ\\a", "c:\\i\u{307}\\a"));
        assert!(Style::Win32.same("C:\\k\\a", "c:\\\u{212a}\\a"));
        assert!(Style::Win32.contains(r"C:\Users\Été", r"c:\users\été\sub"));
        assert!(!Style::Win32.is_absolute("İ:foo"));
        assert!(!Style::Win32.is_absolute("😀:foo"));
        assert_eq!(Style::of(r"C:\a"), Style::Win32);
        assert_eq!(Style::of(r"İ:\a"), Style::Posix);
        assert_eq!(Style::of(r"😀:\a"), Style::Posix);
    }
}
