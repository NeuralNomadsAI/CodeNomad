use crate::{Length, Space, kit, layout::Layout, tokens};
use pulldown_cmark::{BrokenLink, Event, Options, Parser};
use rune::{El, Tx};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
};

/// Indices with a user choice opposite to the document's default.
#[derive(Clone, Default)]
pub struct DetailsState(Rc<RefCell<BTreeSet<usize>>>);

struct Details {
    start: usize,
    end: usize,
    body: usize,
    close: usize,
    title: String,
    open: bool,
    children: Vec<Details>,
}

fn find_ascii_ignore_case(haystack: &str, needle: &[u8]) -> Option<usize> {
    haystack
        .as_bytes()
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

fn rfind_ascii_ignore_case(haystack: &str, needle: &[u8]) -> Option<usize> {
    haystack
        .as_bytes()
        .windows(needle.len())
        .rposition(|w| w.eq_ignore_ascii_case(needle))
}

fn tag(source: &str, name: &str) -> Option<(usize, bool)> {
    let tail = source.get(name.len()..)?;
    if !source[..name.len()].eq_ignore_ascii_case(name)
        || !tail.starts_with(|c: char| c.is_ascii_whitespace() || c == '>')
    {
        return None;
    }
    let mut quote = None;
    let mut attrs = String::new();
    for (i, c) in tail.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '>' {
            return Some((
                name.len() + i + 1,
                attrs.split_ascii_whitespace().any(|a| {
                    a.split('=')
                        .next()
                        .is_some_and(|key| key.eq_ignore_ascii_case("open"))
                }),
            ));
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
            attrs.push('=');
        } else {
            attrs.push(c);
        }
    }
    None
}

fn summary(source: &str) -> (String, usize) {
    let start = source.len() - source.trim_start().len();
    let Some((tag_len, _)) = tag(&source[start..], "<summary") else {
        return (String::new(), 0);
    };
    let rest = &source[start + tag_len..];
    let Some(close) = find_ascii_ignore_case(rest, b"</summary>") else {
        return (String::new(), 0);
    };
    let title: String = Parser::new(&rest[..close])
        .filter_map(|event| match event {
            Event::Text(text) | Event::Code(text) => Some(text.into_string()),
            Event::HardBreak | Event::SoftBreak => Some(" ".into()),
            _ => None,
        })
        .collect();
    (
        title.trim().to_owned(),
        start + tag_len + close + "</summary>".len(),
    )
}

fn parse(source: &str) -> Vec<Details> {
    if find_ascii_ignore_case(source, b"<details").is_none() {
        return Vec::new();
    }
    let mut stack: Vec<Details> = Vec::new();
    let mut result = Vec::new();
    let mut in_comment = false;
    let mut fence = None;
    let mut inline_code = Vec::new();
    let mut inline_from = None;
    let mut html = Parser::new(source)
        .into_offset_iter()
        .filter_map(|(event, range)| matches!(event, Event::Html(_)).then_some(range))
        .peekable();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let indent = line.len() - trimmed.len();
        let start = offset + indent;
        offset += line.len();
        if indent > 3 || line[..indent].contains('\t') {
            continue;
        }
        let body_start = stack.last().map_or(start, |parent| start.max(parent.body));
        if body_start >= offset {
            continue;
        }
        let trimmed = &source[body_start..offset];
        let start = body_start;
        if stack.is_empty() {
            while html.peek().is_some_and(|range| range.end <= start) {
                html.next();
            }
            if !html.peek().is_some_and(|range| range.contains(&start)) {
                continue;
            }
        } else if !in_comment {
            if let Some((marker, len)) = fence {
                if let Some((end_marker, end_len, rest)) = fence_line(trimmed)
                    && marker == end_marker
                    && end_len >= len
                    && rest.trim().is_empty()
                {
                    fence = None;
                }
                continue;
            }
            if let Some((marker, len, rest)) = fence_line(trimmed)
                && (marker != b'`' || !rest.contains('`'))
            {
                fence = Some((marker, len));
                continue;
            }
        }
        if in_comment || trimmed.starts_with("<!--") {
            in_comment = !trimmed.contains("-->");
            continue;
        }
        if let Some((len, open)) = tag(&source[start..], "<details") {
            if stack.len() >= 32 {
                return Vec::new();
            }
            let (title, consumed) = summary(&source[start + len..]);
            let mut item = Details {
                start,
                end: 0,
                body: start + len + consumed,
                close: 0,
                title,
                open,
                children: Vec::new(),
            };
            if let Some(tail) = trimmed.get(item.body - start..)
                && let Some(i) = rfind_ascii_ignore_case(tail, b"</details")
                && let Some((end, _)) = tag(&tail[i..], "</details")
                && tail[i + end..].trim().is_empty()
                && closing_is_html(&tail[..i + end], i)
            {
                item.close = item.body + i;
                item.end = item.close + end;
                stack
                    .last_mut()
                    .map_or(&mut result, |parent| &mut parent.children)
                    .push(item);
            } else {
                stack.push(item);
            }
        } else if let Some((close, end)) = closing_tag(trimmed, &source[start..], start)
            && stack.last().is_some_and(|item| {
                if close == start {
                    if inline_from != Some(item.body) {
                        inline_from = Some(item.body);
                        inline_code = inline_code_ranges(&source[item.body..]);
                    }
                    !inline_code
                        .iter()
                        .any(|range| range.contains(&(close - item.body)))
                } else {
                    closing_is_html(&source[item.body..], close - item.body)
                }
            })
            && let Some(mut item) = stack.pop()
        {
            item.close = close;
            item.end = end;
            stack
                .last_mut()
                .map_or(&mut result, |parent| &mut parent.children)
                .push(item);
        }
    }
    result
}

fn closing_tag(line: &str, rest: &str, offset: usize) -> Option<(usize, usize)> {
    if line.starts_with('>') {
        return None;
    }
    if let Some((len, _)) = tag(rest, "</details") {
        return Some((offset, offset + len));
    }
    let index = rfind_ascii_ignore_case(line, b"</details")?;
    let (len, _) = tag(&line[index..], "</details")?;
    let end = index + len;
    line[end..]
        .trim()
        .is_empty()
        .then_some((offset + index, offset + end))
}

fn closing_is_html(body: &str, close: usize) -> bool {
    Parser::new_ext(body, Options::ENABLE_TABLES)
        .into_offset_iter()
        .any(|(event, range)| {
            matches!(event, Event::Html(_) | Event::InlineHtml(_)) && range.contains(&close)
        })
}

fn inline_code_ranges(body: &str) -> Vec<std::ops::Range<usize>> {
    // A standalone HTML closer can interrupt a CommonMark paragraph before the
    // parser sees its closing backtick. Mask only the candidate tags, keeping offsets.
    let mut masked = body.as_bytes().to_vec();
    for (offset, candidate) in body.as_bytes().windows(b"</details".len()).enumerate() {
        if candidate.eq_ignore_ascii_case(b"</details") {
            masked[offset] = b' ';
        }
    }
    let Ok(masked) = std::str::from_utf8(&masked) else {
        return Vec::new();
    };
    Parser::new_ext(masked, Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(|(event, range)| matches!(event, Event::Code(_)).then_some(range))
        .collect()
}

fn normalize_literal_closers(source: &str) -> Cow<'_, str> {
    if find_ascii_ignore_case(source, b"</details").is_none() {
        return Cow::Borrowed(source);
    }
    let mut result = String::new();
    let mut from = 0;
    for range in inline_code_ranges(source) {
        let literal = &source[range.clone()];
        if !literal.contains('\n') || find_ascii_ignore_case(literal, b"</details").is_none() {
            continue;
        }
        result.push_str(&source[from..range.start]);
        for part in literal.split_inclusive('\n') {
            if let Some(body) = part.strip_suffix('\n') {
                result.push_str(body.strip_suffix('\r').unwrap_or(body));
                result.push(' ');
            } else {
                result.push_str(part);
            }
        }
        from = range.end;
    }
    if from == 0 {
        Cow::Borrowed(source)
    } else {
        result.push_str(&source[from..]);
        Cow::Owned(result)
    }
}

fn fence_line(line: &str) -> Option<(u8, usize, &str)> {
    let marker = line.bytes().next().filter(|c| matches!(c, b'`' | b'~'))?;
    let len = line.bytes().take_while(|c| *c == marker).count();
    (len >= 3).then(|| (marker, len, &line[len..]))
}

pub(super) fn render<S: 'static>(
    dark: bool,
    source: &str,
    fallback: &str,
    state: DetailsState,
    markdown: impl Fn(usize, &str) -> El,
) -> El {
    let details = parse(source);
    if details.is_empty() {
        return markdown(0, source);
    }
    let references = LinkReferences::new(source, &details);
    struct Render<'a, F> {
        dark: bool,
        source: &'a str,
        fallback: &'a str,
        state: DetailsState,
        references: LinkReferences<'a>,
        markdown: F,
    }
    impl<F: Fn(usize, &str) -> El> Render<'_, F> {
        fn section<S: 'static>(&self, from: usize, to: usize, items: &[Details]) -> El {
            let mut view = rune::col().full_width();
            let mut cursor = from;
            for item in items {
                view = self.prose(view, cursor, item.start);
                cursor = item.end;
                let title = if item.title.is_empty() {
                    self.fallback
                } else {
                    &item.title
                };
                let index = item.start;
                let open = item.open ^ self.state.0.borrow().contains(&index);
                let toggle = move |state: &DetailsState, tx: &mut Tx| {
                    let mut overrides = state.0.borrow_mut();
                    if !overrides.remove(&index) {
                        overrides.insert(index);
                    }
                    tx.instant();
                };
                let click = self.state.clone();
                let disclosure_key = format!("markdown-details-{index}");
                let kit = kit(self.dark);
                let t = tokens(self.dark);
                let header = rune::row()
                    .w_full()
                    .min_h(t.length(Length::Control).px())
                    .center_y()
                    .child(
                        rune::row()
                            .center_y()
                            .gap(t.space(Space::Sm).px())
                            .child(
                                rune::text(title)
                                    .font(kit.ty.text_small_medium)
                                    .color(kit.c.std_text),
                            )
                            .child(
                                rune::el()
                                    .size(
                                        t.length(Length::ControlSmall).px(),
                                        t.length(Length::ControlSmall).px(),
                                    )
                                    .center()
                                    .child(
                                        crate::disclosure::chevron_rtl(
                                            open,
                                            t.length(Length::Icon).px(),
                                        )
                                        .color(kit.c.icon_weaker),
                                    ),
                            )
                            .a11y_hidden(),
                    );
                let disclosure = crate::disclosure::Disclosure::<S>::new(open)
                    .key(disclosure_key)
                    .trigger_key("trigger")
                    .content_key("content")
                    .label(title)
                    .hover(crate::disclosure::HoverFill::None)
                    .focus_ring(crate::disclosure::FocusRing::Outset)
                    .trigger(header)
                    .content_with(|| self.section::<S>(item.body, item.close, &item.children))
                    .on_toggle_tx(move |_: &mut S, tx| toggle(&click, tx))
                    .build_for(self.dark);
                view = view.child(disclosure);
            }
            self.prose(view, cursor, to)
        }

        fn prose(&self, view: El, from: usize, to: usize) -> El {
            let source = &self.source[from..to];
            if source.trim().is_empty() {
                view
            } else {
                let normalized = normalize_literal_closers(source);
                let source = self.references.section(&normalized);
                view.child((self.markdown)(from, &source).key(format!("markdown-section-{from}")))
            }
        }
    }
    Render {
        dark,
        source,
        fallback,
        state,
        references,
        markdown,
    }
    .section::<S>(0, source.len(), &details)
}

struct LinkReferences<'a> {
    spans: HashMap<String, std::ops::Range<usize>>,
    source: &'a str,
}

impl<'a> LinkReferences<'a> {
    fn new(source: &'a str, items: &[Details]) -> Self {
        if !source.contains("]:") {
            return Self {
                spans: HashMap::new(),
                source,
            };
        }
        let mut masked = source.as_bytes().to_vec();
        fn mask(bytes: &mut [u8], items: &[Details]) {
            for item in items {
                for byte in &mut bytes[item.start..item.body] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                for byte in &mut bytes[item.close..item.end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                mask(bytes, &item.children);
            }
        }
        mask(&mut masked, items);
        let spans = std::str::from_utf8(&masked)
            .ok()
            .map_or_else(HashMap::new, |masked| {
                Parser::new_ext(masked, Options::ENABLE_TABLES)
                    .reference_definitions()
                    .iter()
                    .map(|(name, def)| (name.to_lowercase(), def.span.clone()))
                    .collect()
            });
        Self { spans, source }
    }

    fn section<'s>(&self, section: &'s str) -> std::borrow::Cow<'s, str> {
        use std::borrow::Cow;
        if self.spans.is_empty() || !section.contains('[') {
            return Cow::Borrowed(section);
        }
        let mut missing = BTreeSet::new();
        let callback = |link: BrokenLink<'_>| {
            if let Some(span) = self.spans.get(&link.reference.to_lowercase()) {
                missing.insert((span.start, span.end));
            }
            None
        };
        Parser::new_with_broken_link_callback(section, Options::ENABLE_TABLES, Some(callback))
            .for_each(drop);
        if missing.is_empty() {
            return Cow::Borrowed(section);
        }
        let mut complete = section.to_owned();
        complete.push_str("\n\n");
        for (start, end) in missing {
            if let Some(definition) = self.source.get(start..end) {
                complete.push_str(definition.trim());
                complete.push('\n');
            }
        }
        Cow::Owned(complete)
    }
}

pub(super) fn image_sources(source: &str, collect: &mut impl FnMut(&str)) {
    let items = parse(source);
    if items.is_empty() {
        return collect(source);
    }
    // Parse the same sections as render, including closed and nested disclosures.
    fn sections(
        mut from: usize,
        to: usize,
        items: &[Details],
        visit: &mut impl FnMut(usize, usize),
    ) {
        for item in items {
            visit(from, item.start);
            sections(item.body, item.close, &item.children, visit);
            from = item.end;
        }
        visit(from, to);
    }
    let references = LinkReferences::new(source, &items);
    sections(0, source.len(), &items, &mut |from, to| {
        let part = &source[from..to];
        if part.contains("![") {
            collect(&references.section(&normalize_literal_closers(part)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulldown_cmark::Tag;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[test]
    fn details_use_the_summary_and_toggle_the_body_with_pointer_and_keyboard() {
        const SOURCE: &str = concat!(
            "<details>\n<summary><strong>Configuration</strong> &amp; Git</summary>\n\nClosed payload.\n\n</details>\n",
            "\n<details class=\"note > marker\" open=\"false\">\n<summary>Included</summary>\n\nOpen payload.\n\n</details>\n",
        );
        let mut rt = Runtime::new(
            DetailsState::default(),
            |state: &DetailsState, cx| {
                crate::layout::render(cx, |_| {
                    super::super::markdown::<DetailsState>(
                        SOURCE,
                        None,
                        "Diagram",
                        "Details",
                        state.clone(),
                        |_, _, _| {},
                        |_, _, _, _| {},
                        |_, _| true,
                        |_, _| rune::el(),
                        |_| None,
                    )
                })
            },
            (500.0, 500.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Configuration & Git"), "{tree}");
        assert!(tree.contains("Included"), "{tree}");
        assert!(tree.contains("Open payload."), "{tree}");
        assert!(!tree.contains("Closed payload."), "{tree}");

        let trigger = "markdown-details-0/trigger";
        let (x, y) = rt.find(trigger).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Closed payload.")
        );
        rt.update(|_, tx| tx.focus(trigger, true));
        rt.frame(0.02);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.03);
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("Closed payload.")
        );
    }

    #[test]
    fn literal_details_in_markdown_code_do_not_become_disclosures() {
        let source = "```html\n<details>\n<summary>Code</summary>\n</details>\n```\n";
        assert!(parse(source).is_empty());
        assert!(!tag("<details data-test=\"open\">", "<details").unwrap().1);
        assert_eq!(
            parse("<details>\n<summary>Title</summary>\n\ntext\n\n</details>").len(),
            1
        );
    }

    #[test]
    fn a_single_line_disclosure_keeps_its_summary_and_body() {
        let source = "<details open><summary>Title</summary>Body</details>";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.title, "Title");
        assert!(item.open);
        assert_eq!(&source[item.body..item.close], "Body");
    }

    #[test]
    fn the_body_can_start_and_end_on_the_summary_line() {
        let source = "<details>\n<summary>Title</summary>Body</details>";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Title");
        assert_eq!(&source[items[0].body..items[0].close], "Body");
    }

    #[test]
    fn a_closing_tag_beside_the_last_text_keeps_the_table_inside_the_disclosure() {
        let source =
            "<details>\n<summary>Table</summary>\n\n| x |\n| - |\n| y |\n\nFin.</details>\n";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        assert!(!items[0].open);
        assert!(source[items[0].body..items[0].close].ends_with("Fin."));
    }

    #[test]
    fn fenced_html_immediately_after_the_summary_cannot_close_a_disclosure() {
        let source = "<details>\n<summary>Code</summary>\n```html\n</details>\n```\n\nStill here.\n</details>\n";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        assert!(source[items[0].body..items[0].close].contains("```\n\nStill here."));
    }

    #[test]
    fn a_tab_indented_code_line_cannot_close_a_disclosure() {
        let source =
            "<details>\n<summary>Code</summary>\n\n\t</details>\n\nStill here.\n</details>\n";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        assert!(source[items[0].body..items[0].close].contains("\t</details>\n\nStill here."));
    }

    #[test]
    fn a_quoted_code_line_cannot_close_a_disclosure() {
        let source = "<details>\n<summary>Code</summary>\n\n> ```html\n> </details>\n> ```\n\nStill here.\n</details>\n";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        assert!(source[items[0].body..items[0].close].contains("> ```\n\nStill here."));
    }

    #[test]
    fn escaped_and_inline_code_closers_are_literal_text() {
        let source = "<details>\n<summary>Code</summary>\n\nTapez \\</details>\n\nTry `this\n</details>\ntext`.\n\nStill here.\n</details>\n";
        let items = parse(source);
        assert_eq!(items.len(), 1);
        let body = &source[items[0].body..items[0].close];
        assert!(body.contains("Tapez \\</details>"));
        assert!(body.contains("</details>\ntext`"));
        assert!(body.contains("Still here."));
        let normalized = normalize_literal_closers(body);
        assert!(Parser::new(&normalized).any(|event| matches!(
            event, Event::Code(code) if code.as_ref() == "this </details> text"
        )));
    }

    #[test]
    fn disclosure_discovers_externally_defined_image() {
        let url = "https://example.test/x.png";
        let source = format!(
            "<details open>\n<summary>Photo</summary>\n![x][p]\n</details>\n\n[p]: {url}\n"
        );
        assert_eq!(super::super::markdown_image_sources(&source), [url]);
        let nested = format!(
            "[p]: {url}\n\n<details>\n<details>\n![x][p]\n</details>\n</details>\n![other](y.png)"
        );
        assert_eq!(
            super::super::markdown_image_sources(&nested),
            [url, "y.png"]
        );
    }

    #[test]
    fn a_table_keeps_a_link_defined_after_the_disclosure() {
        let table = "| Link |\n| --- |\n| [Guide][guide] |\n\n";
        let source = format!(
            "{table}<details>\n<summary>Options</summary>\n\nbody\n\n</details>\n\n[guide]: https://example.test/guide\n"
        );
        let references = LinkReferences::new(&source, &parse(&source));
        let section = references.section(table);
        assert!(Parser::new_ext(&section, Options::ENABLE_TABLES).any(|event| matches!(
            event, Event::Start(Tag::Link { dest_url, .. }) if dest_url.as_ref() == "https://example.test/guide"
        )));
    }

    #[test]
    fn mixed_case_utf8_disclosures_preserve_slice_boundaries() {
        let single = "<DeTaIlS><SuMmArY>Résumé €</SuMmArY> 🚀 </DeTaIlS>";
        let items = parse(single);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Résumé €");
        assert_eq!(&single[items[0].body..items[0].close], " 🚀 ");

        let multi = "<DeTaIlS>\n<SuMmArY>Titre €</SuMmArY>\npréfixe € </DeTaIlS>\n";
        let items = parse(multi);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Titre €");
        assert_eq!(&multi[items[0].body..items[0].close], "\npréfixe € ");

        assert_eq!(find_ascii_ignore_case("é", b"</summary>"), None);
        assert_eq!(rfind_ascii_ignore_case("€", b"</details"), None);
    }
}
