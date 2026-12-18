use super::*;
use crate::{Phase, history, init};
#[cfg(not(target_arch = "wasm32"))]
use rune::{Env, Runtime};
use serde_json::json;

mod caching;
#[cfg(not(target_arch = "wasm32"))]
mod failure_and_reconnect;
mod history_and_children;
mod matching;
#[cfg(not(target_arch = "wasm32"))]
mod rendering_and_search;

const PNG_A: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";
const PNG_B: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
