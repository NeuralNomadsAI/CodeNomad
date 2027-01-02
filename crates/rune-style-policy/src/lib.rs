//! Conservative AST boundary: application code composes semantic theme components.
//! Raw style APIs are forbidden independently of the expression supplying their values.
mod builders;
mod macros;
pub use builders::Bindings;
use proc_macro2::{Group, Span, TokenStream, TokenTree};
use syn::{
    ext::IdentExt,
    visit::{self, Visit},
    *,
};

const METHODS: &str = "w set_w h set_h size set_size aspect_ratio aspect_fit w_full set_w_full w_fit set_w_fit w_frac set_w_frac h_full set_h_full h_fit set_h_fit h_frac set_h_frac grow set_grow padding set_padding px set_px py set_py pt set_pt pb set_pb pl set_pl pr set_pr gap set_gap gaps set_gaps center_y set_center_y center set_center justify_between set_justify_between justify_end set_justify_end flex_wrap set_flex_wrap items_start items_end items_center items_stretch self_auto self_start self_center self_end self_stretch justify_start justify_center justify_around justify_evenly min_w max_w min_h max_h set_min_w set_max_w set_min_h set_max_h mx my mt mb ml mr set_mx set_my set_mt set_mb set_ml set_mr shrink set_shrink equal_columns grid_cell absolute set_absolute pin set_pin fill set_fill radius set_radius continuous_corners corners border set_border border_sides border_layout border_gradient border_dash border_dash_phase shadow box_shadow gradient radial_gradient linear_gradient shape pixels pixels_fit outline opacity set_opacity blur blur_motion dim layer_opacity dissolve hover set_hover press font set_font color set_color alpha from_oklab from_rgba rgb rgba hex hsl hsla growth virtual_rows auto_grow text_input placeholder motion transition spring animate live_opacity live_blur live_offset live_scale live_rotation live_trim live_fill live_rect live_text_color live_border live_shadow live_gradient";
const PINNED_BUILDERS: &str = "above absolute advance_in align anchor_rect anchored anchored_fit anchored_round anchored_unscaled animate_edit_layout animate_layout animated_changes arrives_whole aspect_fit aspect_ratio backdrop_blur blur blur_motion border border_dash border_dash_phase border_gradient border_layout border_sides box_shadow cache cache_key caret center center_y chain_hover_change_any child_exit chromium clip_corners clip_fade clip_fade_linear clip_rounded clip_soft color continuous_corners core_animation corners cursor cutout_circle cycle decorations dim dir dissolve drag_preview drag_preview_opacity enter_delay equal_columns exact_lines fill flex_wrap fold_feather fold_glide font gap gaps gradient grid_cell group_color group_opacity grow growth growth_card h h_full hairline hanging_indent hanging_indent_chars hanging_indent_leading_whitespace hit hold_landing_width hover hover_alone hover_delays hover_group hover_group_focus hover_group_shared hover_motion hover_motion_within hover_within_curves icon_one_color icon_rotation ime_cursor ime_option_as_alt instant_changes items_center items_end items_start items_stretch joined_row_face justify justify_around justify_between justify_center justify_end justify_evenly justify_start justify_total_fit layer_opacity lead linear_gradient live_border live_gradient live_h_frac live_shadow live_text live_text_color live_w_frac looping mark matched matched_crop max_h max_lines max_w mb min_h min_w mirror_in_rtl ml motion motion_intent motion_snaps mr mt mx my native_surface no_window_drag offset offset_motion opacity opacity_motion origin outline outside_list_disc padding paint_contained paint_order pb pill_colors pill_icon pill_style pin pixel_snap pixels pixels_fit pl placeholder placeholder_font pr press press_color press_scale pt px py radial_gradient radius raise reveal rich_style rotate rotate_motion rounded_lines scale scale_motion scroll_drag_auto_scroll selection_color selection_style self_center self_end self_start self_stretch sequence set_absolute set_align set_aspect_ratio set_border set_center set_center_y set_clip_soft set_color set_fill set_flex_wrap set_font set_gap set_gaps set_grow set_h set_h_full set_hanging_indent set_hanging_indent_chars set_hanging_indent_leading_whitespace set_hover set_items_center set_items_end set_items_start set_items_stretch set_justify_between set_justify_center set_justify_end set_justify_start set_max_h set_max_w set_mb set_min_h set_min_w set_ml set_mr set_mt set_mx set_my set_opacity set_padding set_pb set_pin set_pl set_pr set_press set_pt set_px set_py set_radius set_scroll_drag_auto_scroll set_self_center set_self_end set_self_start set_self_stretch set_shrink set_shrink_by set_size set_truncate set_w set_w_frac set_w_full shadow shape shrink shrink_by size span_radius span_ring span_rings spans sticky_bottom sticky_left sticky_top sticky_top_showing streaming strike strikes stuck_fade stuck_reveal stuck_shadow surface_anchor surface_unscaled system_material system_material_with text_case text_highlight text_highlights time_scale token_motion trace_name trace_namespace transition truncate truncate_fade truncate_fade_width truncate_head truncate_middle unmirrored video virtual_row_heights w w_frac w_full whole_rows width_leads window_drag wrap_scroll_area";
const TYPES: &str = "Color TextStyle Style Shadow Spring GrowthSpec Insets Edges Corners Gradient Border Kit Theme Dimension";
const ADDITIONAL_VISUAL: &str = "focus_ring focus_ring_for focus_within_ring focus_visible_within_ring focus_highlight focus_fill focus_border focus_within_flat no_focus_ring effect effect_bleed effect_backdrop effect_applies_opacity effect_data grid_caret drag_threshold help_above help_side help_delay help_anchor text_help text_helps by_line dir_by_paragraph pill pills pill_with_image pill_image pill_inline_image trailing_on_last_line field_menu inline inline_icon inline_image bind_path ride_trailing ride_bottom scroll_edge_fade scroll_fade scroll_margin virtualize virtual_overscan virtual_sticky_headers svg load_mime anchored_in window_resize ime_option_as_alt_mode ime_purpose hover_tracks_bounds frame_motion transition_motion enter_in_instant instant_entrances matched_motion matched_in_place loop_times span_box span_boxes overline overlines line_fill line_fills elide_middle elide_middle_with elide_head link_cursor no_disabled_cursor align_y set_align_y text_indent set_text_indent text_geometry text_stroke set_text_stroke text_shadow text_shadows add_text_shadow clear_text_shadows text_gradient set_text_gradient caret_color caret_blink caret_style code_block_style code_line_numbers code_padding code_spacing code_line_number_color code_gutter_divider pixels_wrap pixels_tile pixels_tint image_filter hover_fill press_fill hover_border press_border press_offset cutout_circles press_motion token_hover_motion hover_motion_curves token_press_motion press_motion_curves auto_fit_columns set_auto_fit_columns auto_fill_columns set_auto_fill_columns grid_columns grid_place paint_contained_self highlight_texts virtual_items hover_group_pointer group_focus_within group_motion group_fill group_border on_edge_drag shape_with shape_with_rev web_image web_image_fit icon_stroke_scale icon_anim_fps icon_playback icon_progress live_icon_progress drag_ghost_offset text_byte_order shadow_sequence line_widget shader conceal replace_range replace_ranges span_family span_families span_feature span_features span_features_css span_style span_styles font_features virtual_cols virtual_grid virtual_grid_cols hover_brightness press_brightness conic_gradient brightness brightness_motion text_case_range text_case_ranges mono_tab_columns set_mono_tab_columns line_height_mode set_line_height_mode span_line_height_mode line_layouts set_line_layouts double_underline double_underlines double_strike double_strikes span_baseline_offset span_baseline_offsets text_columns text_columns_with set_text_columns truncate_middle_with set_truncate_middle_with clip_in_scroll span_y_of child_exit_motion slant anchored_backdrop effect_fallback effect_fallback_border field_menu_handler drag_preview_handler live_shape shape_with_live virtual_rows_erased virtual_cols_erased virtual_grid_erased virtual_row_heights_erased virtual_row_estimates virtual_row_estimates_erased child_exit_opacity_motion long_press_delay items_baseline self_baseline transition_opacity_motion scroll_snap_type set_scroll_snap_type scroll_snap_align set_scroll_snap_align scroll_snap_align_xy set_scroll_snap_align_xy scroll_snap_stop set_scroll_snap_stop scroll_padding set_scroll_padding scroll_padding_sides set_scroll_padding_sides scroll_snap_margin set_scroll_snap_margin scroll_snap_margin_sides set_scroll_snap_margin_sides stick_bottom_stop_at set_stick_bottom_stop_at sticky_right hover_scale group_scale click_slop scale_xy skew_xy transform_matrix scale_mode live_scale_screen non_scaling_strokes screen_text mask_linear set_mask_linear mask_fade_x mask_fade_y clear_mask equal_rows set_equal_rows auto_fit_rows set_auto_fit_rows auto_fill_rows set_auto_fill_rows set_grid_columns grid_rows set_grid_rows align_content set_align_content justify_items justify_self grid_auto_flow set_grid_auto_flow motion_blur clear_motion_blur live_motion_blur live_motion_blur_affine overlay_target portal escape_band text_decoration text_decorations reveal_unit reveal_graphemes live_text_reflow blend_mode color_matrix grayscale saturate contrast sepia invert hue_rotate dot_cycle rotate_y rotate_y_motion perspective live_rotate_y shadow_outside clip_x clip_fade_x clip_fade_x_edges clip_fade_x_linear clip_y clip_fade_while_moving exit_delay pixel_snap_offset spans_shared rich_shared hover_radius group_radius rich_certified spans_certified color_spans_shared native_view retained_layer image_menu anchored_rect anchored_rect_fit anchored_scope effect_backdrop_bounded effect_backdrop_rect effect_backdrop_coalesce adaptive_stream glide_wrap virtual_sticky_header_levels press_scale_xy layer_isolated line_widgets perspective_origin text_color_motion hit_slop hit_slop_xy hit_slop_edges opacity_in_unprompted scroll_margin_sides spans_with_preedit word_break set_word_break";
const FOCUS_VISUAL: &str = "focus_ring focus_ring_for focus_ring_radius focus_within_ring focus_within_ring_except focus_visible_within_ring focus_ring_always no_focus_ring";
fn ident_name(ident: &Ident) -> String {
    ident.unraw().to_string()
}
fn path_names(path: &Path) -> Vec<String> {
    path.segments.iter().map(|s| ident_name(&s.ident)).collect()
}
fn is_ident(path: &Path, name: &str) -> bool {
    path.get_ident().is_some_and(|id| id.unraw() == name)
}
fn wasm_bindgen_attr(
    attrs: &[Attribute],
    parse: fn(parse::ParseStream) -> Result<bool>,
) -> Option<usize> {
    attrs.iter().position(|attr| {
        let Meta::List(list) = &attr.meta else {
            return false;
        };
        matches!(attr.style, AttrStyle::Outer)
            && is_ident(&list.path, "wasm_bindgen")
            && matches!(list.delimiter, MacroDelimiter::Paren(_))
            && list.parse_args_with(parse).unwrap_or(false)
    })
}
/// Inline JavaScript, or a script of the crate given by its path from the root.
fn js_binding(input: parse::ParseStream) -> Result<bool> {
    let key = input.parse::<Ident>()?;
    input.parse::<Token![=]>()?;
    let js = input.parse::<LitStr>()?;
    Ok(
        (key == "inline_js" || key == "module" && crate_script(&js.value()))
            && js.suffix().is_empty(),
    )
}
/// `/dir/file.js`: one leading slash and no way out of the crate.
fn crate_script(path: &str) -> bool {
    !path.contains(['\\', ':'])
        && std::path::Path::new(path)
            .extension()
            .is_some_and(|extension| extension == "js" || extension == "mjs")
        && path.strip_prefix('/').is_some_and(|relative| {
            relative
                .split('/')
                .all(|segment| !matches!(segment, "" | "." | ".."))
        })
}
fn catch_js_name(input: parse::ParseStream) -> Result<bool> {
    let catch = input.parse::<Ident>()?;
    input.parse::<Token![,]>()?;
    let key = input.parse::<Ident>()?;
    input.parse::<Token![=]>()?;
    input.parse::<Ident>()?;
    Ok(catch == "catch" && key == "js_name")
}
fn unraw_cfg(tokens: TokenStream) -> TokenStream {
    tokens
        .into_iter()
        .map(|token| match token {
            TokenTree::Ident(id) => TokenTree::Ident(id.unraw()),
            TokenTree::Group(g) => {
                TokenTree::Group(Group::new(g.delimiter(), unraw_cfg(g.stream())))
            }
            other => other,
        })
        .collect()
}
fn mentions_app_spec(path: &Path) -> bool {
    path.segments.iter().any(|s| s.ident.unraw() == "AppSpec")
}
fn visual_field(member: &Ident) -> bool {
    ["size", "min_size", "families", "fonts"].contains(&ident_name(member).as_str())
}
fn forbidden(name: &str) -> bool {
    METHODS
        .split_whitespace()
        .chain(PINNED_BUILDERS.split_whitespace())
        .chain(TYPES.split_whitespace())
        .chain(ADDITIONAL_VISUAL.split_whitespace())
        .chain(FOCUS_VISUAL.split_whitespace())
        .any(|n| n == name)
        || name.starts_with("set_items_")
        || name.starts_with("set_justify_")
        || name.starts_with("set_self_")
        || [
            "foreground",
            "caption_color",
            "help_look",
            "force_focus_rings",
            "titlebar_height",
            "window_drag_only",
            "window_drag_thresholded",
            "text_input_owned",
            "virtual_fill",
            "set_titlebar",
            "reduced_motion",
            "zoom",
            "set_emoji_family",
            "add_font",
            "window_backdrop",
            "set_window_backdrop",
            "set_window_backdrop_supported",
            "set_window_transparent",
            "set_transparent",
            "set_window_manager_state",
            "set_renderer_kind",
            "set_subpixel_order",
            "set_edr_headroom",
            "set_cursor",
            "set_safe_area",
            "set_keyboard_inset",
            "set_visible_viewport",
            "set_unoccluded_viewport_size",
            "set_keyboard_resizes_viewport",
            "keyboard_shift",
            "anchored_margin",
            "fx_dyn",
            "text_path",
            "set_text_path",
            "visible_rows_inset",
            "line_widget_auto",
            "line_widget_with_height",
            "reflow_motion",
            "reflow_turn",
            "matched_crop_centered",
            "launch_fill",
            "stretch_bottom",
            "shape_between",
            "shape_between_morph",
            "native_view_under",
            "virtual_rows_key_with",
            "virtual_grid_full_rows",
            "virtual_grid_sections",
            "virtual_grid_sections_erased",
            "ignores_invert_colors",
            "rotate_x",
            "rotate_x_motion",
            "rotate_3d",
            "transform_4x4",
            "live_conic_angle",
            "live_dash_phase",
            "screen_box",
            "drop_shadow",
            "absolute_frac",
            "set_absolute_frac",
            "pin_frac",
            "set_pin_frac",
            "left_frac",
            "set_left_frac",
            "top_frac",
            "set_top_frac",
            "right_frac",
            "set_right_frac",
            "bottom_frac",
            "set_bottom_frac",
            "flex_basis",
            "set_flex_basis",
            "flex_basis_frac",
            "set_flex_basis_frac",
            "min_w_frac",
            "set_min_w_frac",
            "min_h_frac",
            "set_min_h_frac",
            "max_w_frac",
            "set_max_w_frac",
            "max_h_frac",
            "set_max_h_frac",
            "max_w_full",
            "set_max_w_full",
            "max_h_full",
            "set_max_h_full",
            "live_width",
            "live_height",
            "live_rotate_x",
            "anchored_flip",
            "anchored_flip_align",
            "anchored_shift",
            "grid_caret_color",
            "caret_on_pointer_focus",
            "animated_width",
            "animated_height",
            "animated_height_auto",
            "mount_whole",
            "pressing_tracks_bounds",
            "viewport_text_fill",
            "scroll_snap_type_value",
            "scroll_snap_align_value",
            "scroll_snap_stop_value",
            "scroll_snap_margin_value",
            "scroll_padding_value",
            "overscroll_behavior",
            "set_overscroll_behavior",
            "overscroll_behavior_x",
            "set_overscroll_behavior_x",
            "overscroll_behavior_y",
            "set_overscroll_behavior_y",
            "always_bounce",
            "set_always_bounce",
            "always_bounce_x",
            "set_always_bounce_x",
            "always_bounce_y",
            "set_always_bounce_y",
            "elide_middle_options",
            "truncate_middle_options",
            "set_truncate_middle_options",
            "virtual_keep_mounted_up_to",
            "virtual_rows_erased_key_with",
            "virtual_cols_erased_key_with",
            "virtual_grid_erased_key_with",
            "ignores_invert_colors_value",
            "press_group",
            "group_press",
            "group_press_scale",
            "group_press_scale_xy",
            "press_scale_inset",
            "group_press_inset",
            "press_scale_snap_reduced_motion",
            "border_linear_gradient",
            "border_bottom_color",
            "occludes",
            "cold_mut",
            "bind_live",
            "static_text_mut",
            "set_virtual_rows",
            "set_virtual_cols",
            "set_virtual_grid",
            "layer_filter",
            "layer_mips",
            "keep_own_exit",
            "live_effect_data",
            "key_scroll",
            "scroll_physics",
            "set_scroll_physics",
            "span_hover",
            "span_hovers",
            "text_wrap",
            "set_text_wrap",
            "ellipsis",
            "ellipsis_el",
            "text_box_trim",
            "set_text_box_trim",
            "text_box_edge",
            "set_text_box_edge",
            "word_spacing",
            "set_word_spacing",
            "font_width",
            "set_font_width",
            "font_synthesis",
            "set_font_synthesis",
            "clip_path",
            "clip_path_with",
            "font_smoothing",
            "font_smoothing_value",
            "glyph_run",
            "render_effect",
            "clear_render_effect",
            "blur_mask",
            "blur_mask_radius",
            "contents",
            "set_contents",
            "self_center_clamped",
            "focus_reveal",
            "inline_code_box",
            "text_stroke_range",
            "text_stroke_ranges",
            "text_shadow_range",
            "text_shadow_ranges",
            "wrap_trailing_spaces",
            "calibrate_baseline",
            "set_calibrate_baseline",
            "live_cutout_circle",
            "selection_drag_image",
            "selection_drag_image_handler",
            "selection_drag_image_any",
        ]
        .contains(&name)
}
#[derive(Debug, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub message: String,
}
#[derive(Default)]
struct Policy {
    errors: Vec<Violation>,
    git_domain: bool,
    bindings: builders::Bindings,
}
impl Policy {
    fn reject(&mut self, span: Span, name: &str) {
        self.errors.push(Violation {
            line: span.start().line,
            message: format!(
                "raw style API `{name}`: use rune-theme-codenomad semantic components"
            ),
        });
    }
    fn check_external_path(&mut self, names: &[String], span: Span) {
        if names.first().is_some_and(|n| n == "rune_theme_codenomad") {
            match names.get(1).map(String::as_str) {
                None | Some("self") => self.reject(span, "theme crate alias"),
                Some("git_panel") if !self.git_domain => self.reject(span, "Git-only controls"),
                Some("tokens" | "Tokens" | "Dimension" | "kit" | "field_kit" | "KitRef") => {
                    self.reject(span, "low-level theme API")
                }
                _ => {}
            }
        }
        if names.first().is_some_and(|n| n == "rune_kit") {
            // The app owns fold and zoom state. The theme builds the corresponding widgets.
            let state_or_key = matches!(names, [_, module, item] if matches!(
                (module.as_str(), item.as_str()),
                ("code_editor", "FoldMap" | "FoldByteMap" | "FoldRange")
                    | ("image_zoom", "ImageZoom" | "StageZoom" | "CLOSE_KEY")
            ));
            if !state_or_key {
                self.reject(span, "rune-kit is adapted inside the shared theme crate");
            }
        }
        if names.first().is_some_and(|n| n == "rune") {
            let allowed = [
                "AppSpec",
                "Compositor",
                "Cx",
                "El",
                "ScrollSpec",
                "Tx",
                "col",
                "row",
                "text",
                "el",
                "run",
                "Waker",
                "WakeKey",
                "WindowHandle",
                "WindowSpec",
                "Taskbar",
                "TaskbarProgress",
                "taskbar",
                "open_window",
                "reveal_path",
                "Env",
                "ElementInfo",
                "Pick",
                "Picked",
                "Runtime",
                "Image",
                "ImageCache",
                "ImageLimits",
                "Live",
                "TextEdit",
                "SelectionChange",
                "TextSelection",
                "Key",
                "KeyEvent",
                "Ime",
                "WheelEvent",
                "WheelForward",
                "KeyPlatform",
                "Keybind",
                "Chord",
                "ChordKey",
                "ChordMod",
                "HasPopup",
                "Orientation",
                "AutoComplete",
                "InputMode",
                "Autofill",
                "PhysicalInput",
                "WindowEvent",
                "LogicalKey",
                "PhysicalKey",
                "PhysicalKeyCode",
                "Shortcut",
                "keyboard_layout_generation",
                "Mods",
                "TouchPhase",
                "edit",
                "dirs",
                "file_dialog",
                "Share",
                "clipboard",
                "set_app_icon_resource",
                "QuitReason",
                "quit_reason",
                "quitting",
                "KeepAwakeGuard",
                "KeepAwakeScope",
                "keep_awake_supported",
                "rune_json",
            ];
            if names.len() < 2 || !allowed.contains(&names[1].as_str()) {
                self.reject(span, "unreviewed Rune API or module alias");
            }
        }
    }
    fn imports<'a>(&mut self, items: impl Iterator<Item = &'a Item>) {
        for item in items {
            if let Item::Use(import) = item {
                let local = self.git_domain;
                self.git_domain &= matches!(import.vis, Visibility::Inherited);
                self.check_import(&import.tree, &mut Vec::new());
                self.git_domain = local;
            }
        }
    }
    fn check_import(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(ident_name(&p.ident));
                self.check_import(&p.tree, prefix);
                prefix.pop();
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.check_import(item, prefix);
                }
            }
            UseTree::Name(n) => {
                let name = ident_name(&n.ident);
                let local_contrast = name == "contrast"
                    && prefix
                        .first()
                        .is_some_and(|root| ["super", "self", "crate"].contains(&root.as_str()));
                if forbidden(&name) && !local_contrast {
                    self.reject(n.ident.span(), &name);
                }
                prefix.push(name);
                self.bindings.import(prefix, &n.ident);
                self.check_external_path(prefix, n.ident.span());
                prefix.pop();
            }
            UseTree::Rename(n) => {
                let name = ident_name(&n.ident);
                if forbidden(&name) || ["rune", "rune_kit", "AppSpec"].contains(&name.as_str()) {
                    self.reject(n.ident.span(), &name);
                }
                prefix.push(name);
                self.bindings.import(prefix, &n.rename);
                self.check_external_path(prefix, n.ident.span());
                prefix.pop();
            }
            UseTree::Glob(n) => {
                self.bindings.glob(prefix);
                if !prefix.first().is_some_and(|root| {
                    ["codenomad_client", "super", "self", "crate"].contains(&root.as_str())
                }) {
                    self.reject(n.star_token.span, "glob import");
                }
            }
        }
    }
    fn check_attribute_meta(&mut self, meta: &Meta) {
        let path = meta.path();
        let name = ident_name(&path.segments.last().unwrap().ident);
        if name == "derive" {
            let Meta::List(list) = meta else {
                self.reject(path.segments[0].ident.span(), "unreviewed derive macro");
                return;
            };
            let parsed = list.parse_nested_meta(|nested| {
                let n = ident_name(&nested.path.segments.last().unwrap().ident);
                if ![
                    "Clone",
                    "Copy",
                    "Debug",
                    "Default",
                    "PartialEq",
                    "Eq",
                    "Hash",
                    "Ord",
                    "PartialOrd",
                ]
                .contains(&n.as_str())
                {
                    self.reject(
                        nested.path.segments[0].ident.span(),
                        "unreviewed derive macro",
                    );
                }
                Ok(())
            });
            if parsed.is_err() {
                self.reject(path.segments[0].ident.span(), "unreviewed derive macro");
            }
        } else if name == "cfg_attr" {
            let Meta::List(list) = meta else {
                self.reject(path.segments[0].ident.span(), "unreviewed attribute macro");
                return;
            };
            let Ok(items) = list
                .parse_args_with(syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                self.reject(path.segments[0].ident.span(), "unreviewed attribute macro");
                return;
            };
            if items.len() < 2 {
                self.reject(path.segments[0].ident.span(), "unreviewed attribute macro");
                return;
            }
            for nested in items.iter().skip(1) {
                self.check_attribute_meta(nested);
            }
        } else if !["cfg", "test", "ignore", "allow", "deny", "forbid", "must_use", "doc"]
            .contains(&name.as_str())
            && !is_ident(path, "link")
            && !is_ident(path, "repr")
            // The variant `derive(Default)` picks.
            && !is_ident(path, "default")
            // JNI entry points: a symbol name, never a style.
            && !matches!(meta, Meta::List(list) if is_ident(path, "unsafe") && list.tokens.to_string() == "no_mangle")
        {
            self.reject(path.segments[0].ident.span(), "unreviewed attribute macro");
        }
    }
}
impl<'ast> Visit<'ast> for Policy {
    fn visit_file(&mut self, file: &'ast File) {
        self.imports(file.items.iter());
        visit::visit_file(self, file);
    }
    fn visit_block(&mut self, block: &'ast Block) {
        let scope = self.bindings.clone();
        self.imports(block.stmts.iter().filter_map(|s| match s {
            Stmt::Item(item) => Some(item),
            _ => None,
        }));
        visit::visit_block(self, block);
        self.bindings = scope;
    }
    fn visit_local(&mut self, local: &'ast Local) {
        visit::visit_local(self, local);
        self.bindings.bind(local);
    }
    fn visit_expr_field(&mut self, node: &'ast ExprField) {
        if let Member::Named(member) = &node.member
            && visual_field(member)
        {
            self.reject(member.span(), "application visual configuration access");
        }
        visit::visit_expr_field(self, node);
    }
    fn visit_pat_struct(&mut self, node: &'ast PatStruct) {
        if mentions_app_spec(&node.path) {
            self.reject(
                node.path.segments[0].ident.span(),
                "application visual configuration pattern",
            );
        }
        visit::visit_pat_struct(self, node);
    }
    fn visit_path(&mut self, node: &'ast Path) {
        let names = path_names(node);
        if let Some(first) = node.segments.first() {
            self.check_external_path(&names, first.ident.span());
        }
        visit::visit_path(self, node);
    }
    fn visit_item_extern_crate(&mut self, node: &'ast ItemExternCrate) {
        self.reject(node.ident.span(), "unreviewed extern crate alias");
    }
    fn visit_item_type(&mut self, node: &'ast ItemType) {
        if let Type::Path(path) = node.ty.as_ref()
            && mentions_app_spec(&path.path)
        {
            self.reject(node.ident.span(), "AppSpec type alias");
        }
        visit::visit_item_type(self, node);
    }
    fn visit_expr_assign(&mut self, node: &'ast ExprAssign) {
        if let Expr::Field(field) = node.left.as_ref()
            && let Member::Named(member) = &field.member
            && visual_field(member)
        {
            self.reject(member.span(), "application visual configuration mutation");
        }
        visit::visit_expr_assign(self, node);
        if let Expr::Path(p) = node.left.as_ref()
            && let Some(name) = p.path.get_ident()
        {
            self.bindings.assign(name, Some(&node.right));
        }
    }
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        let qualification = node.ident.unraw() == "probes" && node.content.is_none() && node.attrs.len() == 2
            && node.attrs.iter().any(|a| matches!(&a.meta, Meta::List(m)
                if is_ident(&m.path, "cfg") && unraw_cfg(m.tokens.clone()).to_string() == "all (feature = \"test-support\" , not (target_arch = \"wasm32\"))"))
            && node.attrs.iter().any(|a| matches!(&a.meta, Meta::NameValue(m)
                if is_ident(&m.path, "path") && matches!(&m.value, Expr::Lit(e)
                    if matches!(&e.lit, Lit::Str(s) if s.value() == "../tests/probes/mod.rs"))));
        if !qualification {
            let scope = self.bindings.clone();
            if let Some((_, items)) = &node.content {
                self.bindings = scope.child();
                self.imports(items.iter());
            }
            visit::visit_item_mod(self, node);
            self.bindings = scope;
        }
    }
    fn visit_item_foreign_mod(&mut self, node: &'ast ItemForeignMod) {
        if let Some(abi) = &node.abi.name
            && abi.value() == "C"
            && abi.suffix().is_empty()
            && let Some(index) = wasm_bindgen_attr(&node.attrs, js_binding)
        {
            // Visit everything except one reviewed binding per declaration.
            let mut block = node.clone();
            block.attrs.remove(index);
            for item in &mut block.items {
                if let ForeignItem::Fn(function) = item
                    && let Some(index) = wasm_bindgen_attr(&function.attrs, catch_js_name)
                {
                    function.attrs.remove(index);
                }
            }
            visit::visit_item_foreign_mod(self, &block);
        } else {
            visit::visit_item_foreign_mod(self, node);
        }
    }
    fn visit_attribute(&mut self, node: &'ast Attribute) {
        self.check_attribute_meta(&node.meta);
    }
    fn visit_expr_struct(&mut self, node: &'ast ExprStruct) {
        for field in &node.fields {
            if let Member::Named(member) = &field.member {
                let name = ident_name(member);
                if ["families", "fonts", "min_size"].contains(&name.as_str())
                    || (name == "size"
                        && node.path.segments.last().unwrap().ident.unraw() == "AppSpec")
                {
                    self.reject(member.span(), "application visual configuration field");
                }
            }
        }
        visit::visit_expr_struct(self, node);
    }
    fn visit_expr_path(&mut self, node: &'ast ExprPath) {
        let names = path_names(&node.path);
        if names.windows(2).any(|pair| pair == ["AppSpec", "new"]) {
            self.reject(node.path.segments[0].ident.span(), "AppSpec::new");
        }
        let nonvisual = names == ["web_sys", "Location", "origin"]
            || names == ["web_sys", "MessageEvent", "origin"]
            || names == ["rune", "dirs", "AppDirs", "cache"];
        if (names.len() > 1 || node.qself.is_some()) && !nonvisual {
            let last = names.last().unwrap();
            if forbidden(last) {
                self.reject(node.path.segments.last().unwrap().ident.span(), last);
            }
        }
        visit::visit_expr_path(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let method = ident_name(&node.method);
        // El::mirror_in_rtl takes no arguments, El::scale a float and El::origin two (Url::origin none).
        let semantic = (matches!(method.as_str(), "contrast" | "origin") && node.args.is_empty())
            || (matches!(method.as_str(), "truncate" | "mirror_in_rtl") && node.args.len() == 1)
            || (method == "scale"
                && matches!(node.args.first(), Some(Expr::Path(p))
                if p.path.segments.iter().rev().nth(1).is_some_and(|s| s.ident == "HeaderScale")));
        if (forbidden(&method) && !semantic) || self.bindings.visual_override(node) {
            self.reject(node.method.span(), &method);
        }
        visit::visit_expr_method_call(self, node);
    }
    fn visit_path_segment(&mut self, node: &'ast PathSegment) {
        // Type names remain reserved. Bare local values may share builder names
        // (pagination cursor, callback w); method calls and qualified paths are
        // checked by their own visitors.
        let name = ident_name(&node.ident);
        if TYPES.split_whitespace().any(|ty| ty == name) {
            self.reject(node.ident.span(), &name);
        }
        visit::visit_path_segment(self, node);
    }
    fn visit_macro(&mut self, node: &'ast Macro) {
        macros::inspect(self, node);
    }
}
pub fn check(source: &str) -> syn::Result<Vec<Violation>> {
    check_module("".as_ref(), source, None).map(|(errors, _)| errors)
}

pub fn check_module(
    path: &std::path::Path,
    source: &str,
    parent: Option<&Bindings>,
) -> syn::Result<(Vec<Violation>, Bindings)> {
    let file = syn::parse_file(source)?;
    let mut policy = Policy {
        git_domain: path.ancestors().any(|dir| dir.ends_with("src/git")),
        bindings: parent.map(Bindings::child).unwrap_or_default(),
        ..Policy::default()
    };
    policy.visit_file(&file);
    Ok((policy.errors, policy.bindings))
}

#[cfg(test)]
mod tests;
