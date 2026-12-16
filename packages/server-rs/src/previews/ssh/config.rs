use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

const BYTES: u64 = 256 * 1024;
const FILES: usize = 64;
const HOSTS: usize = 500;
const ENTRIES: usize = 4096;

pub(in crate::previews) fn hosts() -> Vec<String> {
    std::env::home_dir().map_or_else(Vec::new, |home| read_hosts(&home))
}

fn read_hosts(home: &Path) -> Vec<String> {
    let ssh = home.join(".ssh");
    let mut discovery = Discovery { home, ssh: &ssh, seen: HashSet::new(), hosts: Vec::new(), entries: ENTRIES };
    discovery.read(&ssh.join("config"));
    discovery.hosts
}

struct Discovery<'a> {
    home: &'a Path,
    ssh: &'a Path,
    seen: HashSet<PathBuf>,
    hosts: Vec<String>,
    entries: usize,
}

impl Discovery<'_> {
    fn read(&mut self, file: &Path) {
        if self.seen.len() >= FILES || self.hosts.len() >= HOSTS {
            return;
        }
        let Ok(file) = dunce::canonicalize(file) else { return };
        if !self.seen.insert(file.clone()) {
            return;
        }
        // Avoid opening named pipes and devices from an Include.
        if !fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= BYTES) {
            return;
        }
        let Ok(file) = fs::File::open(file) else { return };
        let mut bytes = Vec::new();
        if file.take(BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > BYTES {
            return;
        }
        for line in String::from_utf8_lossy(&bytes).lines() {
            let line = line.trim_start();
            let Some((key, rest)) = line.split_once(|c: char| c == '=' || c.is_ascii_whitespace()) else { continue };
            if !key.eq_ignore_ascii_case("host") && !key.eq_ignore_ascii_case("include") {
                continue;
            }
            let rest = rest.trim_start().strip_prefix('=').map_or(rest, str::trim_start);
            for value in arguments(rest) {
                if key.eq_ignore_ascii_case("host") {
                    if self.hosts.len() < HOSTS
                        && value.len() <= 255
                        && value.as_bytes().first().is_some_and(|b| b.is_ascii_alphanumeric() || b"_.".contains(b))
                        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                        && !self.hosts.contains(&value)
                    {
                        self.hosts.push(value);
                    }
                } else {
                    let path =
                        value.strip_prefix("~/").map_or_else(|| self.ssh.join(&value), |path| self.home.join(path));
                    for included in self.expand(&path) {
                        self.read(&included);
                    }
                }
            }
        }
    }

    fn expand(&mut self, path: &Path) -> Vec<PathBuf> {
        let mut paths = vec![PathBuf::new()];
        for component in path.components() {
            let name = component.as_os_str();
            let Some(pattern) =
                name.to_str().filter(|s| matches!(component, Component::Normal(_)) && s.contains(['*', '?', '[']))
            else {
                for path in &mut paths {
                    path.push(name);
                }
                continue;
            };
            let Ok(pattern) = wildcard(pattern) else { return Vec::new() };
            let mut matches = Vec::new();
            for base in paths {
                let Ok(entries) = fs::read_dir(base) else { continue };
                for entry in entries.take(self.entries) {
                    self.entries -= 1;
                    if let Ok(entry) = entry
                        && entry.file_name().to_str().is_some_and(|name| pattern.is_match(name))
                    {
                        matches.push(entry.path());
                    }
                }
            }
            paths = matches;
        }
        paths.sort_unstable();
        paths
    }
}

fn arguments(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for c in input.chars() {
        match quote {
            Some(end) if c == end => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '\'' | '"') => quote = Some(c),
            None if c == '#' && word.is_empty() => break,
            None if c.is_ascii_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if quote.is_some() {
        return Vec::new();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn wildcard(pattern: &str) -> Result<regex::Regex, regex::Error> {
    let mut regex = String::from("^");
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            '[' => {
                regex.push('[');
                let mut class = chars.by_ref().take_while(|c| *c != ']');
                if let Some(first) = class.next() {
                    regex.push(if matches!(first, '!' | '^') { '^' } else { first });
                }
                for c in class {
                    if c != '-' && !c.is_ascii_alphanumeric() {
                        regex.push('\\');
                    }
                    regex.push(c);
                }
                regex.push(']');
            }
            _ => regex.push_str(&regex::escape(&c.to_string())),
        }
    }
    regex.push('$');
    regex::Regex::new(&regex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_concrete_aliases_once_with_bounded_includes() {
        let home = crate::shared::test_dir("ssh-config");
        let ssh = home.join(".ssh");
        fs::create_dir_all(ssh.join("conf.d")).unwrap();
        fs::write(
            ssh.join("config"),
            "  HoST= okay \"quoted-alias\" *.lab !excluded web? -bad path/name user@host bad[1] # comment\n\
             HostName not-an-alias\nInclude \"conf.d/[12] *.conf\"\nHost okay last\n",
        )
        .unwrap();
        fs::write(ssh.join("conf.d/1 a.conf"), "Host nested\nInclude config\n").unwrap();
        fs::write(ssh.join("conf.d/3 a.conf"), "Host ignored\n").unwrap();
        assert_eq!(read_hosts(&home), ["okay", "quoted-alias", "nested", "last"]);
        fs::remove_dir_all(home).unwrap();
    }
}
