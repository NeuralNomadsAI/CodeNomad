//! Conservative AST boundary: application code composes semantic theme components.
//! Raw style APIs are forbidden independently of the expression supplying their values.
mod builders;
use proc_macro2::{Group, Span, TokenStream, TokenTree};
use syn::{
    ext::IdentExt,
    visit::{self, Visit},
    *,
};

const METHODS: &str = "w set_w h set_h size set_size aspect_ratio aspect_fit w_full set_w_full w_fit set_w_fit w_frac set_w_frac h_full set_h_full h_fit set_h_fit h_frac set_h_frac grow set_grow padding set_padding px set_px py set_py pt set_pt pb set_pb pl set_pl pr set_pr gap set_gap gaps set_gaps center_y set_center_y center set_center justify_between set_justify_between justify_end set_justify_end flex_wrap set_flex_wrap items_start items_end items_center items_stretch self_auto self_start self_center self_end self_stretch justify_start justify_center justify_around justify_evenly min_w max_w min_h max_h set_min_w set_max_w set_min_h set_max_h mx my mt mb ml mr set_mx set_my set_mt set_mb set_ml set_mr shrink set_shrink equal_columns grid_cell absolute set_absolute pin set_pin fill set_fill radius set_radius continuous_corners corners border set_border border_sides border_layout border_gradient border_dash border_dash_phase shadow box_shadow gradient radial_gradient linear_gradient shape pixels pixels_fit outline opacity set_opacity blur blur_motion dim layer_opacity dissolve hover set_hover press font set_font color set_color alpha from_oklab from_rgba rgb rgba hex hsl hsla growth virtual_rows auto_grow text_input placeholder motion transition spring animate live_opacity live_blur live_offset live_scale live_rotation live_trim live_fill live_rect live_text_color live_border live_shadow live_gradient";
const PINNED_BUILDERS: &str = "above absolute advance_in align anchor_rect anchored anchored_fit anchored_round anchored_unscaled animate_edit_layout animate_layout animated_changes arrives_whole aspect_fit aspect_ratio backdrop_blur blur blur_motion border border_dash border_dash_phase border_gradient border_layout border_sides box_shadow cache cache_key caret center center_y chain_hover_change_any child_exit chromium clip_corners clip_fade clip_fade_linear clip_rounded clip_soft color continuous_corners core_animation corners cursor cutout_circle cycle decorations dim dir dissolve drag_preview drag_preview_opacity enter_delay equal_columns exact_lines fill flex_wrap fold_feather fold_glide font gap gaps gradient grid_cell group_color group_opacity grow growth growth_card h h_full hairline hanging_indent hanging_indent_chars hit hold_landing_width hover hover_alone hover_delays hover_group hover_group_focus hover_group_shared hover_motion hover_motion_within hover_within_curves icon_one_color icon_rotation ime_cursor ime_option_as_alt instant_changes items_center items_end items_start items_stretch joined_row_face justify justify_around justify_between justify_center justify_end justify_evenly justify_start justify_total_fit layer_opacity lead linear_gradient live_border live_gradient live_h_frac live_shadow live_text live_text_color live_w_frac looping mark matched matched_crop max_h max_lines max_w mb min_h min_w mirror_in_rtl ml motion motion_intent motion_snaps mr mt mx my native_surface no_window_drag offset offset_motion opacity opacity_motion origin outline outside_list_disc padding paint_contained paint_order pb pill_colors pill_icon pill_style pin pixel_snap pixels pixels_fit pl placeholder placeholder_font pr press press_color press_scale pt px py radial_gradient radius raise reveal rich_style rotate rotate_motion rounded_lines scale scale_motion scroll_drag_auto_scroll selection_color selection_style self_center self_end self_start self_stretch sequence set_absolute set_align set_aspect_ratio set_border set_center set_center_y set_clip_soft set_color set_fill set_flex_wrap set_font set_gap set_gaps set_grow set_h set_h_full set_hanging_indent set_hanging_indent_chars set_hover set_items_center set_items_end set_items_start set_items_stretch set_justify_between set_justify_center set_justify_end set_justify_start set_max_h set_max_w set_mb set_min_h set_min_w set_ml set_mr set_mt set_mx set_my set_opacity set_padding set_pb set_pin set_pl set_pr set_press set_pt set_px set_py set_radius set_scroll_drag_auto_scroll set_self_center set_self_end set_self_start set_self_stretch set_shrink set_shrink_by set_size set_truncate set_w set_w_frac set_w_full shadow shape shrink shrink_by size span_radius span_ring span_rings spans sticky_bottom sticky_left sticky_top sticky_top_showing streaming strike strikes stuck_fade stuck_reveal stuck_shadow surface_anchor surface_unscaled system_material system_material_with text_case text_highlight text_highlights time_scale token_motion trace_name trace_namespace transition truncate truncate_fade truncate_fade_width truncate_head truncate_middle unmirrored video virtual_row_heights w w_frac w_full whole_rows width_leads window_drag wrap_scroll_area";
const TYPES: &str = "Color TextStyle Style Shadow Spring GrowthSpec Insets Edges Corners Gradient Border Kit Theme Dimension";
const ADDITIONAL_VISUAL: &str = "focus_ring focus_ring_for focus_within_ring focus_visible_within_ring focus_highlight focus_fill focus_border focus_within_flat no_focus_ring effect effect_bleed effect_backdrop effect_applies_opacity effect_data grid_caret drag_threshold help_above help_side help_delay help_anchor text_help text_helps by_line dir_by_paragraph pill pills pill_with_image pill_image pill_inline_image trailing_on_last_line field_menu inline inline_icon inline_image bind_path ride_trailing ride_bottom scroll_edge_fade scroll_fade scroll_margin virtualize virtual_overscan virtual_sticky_headers svg load_mime anchored_in window_resize ime_option_as_alt_mode ime_purpose hover_tracks_bounds frame_motion transition_motion enter_in_instant instant_entrances matched_motion matched_in_place loop_times span_box span_boxes overline overlines line_fill line_fills elide_middle elide_middle_with elide_head link_cursor no_disabled_cursor align_y set_align_y text_indent set_text_indent text_geometry text_stroke set_text_stroke text_shadow text_shadows add_text_shadow clear_text_shadows text_gradient set_text_gradient caret_color caret_blink caret_style code_block_style code_line_numbers code_padding code_spacing code_line_number_color code_gutter_divider pixels_wrap pixels_tile pixels_tint image_filter hover_fill press_fill hover_border press_border press_offset cutout_circles press_motion token_hover_motion hover_motion_curves token_press_motion press_motion_curves auto_fit_columns set_auto_fit_columns auto_fill_columns set_auto_fill_columns grid_columns grid_place paint_contained_self highlight_texts virtual_items hover_group_pointer group_focus_within group_motion group_fill group_border on_edge_drag shape_with shape_with_rev web_image web_image_fit icon_stroke_scale icon_anim_fps icon_playback icon_progress live_icon_progress drag_ghost_offset text_byte_order shadow_sequence line_widget shader conceal replace_range replace_ranges span_family span_families span_feature span_features span_features_css span_style span_styles font_features virtual_cols virtual_grid virtual_grid_cols hover_brightness press_brightness conic_gradient brightness brightness_motion text_case_range text_case_ranges mono_tab_columns set_mono_tab_columns line_height_mode set_line_height_mode span_line_height_mode line_layouts set_line_layouts double_underline double_underlines double_strike double_strikes span_baseline_offset span_baseline_offsets text_columns text_columns_with set_text_columns truncate_middle_with set_truncate_middle_with clip_in_scroll span_y_of child_exit_motion slant anchored_backdrop effect_fallback effect_fallback_border field_menu_handler drag_preview_handler live_shape shape_with_live virtual_rows_erased virtual_cols_erased virtual_grid_erased virtual_row_heights_erased virtual_row_estimates virtual_row_estimates_erased child_exit_opacity_motion long_press_delay items_baseline self_baseline transition_opacity_motion scroll_snap_type set_scroll_snap_type scroll_snap_align set_scroll_snap_align scroll_snap_align_xy set_scroll_snap_align_xy scroll_snap_stop set_scroll_snap_stop scroll_padding set_scroll_padding scroll_padding_sides set_scroll_padding_sides scroll_snap_margin set_scroll_snap_margin scroll_snap_margin_sides set_scroll_snap_margin_sides stick_bottom_stop_at set_stick_bottom_stop_at sticky_right hover_scale group_scale click_slop scale_xy skew_xy transform_matrix scale_mode live_scale_screen non_scaling_strokes screen_text mask_linear set_mask_linear mask_fade_x mask_fade_y clear_mask equal_rows set_equal_rows auto_fit_rows set_auto_fit_rows auto_fill_rows set_auto_fill_rows set_grid_columns grid_rows set_grid_rows align_content set_align_content justify_items justify_self grid_auto_flow set_grid_auto_flow motion_blur clear_motion_blur live_motion_blur live_motion_blur_affine overlay_target portal escape_band text_decoration text_decorations reveal_unit reveal_graphemes live_text_reflow blend_mode color_matrix grayscale saturate contrast sepia invert hue_rotate dot_cycle rotate_y rotate_y_motion perspective live_rotate_y shadow_outside clip_x clip_fade_x clip_fade_x_edges clip_fade_x_linear clip_y clip_fade_while_moving exit_delay pixel_snap_offset spans_shared rich_shared hover_radius group_radius rich_certified spans_certified color_spans_shared native_view retained_layer image_menu";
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
fn inline_js(input: parse::ParseStream) -> Result<bool> {
    let key = input.parse::<Ident>()?;
    input.parse::<Token![=]>()?;
    let js = input.parse::<LitStr>()?;
    Ok(key == "inline_js" && js.suffix().is_empty())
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
        || ["foreground", "caption_color", "help_look"].contains(&name)
        || name.starts_with("set_items_")
        || name.starts_with("set_justify_")
        || name.starts_with("set_self_")
        || [
            "foreground",
            "caption_color",
            "help_look",
            "force_focus_rings",
            "titlebar_height",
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
                "Env",
                "ElementInfo",
                "Runtime",
                "Image",
                "ImageCache",
                "Live",
                "TextEdit",
                "Key",
                "KeyEvent",
                "Ime",
                "WheelEvent",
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
                "Mods",
                "TouchPhase",
                "edit",
                "file_dialog",
                "clipboard",
                "set_app_icon_resource",
                "QuitReason",
                "quit_reason",
                "quitting",
                "KeepAwakeGuard",
                "KeepAwakeScope",
                "keep_awake_supported",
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
        } else if !["cfg", "test", "ignore", "allow", "deny", "forbid", "doc"]
            .contains(&name.as_str())
            && !is_ident(path, "link")
            && !is_ident(path, "repr")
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
        if let Member::Named(member) = &node.member {
            if visual_field(member) {
                self.reject(member.span(), "application visual configuration access");
            }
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
        if let Type::Path(path) = node.ty.as_ref() {
            if mentions_app_spec(&path.path) {
                self.reject(node.ident.span(), "AppSpec type alias");
            }
        }
        visit::visit_item_type(self, node);
    }
    fn visit_expr_assign(&mut self, node: &'ast ExprAssign) {
        if let Expr::Field(field) = node.left.as_ref() {
            if let Member::Named(member) = &field.member {
                if visual_field(member) {
                    self.reject(member.span(), "application visual configuration mutation");
                }
            }
        }
        visit::visit_expr_assign(self, node);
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
            && let Some(index) = wasm_bindgen_attr(&node.attrs, inline_js)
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
        let web_origin = names == ["web_sys", "Location", "origin"]
            || names == ["web_sys", "MessageEvent", "origin"];
        if (names.len() > 1 || node.qself.is_some()) && !web_origin {
            let last = names.last().unwrap();
            if forbidden(last) {
                self.reject(node.path.segments.last().unwrap().ident.span(), last);
            }
        }
        visit::visit_expr_path(self, node);
    }
    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let method = ident_name(&node.method);
        // El::mirror_in_rtl takes no arguments and El::scale takes a float.
        let semantic = (method == "contrast" && node.args.is_empty())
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
        let path = path_names(&node.path);
        let name = path.last().unwrap();
        // Only macros whose expansion cannot construct application styles are admitted.
        // Token arguments are parsed as expressions, so nested style calls remain checked.
        let allowed = [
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
            "json",
            "env",
            "option_env",
            "include_str",
            "include_bytes",
            "concat",
            "stringify",
            "cfg",
            "unreachable",
        ];
        let pin = path == ["std", "pin", "pin"] || path == ["core", "pin", "pin"];
        // The Android entry point: it exports a function that calls the named one.
        let entry = path == ["rune", "android_main"];
        // Native notification delegates use Objective-C registration and a retained thread-local.
        let native = path == ["objc2", "declare_class"]
            || path == ["objc2", "msg_send_id"]
            || path == ["std", "thread_local"];
        let standard = allowed.contains(&name.as_str())
            && (path.len() == 1
                || (path.len() == 2 && matches!(path[0].as_str(), "std" | "core" | "alloc"))
                || path == ["serde_json", "json"]);
        if !standard && !pin && !entry && !native {
            self.reject(
                node.path.segments[0].ident.span(),
                &format!("unreviewed macro {name}"),
            );
        }
        if let Ok(args) =
            node.parse_body_with(syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated)
        {
            for arg in &args {
                self.visit_expr(arg);
            }
        } else {
            inspect_tokens(self, node.tokens.clone());
        }
    }
}
fn inspect_tokens(policy: &mut Policy, stream: proc_macro2::TokenStream) {
    let mut access = false;
    let mut colon = false;
    for token in stream {
        let next_colon = matches!(&token, proc_macro2::TokenTree::Punct(p) if p.as_char() == ':');
        let next_access = matches!(&token, proc_macro2::TokenTree::Punct(p) if p.as_char() == '.')
            || (colon && next_colon);
        match token {
            proc_macro2::TokenTree::Ident(i) => {
                let name = ident_name(&i);
                if (access && forbidden(&name))
                    || TYPES.split_whitespace().any(|ty| ty == name)
                    || name == "AppSpec"
                {
                    policy.reject(i.span(), &name);
                }
            }
            proc_macro2::TokenTree::Group(g) => {
                if g.delimiter() == proc_macro2::Delimiter::Brace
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
pub fn check(source: &str) -> syn::Result<Vec<Violation>> {
    check_in(source, false)
}

pub fn check_file(path: &std::path::Path, source: &str) -> syn::Result<Vec<Violation>> {
    let git = path.ancestors().any(|dir| dir.ends_with("src/git"));
    check_in(source, git)
}

fn check_in(source: &str, git_domain: bool) -> syn::Result<Vec<Violation>> {
    let file = syn::parse_file(source)?;
    let mut policy = Policy {
        git_domain,
        ..Policy::default()
    };
    policy.visit_file(&file);
    Ok(policy.errors)
}

#[cfg(test)]
mod tests {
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
        assert!(!check("use rune::Live; fn v() { let value = Live::new(8.); rune::el().padding(value.get()); }").unwrap().is_empty());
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
            "fn f() { objc2::msg_send_id![super(delegate), init]; }",
            "std::thread_local!(static DELEGATE: OnceCell<Delegate> = OnceCell::new(););",
        ] {
            assert!(check(source).unwrap().is_empty(), "{source}");
        }
        for source in [
            "other::declare_class!(struct Delegate;);",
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
            "#[cfg_attr(not(target_os = \"linux\"), cfg_attr(test, allow(dead_code)))] fn g() {}",
            "fn q() { let _ = (rune::quit_reason(), rune::quitting()); }",
        ] {
            assert!(check(allowed).unwrap().is_empty(), "{allowed}");
        }
        for rejected in [
            "#[cfg_attr(all(), path = \"outside.rs\")] mod m;",
            "#[cfg_attr(all(), derive(make_style))] struct S;",
            "#[cfg_attr(all(), cfg_attr(all(), path = \"outside.rs\"))] mod m;",
            "#[cfg_attr(all())] fn f() {}",
            "use rune::App; fn f(spec: rune::AppSpec<()>) { let _ = App::new(spec); }",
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
            .filter(|package| package["name"] == "rune")
            .collect();
        assert_eq!(packages.len(), 1);
        let base = std::path::Path::new(packages[0]["manifest_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .join("src");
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
        let mut files = Vec::new();
        collect(&base, &mut files);
        files.sort();
        let mut missing = Vec::new();
        for path in files {
            let name = path.strip_prefix(&base).unwrap().display().to_string();
            let source = std::fs::read_to_string(&path).unwrap();
            let file = syn::parse_file(&source).unwrap();
            for item in file.items {
                if let Item::Impl(item) = item {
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
                        if let ImplItem::Fn(method) = item {
                            if !matches!(method.vis, Visibility::Public(_)) {
                                continue;
                            }
                            let ident = ident_name(&method.sig.ident);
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
        assert!(
            missing.is_empty(),
            "unclassified Rune APIs: {}",
            missing.join(", ")
        );
    }
}
