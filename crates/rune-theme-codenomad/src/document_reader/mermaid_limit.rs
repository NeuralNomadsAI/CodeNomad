const MAX_EDGES: usize = 500;

// Mermaid applies maxEdges in FlowDB. Kit exposes its aggregate layout budget, but no edge
// budget, so count flowchart links before handing the source to Kit.
pub(crate) fn over_limit(source: &str) -> bool {
    let mut directive = false;
    let mut lines = source.lines().filter_map(|line| {
        let line = line.trim();
        let line = if directive || line.starts_with("%%{") {
            directive = true;
            let (_, rest) = line.split_once("}%%")?;
            directive = false;
            rest.trim()
        } else {
            line
        };
        (!line.is_empty() && !line.starts_with("%%")).then_some(line)
    });
    let Some(mut header) = lines.next() else {
        return false;
    };
    if header == "---" {
        for line in lines.by_ref() {
            if line == "---" {
                break;
            }
        }
        header = lines.next().unwrap_or_default();
    }
    let (kind, tail) = word(header);
    if !matches!(kind, "graph" | "flowchart") {
        return false;
    }
    let (_, first) = word(tail.trim_start());
    let mut edges = 0;
    for mut line in std::iter::once(first).chain(lines) {
        while !line.is_empty() {
            let end = unquoted(line, ';', true).unwrap_or(line.len());
            edges += chain(line[..end].trim()).unwrap_or_default();
            if edges > MAX_EDGES {
                return true;
            }
            line = line.get(end + 1..).unwrap_or_default();
        }
    }
    false
}

fn word(s: &str) -> (&str, &str) {
    s.split_at(
        s.find(|c: char| c.is_whitespace() || c == ';')
            .unwrap_or(s.len()),
    )
}

fn chain(mut s: &str) -> Option<usize> {
    if matches!(
        s.split(|c: char| c.is_whitespace() || c == ':').next()?,
        "subgraph"
            | "title"
            | "direction"
            | "classDef"
            | "class"
            | "style"
            | "linkStyle"
            | "click"
            | "accTitle"
            | "accDescr"
    ) || s == "end"
    {
        return None;
    }
    let mut left = group(&mut s)?;
    let mut edges = 0usize;
    while !s.is_empty() {
        link(&mut s)?;
        let right = group(&mut s)?;
        edges = edges
            .saturating_add(left.saturating_mul(right))
            .min(MAX_EDGES + 1);
        left = right;
    }
    Some(edges)
}

fn ident(s: &mut &str) -> Option<()> {
    let mut end = 0;
    let mut chars = s.char_indices().peekable();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    while let Some((i, c)) = chars.next() {
        if word(c) || (c == '-' && i > 0 && chars.peek().is_some_and(|&(_, c)| word(c))) {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    *s = &s[end..];
    (end > 0).then_some(())
}

fn group(s: &mut &str) -> Option<usize> {
    let mut count = 0usize;
    loop {
        *s = s.trim_start();
        ident(s)?;
        if let Some((open, close)) = [
            ("@{", "}"),
            ("(((", ")))"),
            ("([", "])"),
            ("[[", "]]"),
            ("[(", ")]"),
            ("((", "))"),
            ("{{", "}}"),
            (">", "]"),
            ("[", "]"),
            ("(", ")"),
            ("{", "}"),
        ]
        .into_iter()
        .find(|(open, _)| s.starts_with(open))
        {
            *s = after_shape(&s[open.len()..], open, close)
                .or_else(|| {
                    if open.len() <= 1 || open == "@{" {
                        return None;
                    }
                    let single_open = &open[..1];
                    let single_close = match single_open {
                        "[" => "]",
                        "(" => ")",
                        _ => "}",
                    };
                    after_shape(&s[1..], single_open, single_close)
                })
                .unwrap_or_default();
        }
        if let Some(rest) = s.strip_prefix(":::") {
            *s = rest;
            ident(s)?;
        }
        count += 1;
        *s = s.trim_start();
        let Some(rest) = s.strip_prefix('&') else {
            return Some(count);
        };
        *s = rest;
    }
}

fn after_shape<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let mut depth = 1;
    let nested = (open.len() == 1 && open != ">")
        .then_some(open)
        .or((open == "@{").then_some("{"));
    let mut quote = Quote::default();
    for (i, c) in s.char_indices() {
        if quote.contains(c) {
            continue;
        }
        if s[i..].starts_with(close) {
            depth -= 1;
            if depth == 0 {
                return Some(&s[i + close.len()..]);
            }
        } else if nested.is_some_and(|open| s[i..].starts_with(open)) {
            depth += 1;
        }
    }
    None
}

fn link(s: &mut &str) -> Option<()> {
    let mut rest = *s;
    let save = rest;
    if ident(&mut rest).is_none() || !rest.starts_with('@') {
        rest = save;
    } else {
        rest = &rest[1..];
    }
    if let Some(tail) = rest.strip_prefix('<') {
        rest = tail;
    } else if rest.starts_with(['o', 'x']) && rest[1..].starts_with(['-', '=']) {
        rest = &rest[1..];
    }
    let run = |c: char| matches!(c, '-' | '=' | '.' | '~');
    let (stroke, tail) = rest.split_at(rest.find(|c| !run(c)).unwrap_or(rest.len()));
    if stroke.len() < 2 {
        return None;
    }
    rest = tail;
    if let Some(tail) = edge_end(rest) {
        rest = tail;
    } else if matches!(stroke, "--" | "==" | "-.") {
        let close = if stroke == "-." { ".-" } else { stroke };
        let start = close.chars().next()?;
        let mut quote = Quote::default();
        let i = rest.char_indices().find_map(|(i, c)| {
            (!quote.contains(c) && c == start && rest[i..].starts_with(close)).then_some(i)
        })?;
        if rest[..i].trim().is_empty() {
            return None;
        }
        rest = rest[i..].trim_start_matches(run);
        rest = edge_end(rest).unwrap_or(rest);
    }
    if let Some(tail) = rest.trim_start().strip_prefix('|') {
        rest = &tail[unquoted(tail, '|', false)? + 1..];
    }
    *s = rest;
    Some(())
}

fn edge_end(s: &str) -> Option<&str> {
    s.strip_prefix('>').or_else(|| {
        s.strip_prefix(['o', 'x']).filter(|tail| {
            tail.starts_with(|c: char| c.is_whitespace() || c == '|') || tail.is_empty()
        })
    })
}

#[derive(Default)]
struct Quote {
    open: bool,
    escape: bool,
}

impl Quote {
    fn contains(&mut self, c: char) -> bool {
        if std::mem::take(&mut self.escape) {
            return true;
        }
        if c == '"' {
            self.open = !self.open;
            return true;
        }
        self.escape = self.open && c == '\\';
        self.open
    }
}

fn unquoted(s: &str, needle: char, statement: bool) -> Option<usize> {
    let mut quote = Quote::default();
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        if quote.contains(c) {
            continue;
        }
        if c == needle && depth == 0 {
            return Some(i);
        }
        if statement {
            match c {
                '[' | '(' | '{' => depth += 1,
                ']' | ')' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_expanded_groups_chains_and_labels_once() {
        let statement = r#"A["-- not an edge"] & B e1@-->|"x --> ; &"| C & D -- a label --> E"#;
        assert_eq!(chain(statement), Some(6));
        assert_eq!(chain("A --- B -. label .-> C <==> D ~~~ E"), Some(4));
        assert_eq!(chain("A@{ label: \"a --> b\" } --> B"), Some(1));
        let graph = format!(
            "---\ntitle: Demo\n---\n%% comment -->\ngraph LR;{statement};A\n{}",
            "A --> B\n".repeat(494)
        );
        assert!(!over_limit(&graph));
        assert!(over_limit(&(graph + "A --> B")));
    }

    #[test]
    fn a_pipe_in_a_legacy_label_does_not_hide_the_next_statement() {
        let graph = String::from("flowchart LR\n") + &"A -- a | b --> B; C --> D\n".repeat(250);
        assert!(!over_limit(&graph));
        assert!(over_limit(&(graph + "C --> D")));
    }
}
