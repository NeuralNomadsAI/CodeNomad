use super::*;
use rune::{Env, Runtime};
use serde_json::Value;

mod advanced_and_sections;
mod appearance_and_behavior;
mod conversation;
mod mobile_responsive;
mod palettes_startup;
mod real_bench_pr1_pr5;
mod shell;
mod window_lifecycle;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn listbox(tree: &Value) -> Option<&Value> {
    if tree["role"] == "list-box" {
        return Some(tree);
    }
    tree["children"].as_array()?.iter().find_map(listbox)
}
