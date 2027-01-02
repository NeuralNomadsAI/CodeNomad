use super::*;
#[test]
fn rejects_literals_aliases_calculations_ufcs_structs_and_macros() {
    for source in [
        "fn v() { el.padding(12.0); }",
        "fn v() { let p = token.px() * 2.; el.padding(p); }",
        "use rune::Color as Ink;",
        "use rune::color::hex as pigment;",
        "fn v() { rune::El::padding(el, computed()); }",
        "fn v() { let f = rune::El::fill; }",
        "fn v() { let x = rune::TextStyle { size: 12., ..Default::default() }; }",
        "macro_rules! paint { ($e:expr) => { $e.padding(2.) } }",
        "fn v(){ custom!(anything); }",
        "fn v(){ vec![el.fill(c)]; }",
        "use rune::*;",
        "use rune as r; fn v(){ r::color::hex(\"ffffff\"); }",
        "use rune::tok as x;",
        "use rune_kit::Button as B;",
        "use rune_kit::code_editor::CodeView;",
        "use rune_kit::image_zoom::{ImageZoom, Stage};",
        "use rune_kit::image_zoom as zoom_controls;",
        "use rune::AppSpec as Window;",
        "type Window<S> = rune::AppSpec<S>;",
        "fn v(){ let x = rune::AppSpec::new(title, dims, init, view); }",
        "fn v(){ spec.size = dims; }",
        "fn v(){ let x = rune::AppSpec { families: names, ..base }; }",
        "#[derive(make_style)] struct X;",
        "#[style(12)] fn v(){}",
        "#[path=\"outside.rs\"] mod bypass;",
        "fn v(){ el.rotate(angle).scale(factor).offset(point); }",
        "fn v(){ el.focus_ring(12., 7., shared_ink); }",
        "fn v(){ el.scroll_margin(123.); }",
        "fn v(){ spec.size.0 = 123.; }",
        "fn v(){ let dimensions = &mut spec.size; dimensions.0 = 123.; }",
        "fn v(){ cx.foreground(shared_ink); cx.titlebar_height(42.); cx.zoom(1.5); }",
        "fn v(spec: rune::AppSpec<()>) { matches!(0, _ if { let x = rune::AppSpec { size: (123., 456.), ..spec }; true }); }",
        "fn v(spec: rune::AppSpec<()>) { matches!(0, _ if { let x = rune::AppSpec::new(title, dims, init, view); true }); }",
        "fn v(spec: rune::AppSpec<()>) { let rune::AppSpec { size: ref mut dimensions, .. } = spec; dimensions.0 = 123.; }",
        "fn v(cx: &mut rune::Cx<()>) { cx.foreground(shared_ink); }",
        "fn v(spec: rune::AppSpec<()>) { let rune::AppSpec { size: ref mut dims, .. } = spec; dims.0 = 123.; }",
        "fn v(){ el.focus_ring(12., 7., ink); }",
        "fn v(){ el.focus_ring_for(key, 12., 7., ink); }",
        "fn v(){ el.bind_path(spec); }",
        "fn v(){ rune::El::bind_path(el, spec); }",
        "use rune::PathBind;",
        "fn v(spec: rune::WindowSpec) { spec.window_backdrop(backdrop); }",
        "fn v(tx: &mut rune::Tx) { tx.set_window_backdrop(backdrop); }",
        "fn v(tx: &mut rune::Tx, transparent: bool) { tx.set_window_transparent(transparent); }",
        "fn v(tx: &mut rune::Tx, transparent: bool) { rune::Tx::set_window_transparent(tx, transparent); }",
        "fn v(window: &rune::WindowHandle, transparent: bool) { window.set_transparent(transparent); }",
        "fn v(window: &rune::WindowHandle, transparent: bool) { rune::WindowHandle::set_transparent(window, transparent); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_window_backdrop_supported(Default::default(), true); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_window_manager_state(Default::default()); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_renderer_kind(Default::default()); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_subpixel_order(Default::default()); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_edr_headroom(Default::default()); }",
        "fn v(tx: &mut rune::Tx) { tx.set_cursor(None); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_safe_area([1., 2., 3., 4.]); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_keyboard_inset(240.); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_visible_viewport(Some([0., 0., 320., 480.])); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_unoccluded_viewport_size(Some((320., 480.))); }",
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_keyboard_resizes_viewport(true); }",
        "fn v(cx: &mut rune::Cx<()>) { cx.keyboard_shift(Default::default()); }",
        "fn v(){ rune::row().window_drag_thresholded(); }",
        "fn v(){ el.on_edge_drag(edge, 24., handler); }",
        "fn v(){ el.line_widget_auto(0, child); }",
        "fn v(){ el.line_widget_with_height(0, height, child); }",
        "fn v(){ el.virtual_rows_key_with(count, height, key, build); }",
        // Macro-generated setters are absent from the explicit impl scan.
        "fn v(){ el.max_w_full(); }",
        "fn v(){ el.set_max_w_full(); }",
        "fn v(){ el.max_h_full(); }",
        "fn v(){ el.set_max_h_full(); }",
        "fn v(){ el.matched_crop_centered(); }",
        "fn v(){ el.launch_fill(ink); }",
    ] {
        assert!(!check(source).unwrap().is_empty(), "accepted {source}");
    }
}
#[test]
fn raw_identifiers_preserve_style_diagnostics() {
    for source in [
        "fn v() { el.r#padding(8.); }",
        "fn v() { rune::El::r#padding(el, 8.); }",
        "fn v() { matches!(x, Some(_) if el.r#padding(8.)); }",
        "use r#rune_kit::Button as B;",
        "type Window = r#AppSpec<()>;",
        "fn v() { spec.r#size = dims; }",
        "fn v() { let _ = r#Color::default(); }",
        "use rune::r#El; fn v() { rows.r#truncate(10); r#vec![1]; }",
    ] {
        assert_eq!(
            check(source).unwrap(),
            check(&source.replace("r#", "")).unwrap(),
            "{source}"
        );
    }
}
#[test]
fn rejects_set_keyboard_inset() {
    for source in [
        "fn v(rt: &mut rune::Runtime<()>) { rt.set_keyboard_inset(240.); }",
        "fn v(rt: &mut rune::Runtime<()>) { rune::Runtime::set_keyboard_inset(rt, 240.); }",
    ] {
        let violations = check(source).unwrap();
        assert!(
            violations
                .iter()
                .any(|v| v.message.contains("set_keyboard_inset")),
            "expected set_keyboard_inset violation for {source}, got {violations:?}"
        );
    }
}
#[test]
fn allows_composition_and_nonvisual_numbers() {
    assert!(check("use rune_kit::code_editor::{FoldMap, FoldByteMap, FoldRange}; use rune_kit::image_zoom::{ImageZoom, StageZoom, CLOSE_KEY};").unwrap().is_empty());
    assert!(check("use rune_theme_codenomad::{Space, Layout}; fn v(){ let n = 600; column().pad(Space::Md).child(button(\"send\", false)); assert_eq!(n, 600); }").unwrap().is_empty());
    assert!(
        check("use rune::Live; fn v() { let viewport = Live::new([0.; 4]); viewport.get(); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        check("fn v(f: rune::El) { let _ = f.input_mode(rune::InputMode::Search).autofill(rune::Autofill::CurrentPassword); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check(
            "use rune::Live; fn v() { let value = Live::new(8.); rune::el().padding(value.get()); }"
        )
        .unwrap()
        .is_empty()
    );
}
#[test]
fn image_handles_allow_decode_state_and_keep_visual_dimensions_in_theme() {
    assert!(check("use rune::{Image, ImageCache}; fn v(cache: &ImageCache, image: &Image) { let cache = ImageCache::new(wake); let image = cache.load(bytes); image.is_ready(); image.error(); }").unwrap().is_empty());
    for source in [
        "fn v(cache: &rune::ImageCache) { cache.svg(bytes, 64., scale); }",
        "fn v(cache: &rune::ImageCache) { cache.load_mime(bytes, mime, dimension, scale); }",
        "fn v(image: &rune::Image) { image.size(); }",
        "fn v(image: &rune::Image) { rune::el().pixels(image.pixels()); }",
    ] {
        assert!(!check(source).unwrap().is_empty(), "accepted {source}");
    }
}
#[test]
fn standard_pinning_keeps_nested_arguments_inside_the_style_boundary() {
    for source in [
        "fn f(){ std::pin::pin!(future); }",
        "fn f(){ core::pin::pin!(future); }",
    ] {
        assert!(check(source).unwrap().is_empty(), "{source}");
    }
    for source in [
        "fn f(){ pin!(future); }",
        "fn f(){ other::pin::pin!(future); }",
        "fn f(){ std::pin::pin!(element.padding(8.)); }",
        "fn f(){ core::pin::pin!(rune::El::fill(element, colour)); }",
    ] {
        assert!(!check(source).unwrap().is_empty(), "accepted {source}");
    }
}
#[test]
fn the_android_entry_is_admitted_by_its_exact_path_only() {
    let admitted = "rune::android_main!(main); fn main() {}";
    assert!(check(admitted).unwrap().is_empty(), "{admitted}");
    for source in [
        "android_main!(main); fn main() {}",
        "other::android_main!(main); fn main() {}",
        "rune::android_main!(element.padding(8.)); fn main() {}",
    ] {
        assert!(!check(source).unwrap().is_empty(), "accepted {source}");
    }
}
#[test]
fn inline_js_bindings_are_scoped_to_their_foreign_block() {
    let binding = r#"#[wasm_bindgen(inline_js = "export async function readKey() {}")]
        extern "C" {
            #[wasm_bindgen(catch, js_name = readKey)]
            async fn read_key() -> Result<JsValue, JsValue>;
        }"#;
    assert_eq!(check(binding).unwrap(), []);
    let module = binding.replace(
        "inline_js = \"export async function readKey() {}\"",
        "module = \"/src/key.js\"",
    );
    for path in ["/src/key.js", "/src/platform/storage/web_draft_blobs.js"] {
        let valid = module.replace("/src/key.js", path);
        assert_eq!(check(&valid).unwrap(), [], "{path}");
    }
    for path in [
        "key-package",
        "/",
        "/src/foo",
        "/../outside.js",
        "/src/../../outside.js",
        "//evil.example/script.js",
        r"/src\\..\\x.js",
        "/c:/outside.js",
    ] {
        let invalid = module.replace("/src/key.js", path);
        assert!(!check(&invalid).unwrap().is_empty(), "accepted {path}");
    }
    for invalid in [
        binding.replace("extern \"C\"", "extern \"system\""),
        binding.replace(
            "\"export async function readKey() {}\"",
            "include_str!(\"x\")",
        ),
        binding.replace("wasm_bindgen(catch", "other::wasm_bindgen(catch"),
        binding.replace("catch,", "catch, extra,"),
        binding.replace("= readKey", "= module::readKey"),
        binding.replace("async fn", "#[unknown] async fn"),
        binding.replace("read_key()", "read_key(ink: rune::Color)"),
        format!("{binding} extern \"C\" {{ #[wasm_bindgen(catch, js_name = x)] fn x(); }}"),
    ] {
        assert!(!check(&invalid).unwrap().is_empty(), "accepted {invalid}");
    }
}
#[test]
fn native_notification_apis_keep_the_style_boundary() {
    for source in [
        "fn f() { rune::Taskbar::new().badge(2, description).progress(rune::TaskbarProgress::Busy); }",
        "fn f() { rune::taskbar::set_linux_multiprocess_aggregation(true); }",
        "objc2::declare_class!(struct Delegate;);",
        "fn f() { objc2::msg_send![&*device, name]; }",
        "fn f() { objc2::msg_send_id![super(delegate), init]; }",
        "std::thread_local!(static DELEGATE: OnceCell<Delegate> = OnceCell::new(););",
    ] {
        assert!(check(source).unwrap().is_empty(), "{source}");
    }
    for source in [
        "other::declare_class!(struct Delegate;);",
        "fn f() { other::msg_send![device, name]; }",
        "fn f() { objc2::msg_send![element.padding(8.), name]; }",
        "fn f() { objc2::msg_send![device, setValue: custom!()]; }",
        "fn f() { objc2::msg_send_id![element.padding(8.), init]; }",
        "std::thread_local!(static DELEGATE: _ = element.fill(colour););",
    ] {
        assert!(!check(source).unwrap().is_empty(), "accepted {source}");
    }
}
#[test]
fn qualification_path_requires_exact_native_feature_gate() {
    let source = "#[cfg(all(feature = \"test-support\", not(target_arch = \"wasm32\")))] #[path = \"../tests/probes/mod.rs\"] mod probes;";
    assert!(check(source).unwrap().is_empty());
    for name in ["feature", "all", "not", "target_arch"] {
        let raw = source.replace(name, &format!("r#{name}"));
        assert!(check(&raw).unwrap().is_empty(), "{raw}");
    }
    for invalid in [
        source.replace("test-support", "other"),
        source.replace("test-support", "r#test-support"),
        source.replace("wasm32", "r#wasm32"),
        source.replace("not(target_arch", "any(target_arch"),
        source.replace("tests/probes", "src/bypass"),
        source.replace("mod probes", "mod other"),
    ] {
        assert!(!check(&invalid).unwrap().is_empty(), "{invalid}");
    }
}
#[test]
fn allows_local_values_named_like_builders() {
    assert!(
        check("fn share(){ rune::Share::new().file(rune::dirs::AppDirs::cache(&dirs)); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check("fn styled(){ rune::El::cache(el); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        check("fn endpoint(){ web_sys::Location::origin(&location); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check("fn styled(){ rune::El::origin(el, point); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        check("pub use codenomad_client::backend::*;")
            .unwrap()
            .is_empty()
    );
    assert!(!check("pub use rune::*;").unwrap().is_empty());
    assert!(check("fn v(){ let cursor = next(); let reveal = key(); let w = wake; w(); format!(\"{}\", reveal); json!({\"cursor\": cursor}); }").unwrap().is_empty());
    assert!(
        check("use super::contrast; fn v(prefs: &Prefs) { let _ = prefs.contrast(); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check("fn styled(){ el.contrast(1.2); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check("fn styled(){ rune::El::contrast(el, 1.2); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        check("fn v(rows: &mut Vec<usize>) { rows.truncate(10); }")
            .unwrap()
            .is_empty()
    );
    assert!(!check("fn styled(){ el.truncate(); }").unwrap().is_empty());
    assert!(
        !check("fn styled(){ rune::El::truncate(el); }")
            .unwrap()
            .is_empty()
    );
    assert!(
        !check("fn v(){ matches!(x, Some(_) if el.padding(12.)); }")
            .unwrap()
            .is_empty()
    );
}
#[test]
fn cfg_attr_validates_nested_attributes_and_blocks_rune_app() {
    for allowed in [
        "#[cfg_attr(target_os = \"macos\", allow(unused_variables))] fn f(x: i32) {}",
        "#[cfg_attr(test, derive(Clone, Debug))] struct S;",
        "#[unsafe(no_mangle)] pub extern \"system\" fn f() {}",
        "#[cfg_attr(not(target_os = \"linux\"), cfg_attr(test, allow(dead_code)))] fn g() {}",
        "fn q() { let _ = (rune::quit_reason(), rune::quitting()); }",
        "use rune::rune_json::Value; fn j(v: &Value) { let _ = v.as_str(); }",
        "fn jm() { let _ = rune::rune_json::json!({ \"role\": \"window\" }); }",
    ] {
        assert!(check(allowed).unwrap().is_empty(), "{allowed}");
    }
    for rejected in [
        "#[cfg_attr(all(), path = \"outside.rs\")] mod m;",
        "#[cfg_attr(all(), derive(make_style))] struct S;",
        "#[cfg_attr(all(), cfg_attr(all(), path = \"outside.rs\"))] mod m;",
        "#[cfg_attr(all())] fn f() {}",
        "use rune::App; fn f(spec: rune::AppSpec<()>) { let _ = App::new(spec); }",
        "fn jm_style(el: rune::El) { let _ = rune::rune_json::json!({ \"x\": el.padding(8.) }); }",
        "fn jm_other() { let _ = rune::rune_json::other!(1); }",
    ] {
        assert!(!check(rejected).unwrap().is_empty(), "accepted {rejected}");
    }
}
#[test]
fn pinned_visual_api_manifest_is_complete() {
    let host = std::process::Command::new("rustc")
        .args(["--print", "host-tuple"])
        .output()
        .unwrap();
    assert!(host.status.success());
    let host = String::from_utf8(host.stdout).unwrap();
    let metadata = std::process::Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--filter-platform",
            host.trim(),
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        metadata.status.success(),
        "{}",
        String::from_utf8_lossy(&metadata.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&metadata.stdout).unwrap();
    let packages: Vec<_> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|package| matches!(package["name"].as_str(), Some("rune" | "rune-el")))
        .collect();
    assert_eq!(packages.len(), 2, "expected both rune and rune-el packages");
    let semantic = [
        "key",
        "key_ref",
        "set_key",
        "data",
        "child",
        "push_child",
        "children",
        "extend_children",
        "pointer_buttons",
        "long_press_pointer_kinds",
        "keeps_text_selection",
        "wrap",
        "set_wrap",
        "wrap_anywhere",
        "wrap_greedy",
        "no_wrap_range",
        "no_wrap_ranges",
        "wraps",
        "nowrap",
        "set_nowrap",
        "single_line",
        "selectable",
        "set_selectable",
        "selection_enabled",
        "caret_browsing",
        "caret_row_stops",
        "selection_group",
        "selection_copy",
        "selection_copy_html",
        "selection_menu",
        "selection_menu_handler",
        "pill_copy_text",
        "inert",
        "uncopied",
        "copy_breaks",
        "copy_prefix",
        "set_content",
        "link",
        "link_menu",
        "system_context_menu",
        "system_context_menu_handler",
        "spellcheck",
        "spellcheck_skip",
        "spellcheck_skip_range",
        "secure",
        "private_input",
        "input_mode",
        "autofill",
        "max_len",
        "href",
        "link_url",
        "description",
        "description_static",
        "role_description",
        "role_description_static",
        "current",
        "a11y_action",
        "a11y_actions",
        "a11y_clip",
        "a11y_exclude",
        "a11y_focused",
        "a11y_modal",
        "a11y_omit_bounds",
        "a11y_replace",
        "a11y_scroll_y",
        "a11y_selected",
        "active_descendant",
        "labelled_by",
        "described_by",
        "controls",
        "owns",
        "busy",
        "invalid",
        "read_only",
        "required",
        "multiselectable",
        "has_popup",
        "orientation",
        "auto_complete",
        "sorted",
        "a11y_value",
        "range_value",
        "live_range_value",
        "range_step",
        "checked",
        "checked_mixed",
        "disabled",
        "aria_disabled",
        "a11y_hidden",
        "test_id",
        "unselectable",
        "live_region",
        "position_in_set",
        "list_start",
        "shortcut_hint",
        "role",
        "set_role",
        "label",
        "label_ref",
        "large_content",
        "large_content_ref",
        "label_static",
        "set_label",
        "level",
        "expanded",
        "accepts_files",
        "accepts_extensions",
        "accepts_drag",
        "accepts_payload",
        "draggable",
        "drag_payload",
        "drag_preview_label",
        "drop_feedback",
        "focusable",
        "keyboard_focus_only",
        "tab_index",
        "focus_group",
        "focus_group_axis",
        "focus_group_wrap",
        "directional_focus",
        "focus_selected",
        "reveal_selected",
        "reveal_caret_on_focus",
        "preserve_focus_on_press",
        "focus_follows",
        "default_button",
        "press_on_return",
        "focus_return",
        "press_focuses_below",
        "hover_passes_below",
        "wheel_passes_below",
        "wheel_dismiss_below",
        "autofocus",
        "modal",
        "modal_tx",
        "key_layer",
        "key_layer_up",
        "key_context",
        "key_context_kv",
        "unset_key_context",
        "with_key_context",
        "modal_click_outside",
        "modal_wheel_outside",
        "modal_secondary_repost",
        "modal_scope",
        "set_on_press",
        "drag_out",
        "drag_out_handler",
        "drag_out_any",
        "pointer_lock",
        "line_home_end",
        "touch_drags_at_once",
        "touch_drag_axis",
        "claims_drag_axis",
        "press_on_down",
        "help",
        "set_help",
        "help_when_truncated",
        "help_when_descendant_truncated",
        "help_row",
        "help_keys",
        "help_open",
        "revealed",
        "isolate",
        "drawn_rect_into",
        "chain_scroll_offset",
        "scroll",
        "set_scroll",
        "scroll_x",
        "set_scroll_x",
        "scroll_x_wheel",
        "set_scroll_x_wheel",
        "scroll_xy",
        "set_scroll_xy",
        "scroll_anchor",
        "no_scroll_anchor",
        "wheel_scrolls",
        "set_wheel_scrolls",
        "virtual_rows_version",
        "virtual_rows_prefix_version",
        "virtual_rows_append_only",
        "virtual_row_heights_version",
        "virtual_selected_row",
        "virtual_row_set_pos",
        "row_count",
        "column_count",
        "row_index",
        "column_index",
        "row_span",
        "column_span",
        "modal_trap",
        "local_only",
        "focus_on_press",
        "tab_always",
        "return_inserts_newline",
        "control_click_presses",
        "input_budget",
        "scroll_resize_proportion",
        "set_scroll_resize_proportion",
        "trailing_space_on_double_click",
        "without_field_menu",
        "select_all_on_focus",
        "virtual_document_copy",
        "chain_on_key",
        "chain_on_key_up",
        "chain_on_key_preview",
        "chain_on_escape",
        "chain_on_input_key",
        "chain_on_submit",
        "chain_on_focus_change",
        "chain_on_focus_within_change",
        "set_on_press_handler",
        "chain_on_press_handler",
        "modal_handler",
        "a11y_action_handler",
        "chain_on_focus_change_handler",
        "chain_on_focus_within_change_handler",
        "chain_on_key_handler",
        "chain_on_key_up_handler",
        "chain_on_key_preview_handler",
        "chain_on_escape_handler",
        "chain_on_input_key_handler",
        "chain_on_submit_handler",
        "key_layer_handler",
        "key_layer_up_handler",
        "chain_on_layout_handler",
        "chain_on_drawn_layout_handler",
        "chain_on_press",
        "chain_on_layout_tx",
        "chain_on_drawn_layout_tx",
        "append_control_description",
        "accepts_drag_handler",
        "draggable_handler",
        "accepts_payload_handler",
        "chain_on_input_change_handler",
        "chain_on_input_selection_handler",
        "chain_on_hover_change_handler",
        "chain_on_pointer_move_local_handler",
        "chain_on_secondary_press_local_handler",
        "chain_on_physical_input_handler",
        "chain_on_touch_handler",
        "chain_on_wheel_handler",
        "chain_on_magnify_handler",
        "chain_on_a11y_action_handler",
        "virtual_selection_skip_eager",
        "virtual_row_estimates_version",
        "virtual_row_labels",
        "virtual_row_labels_erased",
        "hidden",
        "set_hidden",
        "reveal_caret_into",
        "freeze_while_selected",
        "retained",
        "retained_erased",
        "large_content_spec",
        "aria_disabled_pressable",
        "lang",
        "set_lang",
        "lang_ref",
        "span_lang",
        "span_langs",
        "focus_group_memory",
        "focus_group_active",
        "directional_focus_wrap",
        "focus_group_item",
        "no_focus_follows",
        "no_press_on_return",
        "press_on_space_release",
        "space_activates_on_release",
        "landmark_entry",
        "chain_on_background_press",
        "chain_on_middle_press",
        "drawn_rect_and_layout_width_into",
        "drag_selection",
        "accepts_text_drop",
        "coalesce_edits",
        "multi_caret_click",
        "enter_key_hint",
        "autocapitalize",
        "autocorrect",
        "text_substitutions",
        "smart_quotes",
        "smart_dashes",
        "smart_period",
        "text_replacement",
        "text_replacements",
        "scroll_anchor_off_top",
        "scroll_drag_pointer_kinds",
        "set_scroll_drag_pointer_kinds",
        "scroll_mouse_drag",
        "set_scroll_mouse_drag",
        "keyboard_dismiss_mode",
        "set_keyboard_dismiss_mode",
        "keyboard_dismiss_mode_value",
        "a11y_text_actions",
        "modal_exempt",
        "indent_with_tab",
        "writing_tools",
        "modal_primary_repost",
        "claims_menu_keys",
        "modal_accessory",
        "keeps_press_from_within",
        "claims_drag_axis_ratio",
        "maintain_visible_content_position",
        "set_maintain_visible_content_position",
        "chain_scroll_offset_state",
        "chain_scroll_offset_handler",
        "scroll_keep_under_reduced_motion",
        "set_scroll_keep_under_reduced_motion",
        "word_at",
        "preview_drop_uris",
        "modal_escape_dismiss",
        "modal_wheel_through",
    ];
    fn collect(root: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    fn has_doc_hidden(attrs: &[Attribute]) -> bool {
        attrs.iter().any(|attr| {
            if !attr.path().is_ident("doc") {
                return false;
            }
            let Meta::List(list) = &attr.meta else {
                return false;
            };
            list.tokens
                .clone()
                .into_iter()
                .any(|tt| matches!(tt, TokenTree::Ident(id) if id == "hidden"))
        })
    }
    fn skip_outer_attrs(tokens: &[TokenTree], mut i: usize) -> (usize, bool) {
        let mut hidden = false;
        while i + 1 < tokens.len() {
            let TokenTree::Punct(p) = &tokens[i] else {
                break;
            };
            if p.as_char() != '#' {
                break;
            }
            let TokenTree::Group(g) = &tokens[i + 1] else {
                break;
            };
            if g.delimiter() != proc_macro2::Delimiter::Bracket {
                break;
            }
            let inner: Vec<_> = g.stream().into_iter().collect();
            if let [TokenTree::Ident(doc), TokenTree::Group(args)] = inner.as_slice()
                && doc == "doc"
                && args.delimiter() == proc_macro2::Delimiter::Parenthesis
                && args
                    .stream()
                    .into_iter()
                    .any(|tt| matches!(tt, TokenTree::Ident(id) if id == "hidden"))
            {
                hidden = true;
            }
            i += 2;
        }
        (i, hidden)
    }
    fn macro_el_methods(mac: &ImplItemMacro) -> Vec<String> {
        let Some(macro_name) = mac.mac.path.segments.last().map(|s| ident_name(&s.ident)) else {
            return Vec::new();
        };
        if !matches!(
            macro_name.as_str(),
            "el_setter_pairs" | "el_cold_setters" | "live_binding_setters"
        ) {
            return Vec::new();
        }
        let tokens: Vec<_> = mac.mac.tokens.clone().into_iter().collect();
        let mut out = Vec::new();
        for entry in tokens.split(|tt| matches!(tt, TokenTree::Punct(p) if p.as_char() == ';')) {
            if entry.is_empty() {
                continue;
            }
            let (mut i, hidden) = skip_outer_attrs(entry, 0);
            if macro_name == "live_binding_setters" {
                if !hidden && let Some(TokenTree::Ident(id)) = entry.get(i) {
                    out.push(ident_name(id));
                }
                continue;
            }
            let Some(TokenTree::Group(spec)) = entry.get(i) else {
                continue;
            };
            if spec.delimiter() != proc_macro2::Delimiter::Bracket {
                continue;
            }
            i += 1;
            if macro_name == "el_cold_setters" {
                if !hidden && let Some(TokenTree::Ident(id)) = entry.get(i) {
                    out.push(ident_name(id));
                }
                continue;
            }
            if let Some(TokenTree::Ident(first)) = entry.get(i) {
                if !hidden {
                    out.push(ident_name(first));
                }
                i += 1;
                if matches!(entry.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '/') {
                    let (next, set_hidden) = skip_outer_attrs(entry, i + 1);
                    if !hidden
                        && !set_hidden
                        && let Some(TokenTree::Ident(second)) = entry.get(next)
                    {
                        out.push(ident_name(second));
                    }
                }
            }
        }
        out
    }
    let mut missing = Vec::new();
    let mut checked = 0usize;
    for package in packages {
        let pkg_name = package["name"].as_str().unwrap();
        let base = std::path::Path::new(package["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .join("src");
        let mut files = Vec::new();
        collect(&base, &mut files);
        files.sort();
        for path in files {
            let name = format!("{pkg_name}/{}", path.strip_prefix(&base).unwrap().display());
            let source = std::fs::read_to_string(&path).unwrap();
            let file = syn::parse_file(&source).unwrap();
            for item in file.items {
                if let Item::Impl(item) = item {
                    if item.trait_.is_some() {
                        continue;
                    }
                    if let Type::Path(path) = item.self_ty.as_ref() {
                        let is_el = is_ident(&path.path, "El")
                            || (path.path.segments.len() == 2
                                && path.path.segments[0].ident == "crate"
                                && path.path.segments[1].ident.unraw() == "El");
                        if !is_el {
                            continue;
                        }
                    } else {
                        continue;
                    }
                    for item in item.items {
                        let methods = match item {
                            ImplItem::Fn(method) => {
                                if !matches!(method.vis, Visibility::Public(_))
                                    || has_doc_hidden(&method.attrs)
                                {
                                    continue;
                                }
                                vec![ident_name(&method.sig.ident)]
                            }
                            ImplItem::Macro(mac) => macro_el_methods(&mac),
                            _ => continue,
                        };
                        for ident in methods {
                            checked += 1;
                            if !forbidden(&ident)
                                && !semantic.contains(&ident.as_str())
                                && !ident.starts_with("on_")
                            {
                                missing.push(format!("{name}::{ident}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        checked >= 200,
        "expected pinned rune/rune-el scan to cover El APIs, found only {checked}"
    );
    assert!(
        missing.is_empty(),
        "unclassified Rune APIs: {}",
        missing.join(", ")
    );
}

#[test]
fn rune_el_visual_and_semantic_apis_respect_boundary() {
    for rejected in [
        "fn v(el: rune::El) { let _ = el.border_bottom_color(); }",
        "fn v(el: rune::El) { let _ = el.animated_width(120.0, anim); }",
        "fn v(el: rune::El) { let _ = el.live_rotate_x(&angle); }",
        "fn v(el: rune::El) { let _ = el.press_scale_inset(2.0, 2.0); }",
        "fn v(el: rune::El) { let _ = el.truncate_middle_options(opts); }",
        "fn v(el: rune::El) { let _ = el.mount_whole(); }",
        "fn v(mut el: rune::El) { let _ = el.cold_mut(); }",
        "fn v(el: rune::El) { let _ = el.layer_filter(filter); }",
        "fn v(el: rune::El) { let _ = el.layer_mips(true); }",
        "fn v(el: rune::El) { let _ = el.origin(0.5, 0.5); }",
        "fn v(el: rune::El) { let _ = el.render_effect(fx); }",
        "fn v(el: rune::El) { let _ = el.text_wrap(w); }",
        "fn v(el: rune::El) { let _ = el.span_hover(0..1, paint); }",
        "fn v(el: rune::El) { let _ = el.contents(); }",
        "fn v(el: rune::El) { let _ = el.self_center_clamped(); }",
        "fn v(el: rune::El) { let _ = el.focus_reveal(spec); }",
        "fn v(el: rune::El) { let _ = el.inline_code_box(box_); }",
        "fn v(el: rune::El) { let _ = el.text_stroke_range(0..1, stroke); }",
        "fn v(el: rune::El) { let _ = el.text_shadow_range(0..1, shadow); }",
        "fn v(el: rune::El) { let _ = el.wrap_trailing_spaces(true); }",
        "fn v(el: rune::El) { let _ = el.calibrate_baseline(true); }",
        "fn v(el: rune::El) { let _ = el.live_cutout_circle(b); }",
        "fn v(el: rune::El) { let _ = el.selection_drag_image(|_: &(), _| None); }",
        "fn v(el: rune::El) { let _ = el.selection_drag_image_handler(h); }",
        "fn v(el: rune::El) { let _ = el.selection_drag_image_any(|_| None); }",
    ] {
        assert!(!check(rejected).unwrap().is_empty(), "accepted {rejected}");
    }
    for allowed in [
        "fn v(el: rune::El) { let _ = el.lang(\"fr\").focus_group_memory(true); }",
        "fn v(el: rune::El) { let _ = el.keyboard_dismiss_mode(mode); }",
        "fn v(el: rune::El) { let _ = el.modal_exempt(true).indent_with_tab(false).writing_tools(mode); }",
        "fn v(el: rune::El) { let _ = el.modal_escape_dismiss(false).modal_wheel_through(true).preview_drop_uris(4096); }",
        "fn v(el: rune::El) { let _ = el.a11y_text_actions(&[]); }",
        "fn v(el: rune::El) { let _ = el.private_input(true); }",
        "fn v(url: &url::Url) { let _ = url.origin(); }",
        "fn v<'a>(change: &'a rune::SelectionChange, tx: &'a rune::Tx) -> Option<&'a rune::TextSelection> { change.selection().or_else(|| tx.text_selection()) }",
    ] {
        assert!(check(allowed).unwrap().is_empty(), "rejected {allowed}");
    }
}

#[test]
fn allows_pick_and_picked_imports_while_rejecting_unreviewed_rune_imports() {
    for allowed in [
        "use rune::Pick; fn hit(rt: &rune::Runtime<()>) { let _ = rt.element_at_with(1., 2., Pick::new().interactive(true)); }",
        "use rune::{Pick, Picked, Runtime}; fn hit(rt: &Runtime<()>) -> Option<Picked> { rt.element_at_with(1., 2., Pick::new().interactive(true)) }",
    ] {
        assert!(check(allowed).unwrap().is_empty(), "rejected {allowed}");
    }
    for rejected in ["use rune::PaintCommand;", "use rune::UnclassifiedApi;"] {
        assert!(!check(rejected).unwrap().is_empty(), "accepted {rejected}");
    }
}
