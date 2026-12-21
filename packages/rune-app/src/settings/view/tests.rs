use super::*;
use crate::test_ui::find_node as node;
use rune::{Env, Runtime, rune_json::Value};

mod advanced_and_sections;
mod appearance_and_behavior;
mod conversation;
mod mobile_responsive;
mod palettes_startup;
mod real_bench_pr1_pr5;
mod shell;
mod window_lifecycle;

fn listbox(tree: &Value) -> Option<&Value> {
    if tree["role"] == "list-box" {
        return Some(tree);
    }
    tree["children"].as_array()?.iter().find_map(listbox)
}
