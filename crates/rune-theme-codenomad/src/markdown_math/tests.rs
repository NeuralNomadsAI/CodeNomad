use super::*;

#[test]
fn rewrites_inline_and_display_math_cleanly() {
    assert_eq!(
        rewrite("$$x$$\n##### Suite\n\nTexte."),
        "```math\nx\n```\n##### Suite\n\nTexte."
    );
    assert_eq!(
        rewrite("$$\na<b>c\n##### x\n$$\n##### Suite"),
        "```math\na<b>c\n##### x\n```\n##### Suite"
    );
    assert_eq!(
        rewrite("$\\frac{a}{b}^{2}+\\binom{n}{k}$"),
        "`(a/b)²+C(n, k)`"
    );
    assert_eq!(
        rewrite("See [$x^2$](https://example.test/$y$/z)."),
        "See [`x²`](https://example.test/$y$/z)."
    );
    assert_eq!(
        rewrite("Energy $E = mc^2$ and $\\alpha + \\beta \\le \\gamma$."),
        "Energy `E = mc²` and `α + β ≤ γ`."
    );
    assert_eq!(
        rewrite("Inline paren \\(x^2 + y^2 = z^2\\) works."),
        "Inline paren `x² + y² = z²` works."
    );
    assert_eq!(
        rewrite("$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$"),
        "```math\n∑ᵢ₌₁ⁿ i = n(n+1)/2\n```"
    );
    assert_eq!(
        rewrite("\\[\n\\int_0^\\infty e^{-x} dx = 1\n\\]"),
        "```math\n∫₀^∞ e^(−x) dx = 1\n```".replace("−", "-")
    );
    assert_eq!(
        rewrite("Root $\\sqrt{x + 1}$ and set $x \\in \\mathbb{R}$."),
        "Root `√(x + 1)` and set `x ∈ ℝ`."
    );
}

#[test]
fn currency_shell_vars_and_code_stay_untouched() {
    for sample in [
        "Cost is $5 or $10.00 today.",
        "Range $0.60 to $12.50 per hour.",
        "Ratio $5.00/$6.00 and $HOME/$USER.",
        "Montant : 0,04 $US hors taxes.",
        "US$5 to US$10.",
        "Escaped \\$x^2$ stays plain.",
        "Inline code `$x^2 + 1$` stays verbatim.",
        "```sh\necho $HOME $USER\n```",
        "$$\n\n```bash\n$$\n```\n\n##### Suite",
    ] {
        assert_eq!(rewrite(sample), sample, "must not rewrite: {sample}");
    }
}

#[test]
fn non_ascii_backslash_escapes_and_deep_nesting_never_panic() {
    assert_eq!(rewrite("$\\é$"), "`é`");
    assert_eq!(rewrite("\\(\\€\\)"), "`€`");
    assert_eq!(rewrite("$$\\°$$"), "```math\n°\n```");
    assert_eq!(rewrite("$\\frac{\\é}{\\€}$"), "`é/€`");
    assert_eq!(rewrite("$x^\\é + \\sqrt{\\°}$"), "`x^é + √°`");

    let mut deep = String::from("$x");
    for _ in 0..100 {
        deep.push_str("^{x");
    }
    for _ in 0..100 {
        deep.push('}');
    }
    deep.push('$');
    let rendered = rewrite(&deep);
    assert!(rendered.starts_with('`') && rendered.ends_with('`'));
}
