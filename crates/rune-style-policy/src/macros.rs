use crate::{Policy, TYPES, forbidden, ident_name, path_names};
use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use syn::{
    Block, Expr, ExprRepeat, Macro, Pat, Token, parse::ParseStream, punctuated::Punctuated,
    visit::Visit,
};

fn allowed(path: &[String], parsed_args: bool) -> bool {
    let standard = [
        "format",
        "format_args",
        "println",
        "eprintln",
        "panic",
        "assert",
        "assert_eq",
        "assert_ne",
        "debug_assert",
        "debug_assert_eq",
        "debug_assert_ne",
        "vec",
        "matches",
        "env",
        "option_env",
        "include_str",
        "include_bytes",
        "concat",
        "stringify",
        "cfg",
        "unreachable",
    ];
    match path {
        [name] => name == "json" || standard.contains(&name.as_str()),
        [root, name] if matches!(root.as_str(), "std" | "core" | "alloc") => {
            standard.contains(&name.as_str()) || (root == "std" && name == "thread_local")
        }
        _ => {
            path == ["serde_json", "json"]
                || path == ["rune", "rune_json", "json"]
                || path == ["std", "pin", "pin"]
                || path == ["core", "pin", "pin"]
                || path == ["rune", "android_main"]
                || path == ["objc2", "declare_class"]
                || (parsed_args && path == ["objc2", "msg_send"])
                || path == ["objc2", "msg_send_id"]
        }
    }
}

pub(super) fn inspect(policy: &mut Policy, node: &Macro) {
    let path = path_names(&node.path);
    let args = node.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated);
    if !allowed(&path, args.is_ok()) {
        policy.reject(
            node.path.segments[0].ident.span(),
            &format!("unreviewed macro {}", path.join("::")),
        );
    }
    if path.last().is_some_and(|s| s == "matches")
        && let Ok((expr, pattern, guard)) = node.parse_body_with(parse_match)
    {
        policy.visit_expr(&expr);
        policy.visit_pat(&pattern);
        if let Some(guard) = guard {
            policy.visit_expr(&guard);
        }
    } else if let Ok(args) = args {
        for arg in &args {
            policy.visit_expr(arg);
        }
    } else if path.last().is_some_and(|s| s == "vec")
        && let Ok(repeat) = syn::parse2::<ExprRepeat>(
            TokenTree::Group(Group::new(Delimiter::Bracket, node.tokens.clone())).into(),
        )
    {
        policy.visit_expr_repeat(&repeat);
    } else {
        inspect_tokens(policy, node.tokens.clone());
    }
}

fn parse_match(input: ParseStream) -> syn::Result<(Expr, Pat, Option<Expr>)> {
    let subject = input.parse()?;
    input.parse::<Token![,]>()?;
    let pattern = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.parse::<Option<Token![if]>>()?.is_some() {
        Some(input.parse()?)
    } else {
        None
    };
    input.parse::<Option<Token![,]>>()?;
    Ok((subject, pattern, guard))
}

// Patterns and object literals can contain ordinary Rust blocks with their own imports.
fn inspect_tokens(policy: &mut Policy, stream: TokenStream) {
    let mut access = false;
    let mut colon = false;
    for token in stream {
        let next_colon = matches!(&token, TokenTree::Punct(p) if p.as_char() == ':');
        let next_access =
            matches!(&token, TokenTree::Punct(p) if p.as_char() == '.') || (colon && next_colon);
        match token {
            TokenTree::Ident(i) => {
                let name = ident_name(&i);
                if (access && forbidden(&name))
                    || TYPES.split_whitespace().any(|ty| ty == name)
                    || name == "AppSpec"
                {
                    policy.reject(i.span(), &name);
                }
            }
            TokenTree::Group(g) => {
                if g.delimiter() == Delimiter::Brace
                    && let Ok(block) = syn::parse2::<Block>(TokenTree::Group(g.clone()).into())
                {
                    policy.visit_block(&block);
                } else {
                    inspect_tokens(policy, g.stream());
                }
            }
            _ => {}
        }
        access = next_access;
        colon = next_colon;
    }
}
