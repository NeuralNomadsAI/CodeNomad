use super::*;
use rune_kit::ansi_log::AnsiColor;

#[test]
fn strips_controls_and_preserves_the_declared_colors() {
    let log = parse(
        "\u{1b}[31mrouge\\x1B[0m \u{1b}[38;5;46m🦀\u{1b}[0m\r\n\u{1b}[48:2::1:2:3mback\u{1b}[0m",
    );
    assert_eq!(log.plain_text(), "rouge 🦀\nback");
    assert_eq!(log.line_count(), 2);
    let line0 = log.line(0).unwrap();
    assert_eq!(line0.runs().len(), 2);
    assert_eq!(line0.runs()[0].start..line0.runs()[0].end, 0..5);
    assert_eq!(line0.runs()[0].style.fg, Some(AnsiColor::Indexed(1)));
    assert_eq!(line0.runs()[1].start..line0.runs()[1].end, 6..10);
    assert_eq!(line0.runs()[1].style.fg, Some(AnsiColor::Indexed(46)));
    let line1 = log.line(1).unwrap();
    assert_eq!(line1.runs().len(), 1);
    assert_eq!(line1.runs()[0].style.bg, Some(AnsiColor::Rgb(1, 2, 3)));

    let (text, resolved) = styled(&log);
    assert_eq!(text, "rouge 🦀\nback");
    assert_eq!(resolved.spans[0].color, Some(rgb(187, 0, 0)));
    assert_eq!(resolved.spans[1].color, Some(rgb(0, 255, 0)));
    assert_eq!(resolved.spans[2].bg, Some(rgb(1, 2, 3)));
}

#[test]
fn palette_maps_codenomad_colors_and_active_appearance_tokens() {
    let (light_pal, dark_pal) = (
        crate::layout::with_appearance(false, palette),
        crate::layout::with_appearance(true, palette),
    );
    assert_eq!(light_pal.colors[1], rgb(187, 0, 0));
    assert_eq!(dark_pal.colors[1], rgb(187, 0, 0));
    assert_eq!(dark_pal.colors[9], rgb(255, 85, 85));
    assert_eq!(dark_pal.resolve(AnsiColor::Indexed(46)), rgb(0, 255, 0));
    assert_eq!(
        dark_pal.resolve(AnsiColor::Rgb(12, 34, 56)),
        rgb(12, 34, 56)
    );
    assert_eq!(light_pal.default_fg, tokens(false).color("text-primary"));
    assert_eq!(light_pal.default_bg, tokens(false).color("surface-inset"));
    assert_eq!(dark_pal.default_fg, tokens(true).color("text-primary"));
    assert_eq!(dark_pal.default_bg, tokens(true).color("surface-inset"));
    assert_ne!(light_pal.default_fg, dark_pal.default_fg);
    assert_ne!(light_pal.default_bg, dark_pal.default_bg);
    assert!((dark_pal.dim_alpha - 0.7).abs() < 1e-6);
}

#[test]
fn an_incremental_preview_keeps_sgr_across_chunks_and_resets_on_replacement() {
    let mut stream = Stream::default();
    let (text, resolved) = styled(stream.update("before \\x"));
    assert_eq!(text, "before ");
    assert!(resolved.spans.is_empty());
    let (text, resolved) = styled(stream.update("before \\x1b[31"));
    assert_eq!(text, "before ");
    assert!(resolved.spans.is_empty());
    let (text, resolved) = styled(stream.update("before \\x1b[31mRED"));
    assert_eq!(text, "before RED");
    assert_eq!(resolved.spans[0].color, Some(rgb(187, 0, 0)));
    let (text, resolved) = styled(stream.update("before \\x1b[31mRED STILL\u{1b}[0m"));
    assert_eq!(text, "before RED STILL");
    assert_eq!(resolved.spans[0].end as usize, text.len());
    let (text, resolved) = styled(stream.update("replaced"));
    assert_eq!(text, "replaced");
    assert!(resolved.spans.is_empty());
}

#[test]
fn incremental_stream_handles_split_raw_csi_osc_and_utf8_bytes() {
    let sample = "\u{1b}[32mPASS \u{1b}]8;;https://example.com\u{07}café 🦀\u{1b}]8;;\u{07} \u{1b}[31mWARN\u{1b}[0m\n";
    let expected = parse(sample);

    // Split raw UTF-8 string across arbitrary char boundaries through Stream.
    for (idx, _) in sample.char_indices() {
        let mut stream = Stream::default();
        stream.update(&sample[..idx]);
        let log = stream.update(sample);
        assert_eq!(log.plain_text(), expected.plain_text(), "split at {idx}");
    }

    // Stream byte-by-byte through AnsiLog::push_bytes (splitting multi-byte UTF-8 and CSI/OSC).
    let mut byte_log = AnsiLog::new();
    for &byte in sample.as_bytes() {
        byte_log.push_bytes(&[byte]);
    }
    byte_log.finish();
    assert_eq!(byte_log.plain_text(), "PASS café 🦀 WARN\n");
    let (text, resolved) = styled(&byte_log);
    assert_eq!(text, "PASS café 🦀 WARN\n");
    assert_eq!(resolved.spans[0].color, Some(rgb(0, 187, 0)));
    assert_eq!(resolved.spans[1].color, Some(rgb(187, 0, 0)));
}

#[test]
fn bounded_stream_respects_max_lines_and_preserves_ring_bounds_across_resets() {
    let mut stream = Stream::with_max_lines(2);
    let log = stream.update("\u{1b}[32ml1\n\u{1b}[31ml2\n\u{1b}[34ml3");
    assert_eq!(log.line_count(), 2);
    assert_eq!(log.evicted_lines(), 1);
    assert_eq!(log.plain_text(), "l2\nl3");

    // Replacement resets contents while retaining the configured line bound.
    let log = stream.update("a\nb\nc\nd");
    assert_eq!(log.line_count(), 2);
    assert_eq!(log.plain_text(), "c\nd");
}

#[test]
fn incomplete_or_unsupported_sequences_never_consume_printable_lines() {
    for source in [
        "Example \\x1b]0;not a title\nÉchec visible",
        "Example \u{1b}]0;not a title\nÉchec visible",
        "Example \u{1b}[31\nÉchec visible",
    ] {
        assert!(parse(source).plain_text().ends_with("\nÉchec visible"));
    }
    assert_eq!(
        parse("before \\x1b]0;title").plain_text(),
        "before \\x1b]0;title"
    );
    assert_eq!(parse("partial \\x1b[31").plain_text(), "partial \\x1b[31");
}

#[test]
fn rgb_channels_are_not_reinterpreted_as_sgr_attributes() {
    let out_of_range = parse("\u{1b}[38;2;256;0;8mVisible");
    assert_eq!(out_of_range.plain_text(), "Visible");
    assert!(out_of_range.line(0).unwrap().is_plain());

    let valid = parse("\u{1b}[38;2;255;0;8mVisible");
    assert_eq!(valid.plain_text(), "Visible");
    let (_, resolved) = styled(&valid);
    assert_eq!(resolved.spans[0].color, Some(rgb(255, 0, 8)));
}

#[test]
fn color_only_runs_and_conceal_survive_beyond_the_shaping_index_limit() {
    let source = format!(
        "{}\u{1b}[8mhidden\u{1b}[0m\u{1b}[31mEND",
        "\u{1b}[31mA\u{1b}[32mB\n".repeat(16_384)
    );
    let log = parse(&source);
    let total_runs: usize = log.lines().map(|l| l.runs().len()).sum();
    assert!(total_runs > COPY_RUN_LIMIT);
    assert!(log.plain_text().ends_with("\nhiddenEND"));
    let last_line = log.lines().next_back().unwrap();
    assert!(last_line.runs()[0].style.hidden);
    assert_eq!(last_line.runs()[1].style.fg, Some(AnsiColor::Indexed(1)));
}

#[test]
fn an_oversized_sgr_does_not_propagate_hidden_text() {
    let log = parse(&format!(
        "\u{1b}[8mhidden\u{1b}[{}0mvisible",
        "0;".repeat(32)
    ));
    assert_eq!(log.plain_text(), "hiddenvisible");
    let runs = log.line(0).unwrap().runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].start..runs[0].end, 0..6);
    assert!(runs[0].style.hidden);
}

#[test]
fn standard_sgr_order_and_double_underline_with_underline_color() {
    let bold_reset = parse("\u{1b}[1mA\u{1b}[22mB");
    let runs = bold_reset.line(0).unwrap().runs();
    assert_eq!(runs.len(), 1);
    assert!(runs[0].style.bold);
    assert_eq!(runs[0].start..runs[0].end, 0..1);

    let sequential = parse("\u{1b}[31;39mA");
    assert!(sequential.line(0).unwrap().is_plain());

    let double_ul = parse("\u{1b}[21;58;2;255;128;0mdbl\u{1b}[24mplain");
    let (text, resolved) = styled(&double_ul);
    assert_eq!(text, "dblplain");
    assert_eq!(
        resolved.double_underlines,
        vec![(0, 3, Some(rgb(255, 128, 0)))]
    );
}

#[test]
fn empty_sgr_resets_including_conceal() {
    let empty = parse("\u{1b}[8;31mA\u{1b}[mB");
    assert_eq!(empty.plain_text(), "AB");
    let runs = empty.line(0).unwrap().runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].start..runs[0].end, 0..1);
}

#[test]
fn a_long_unwrapped_decorated_line_builds_in_the_runtime() {
    let source = format!("\u{1b}[4;9m{}", "\u{1b}[31mA\u{1b}[32mB".repeat(16_000));
    let mut rt = rune::Runtime::new(
        source,
        |source, _| code(source, false),
        (640.0, 360.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains(&"AB".repeat(16_000))
    );
}

#[test]
fn excess_ink_spans_cannot_panic_or_reveal_concealed_text() {
    let source = format!(
        "{}\u{1b}[31mA\u{1b}[8m🦀SECRET\u{1b}[0mEND",
        "\u{1b}[31mA\u{1b}[32mB".repeat(32_767)
    );
    let mut rt = rune::Runtime::new(
        source,
        |source, _| code(source, false),
        (640.0, 360.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("END"));
    assert!(!tree.contains("SECRET"));
}

#[test]
fn tabs_and_progress_bar_carriage_returns_render_cleanly() {
    let tabbed = parse("A\u{1b}[41m\tB\t\r\nC\tD");
    assert_eq!(tabbed.plain_text(), "A\tB\t\nC\tD");

    let progress = parse("step 10%\rstep 50%\r\u{1b}[32mdone\u{1b}[0m\r\nnext");
    assert_eq!(progress.plain_text(), "done\nnext");
    let (_, resolved) = styled(&progress);
    assert_eq!(resolved.spans[0].start..resolved.spans[0].end, 0..4);
    assert_eq!(resolved.spans[0].color, Some(rgb(0, 187, 0)));
}

#[test]
fn sgr_53_and_55_toggle_ansi_overline_decorations() {
    let plain = "top plain red";
    let overlined = "\u{1b}[53mtop\u{1b}[55m plain \u{1b}[31;53mred\u{1b}[0m";
    let (text, resolved) = styled(&parse(overlined));
    assert_eq!(text, plain);
    assert!(resolved.strikes.is_empty());
    assert_eq!(
        resolved
            .overlines
            .iter()
            .map(|&(start, end, _)| &text[start..end])
            .collect::<Vec<_>>(),
        vec!["top", "red"],
        "SGR 55 must clear overline before ' plain ' and SGR 53 must re-enable it on 'red'"
    );
    assert_eq!(resolved.overlines[1].2, Some(rgb(187, 0, 0)));
    let paint_count = |source: &'static str| {
        let mut rt = rune::Runtime::new(
            source,
            |source, _| code(source, false),
            (480.0, 200.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.instances
            .iter()
            .filter(|inst| inst.rect[2] > 4.0 && inst.rect[3] > 0.0 && inst.rect[3] <= 2.5)
            .count()
    };
    let base_lines = paint_count(plain);
    let with_overlines = paint_count(overlined);
    assert!(
        with_overlines >= base_lines + 2,
        "SGR 53/55 must paint overline rules over the two overlined spans: base={base_lines}, with={with_overlines}"
    );
    // Concealed text with SGR 53 must not paint a visible overline rule.
    let hidden_overlined = "\u{1b}[8;53msecret\u{1b}[0m";
    let (_, hidden_resolved) = styled(&parse(hidden_overlined));
    assert!(hidden_resolved.overlines.is_empty());
    assert_eq!(paint_count(hidden_overlined), 0);
}

#[test]
fn standalone_underline_color_keeps_its_parameters_atomic() {
    let log = parse("\u{1b}[58;5;8mErreur");
    assert_eq!(log.plain_text(), "Erreur");
    let (_, resolved) = styled(&log);
    assert!(resolved.is_empty());
}

#[test]
fn an_unstyled_long_line_does_not_suppress_a_bounded_underline() {
    let source = format!(
        "\u{1b}[4m{}\u{1b}[0m\n{}",
        "A".repeat(1001),
        "x".repeat(7000)
    );
    let (_, resolved) = styled(&parse(&source));
    assert_eq!(resolved.spans[0].end, 1001);
    assert!(resolved.spans[0].underline.is_some());
}

#[test]
fn mixed_script_ink_cannot_reach_quadratic_shaping() {
    let source = "\u{1b}[44mA\u{1b}[45m🦀".repeat(16_000);
    let (text, resolved) = styled(&parse(&source));
    assert_eq!(text, "A🦀".repeat(16_000));
    assert!(!resolved.spans.is_empty());
    assert!(resolved.spans.len() * text.len() <= LINE_WORK_LIMIT);
}

#[test]
fn bounded_styles_do_not_expose_conceal_after_the_limit() {
    let source = format!(
        "{}\u{1b}[8mhidden\u{1b}[0mEND",
        "\u{1b}[31mA\u{1b}[32mB\n".repeat(16_384)
    );
    let (text, resolved) = styled(&parse(&source));
    assert_eq!(
        resolved.spans.len()
            + resolved.strikes.len()
            + resolved.overlines.len()
            + resolved.double_underlines.len(),
        COPY_RUN_LIMIT
    );
    assert!(text.ends_with("\n      END"));
}

fn copy_selection(text: &str, resolved: AnsiResolved) -> rune::ClipboardContent {
    let mut rt = rune::Runtime::new(
        (text.to_owned(), resolved),
        |(text, resolved), _| {
            body_el(text.as_str(), resolved.clone())
                .selectable(true)
                .key("log")
        },
        (640.0, 360.0),
        rune::Env::new(false, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    rt.update(|_, tx| tx.select_all_text("log"));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Command('c'),
        mods: rune::Mods {
            cmd: true,
            ctrl: true,
            ..Default::default()
        },
    });
    rt.frame(0.0);
    clipboard.content().unwrap()
}

#[test]
fn dense_log_can_copy_a_real_runtime_selection() {
    let (text, resolved) = styled(&parse(&"\u{1b}[31mA\u{1b}[32mB\n".repeat(4096)));
    assert_eq!(copy_selection(&text, resolved).text(), text);
}

#[test]
fn a_uniform_ascii_line_stays_underlined_across_crlf() {
    let source = format!("\u{1b}[4m{}\u{1b}[24m\r\nB", "A".repeat(1500));
    let (text, resolved) = styled(&parse(&source));
    assert!(text.ends_with("\nB"));
    assert_eq!(resolved.spans[0].end, 1500);
    assert!(resolved.spans[0].underline.is_some());
}

#[test]
fn a_uniform_multiline_color_preserves_the_following_warning() {
    for (prefix, line) in [
        ("32", "OK\n"),
        ("32", "OK\n\n"),
        ("9", "OK\n"),
        ("32;9", "OK\n"),
    ] {
        let source = format!(
            "\u{1b}[{prefix}m{}\u{1b}[0m\u{1b}[31;4mFAILED\u{1b}[0m",
            line.repeat(1024)
        );
        let (text, resolved) = styled(&parse(&source));
        let warning = resolved.spans.last().unwrap();
        assert_eq!(
            &text[warning.start as usize..warning.end as usize],
            "FAILED"
        );
        assert_eq!(warning.color, Some(rgb(187, 0, 0)));
        assert!(warning.underline.is_some());
        let end = line.len() * 1023 + 2;
        if prefix.starts_with("32") {
            assert_eq!(resolved.spans.len(), 2);
            assert_eq!(resolved.spans[0].end as usize, end);
        }
        if prefix.ends_with('9') {
            assert_eq!(resolved.strikes.len(), 1);
            assert_eq!(resolved.strikes[0].1, end);
        }
    }
}

#[test]
fn an_unpainted_control_cannot_displace_a_visible_style() {
    let line = "\u{1b}[58;5;8mA\u{1b}[mB".repeat(512);
    let (text, resolved) = styled(&parse(&format!("{line}\n{line}\n\u{1b}[31;4mFAILED")));
    assert_eq!(resolved.spans.len(), 1);
    let warning = &resolved.spans[0];
    assert_eq!(
        &text[warning.start as usize..warning.end as usize],
        "FAILED"
    );
    assert_eq!(warning.color, Some(rgb(187, 0, 0)));
    assert!(warning.underline.is_some());
}

#[test]
fn empty_lines_are_not_merged_into_strikethrough() {
    let (_, resolved) = styled(&parse("\u{1b}[9mA\n\nB"));
    assert_eq!(
        resolved
            .strikes
            .iter()
            .map(|&(a, b, _)| a..b)
            .collect::<Vec<_>>(),
        [0..1, 3..4]
    );
}

#[test]
fn initial_dense_colors_preserve_the_following_warning() {
    for prefix in ["", "\u{1b}[9m"] {
        let source = format!(
            "{prefix}{}\u{1b}[0m\u{1b}[31;4mFAILED",
            "\u{1b}[31mA\u{1b}[32mB\n".repeat(512)
        );
        let (text, resolved) = styled(&parse(&source));
        let warning = resolved.spans.last().unwrap();
        assert_eq!(
            &text[warning.start as usize..warning.end as usize],
            "FAILED"
        );
        assert_eq!(warning.color, Some(rgb(187, 0, 0)));
        assert!(warning.underline.is_some());
    }
}

#[test]
fn equivalent_reverse_colors_do_not_fragment_a_uniform_underline() {
    let ascii = format!(
        "\u{1b}[4;31;44m{}{}",
        "A".repeat(3000),
        "\u{1b}[34;41;7mA\u{1b}[31;44;27mA".repeat(180)
    );
    let unicode = format!(
        "\u{1b}[4;31;44m{}\u{1b}[34;41;7m{}",
        "é".repeat(700),
        "é".repeat(10)
    );
    for (source, bytes) in [(ascii, 3360), (unicode, 1420)] {
        let (text, resolved) = styled(&parse(&source));
        assert_eq!(text.len(), bytes);
        assert_eq!(resolved.spans.len(), 1);
        assert_eq!(resolved.spans[0].end as usize, bytes);
        assert!(resolved.spans[0].underline.is_some());
    }
}

#[test]
fn underline_on_a_long_ascii_line_leaves_work_for_later_styles() {
    let source = format!(
        "\u{1b}[4m{}\u{1b}[0m{}\u{1b}[31;4mFAILED\u{1b}[0m{}",
        "A".repeat(1500),
        "\u{1b}[31mA\u{1b}[32mB".repeat(100),
        "x".repeat(3094)
    );
    let (text, resolved) = styled(&parse(&source));
    assert!(resolved.spans[0].underline.is_some());
    let warning = resolved.spans.last().unwrap();
    assert_eq!(
        &text[warning.start as usize..warning.end as usize],
        "FAILED"
    );
    assert_eq!(warning.color, Some(rgb(187, 0, 0)));
    assert!(warning.underline.is_some());
}

#[test]
fn unicode_underline_does_not_displace_a_later_short_run() {
    for (count, warning, trailing) in [(1100, " \u{1b}[4m", 0), (990, "\u{1b}[31;4m", 32)] {
        let source = format!(
            "\u{1b}[4m{}\u{1b}[0m{warning}FAILED\u{1b}[0m{}",
            "é".repeat(count),
            "x".repeat(trailing)
        );
        let (text, resolved) = styled(&parse(&source));
        let last = resolved.spans.last().unwrap();
        assert_eq!(&text[last.start as usize..last.end as usize], "FAILED");
        assert!(last.underline.is_some());
        if count == 990 {
            assert_eq!(last.color, Some(rgb(187, 0, 0)));
        }
    }
}

#[test]
fn paint_reservation_counts_joined_runs() {
    let source = format!(
        "\u{1b}[4mÉCHEC\u{1b}[m{}{}",
        "\u{1b}[34;41;7mA\u{1b}[31;44;27mB".repeat(170),
        "x".repeat(5654)
    );
    let (_, resolved) = styled(&parse(&source));
    assert_eq!(resolved.spans.len(), 2);
    assert!(resolved.spans[0].underline.is_some());
}

#[test]
fn a_strike_without_other_ink_can_use_the_last_range() {
    let head = "\u{1b}[9mA\u{1b}[29mB\n".repeat(COPY_RUN_LIMIT - 1);
    let tail = "OK\n".repeat(1000);
    let (text, resolved) = styled(&parse(&format!("{head}\u{1b}[9m{tail}")));
    assert!(resolved.spans.is_empty());
    assert_eq!(resolved.strikes.len(), COPY_RUN_LIMIT);
    let &(start, end, _) = resolved.strikes.last().unwrap();
    assert_eq!(&text[start..end], tail.trim_end());
    let expected = format!("<s>{}</s>", tail.trim_end().replace('\n', "<br>"));
    assert!(
        copy_selection(&text, resolved)
            .html()
            .unwrap()
            .contains(&expected)
    );
}

#[test]
fn a_full_quota_can_merge_over_blank_lines_but_not_visible_text() {
    let dense = "\u{1b}[31mA\u{1b}[32mB\n".repeat(COPY_RUN_LIMIT / 2);
    let blank = "\n".repeat(220_000);
    let tail = "\u{1b}[31mA\u{1b}[32mB\n".repeat(1000);
    let source = format!("{dense}{blank}B{tail}");
    let (_, resolved) = styled(&parse(&source));
    assert_eq!(resolved.spans.len(), COPY_RUN_LIMIT);
    assert_eq!(
        resolved.spans.last().unwrap().end as usize,
        COPY_RUN_LIMIT / 2 * 3 + blank.len() + 1
    );
}
