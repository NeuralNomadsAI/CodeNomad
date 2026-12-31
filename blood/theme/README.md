# cn.theme

CodeNomad's look. The application builds one `Theme` and lends it to every draw; every control takes `(mut v, t, key, ...)`.

## Theme

| Need | Write |
|---|---|
| A theme | `Theme.built_in(id, dark, high_contrast, touch, locale)`, or `Theme.new(id, dark, high_contrast, touch, inputs, locale)` for a custom palette |
| A colour | `t.c.surface_canvas`, `t.c.text_muted`... Choose by role: the list is `Colors` in `palettes.blood` |
| A translucent colour on a surface | `over(t.c.surface_canvas, t.c.surface_hover_overlay)` |
| A size | `SPACE_SM`, `CONTROL_H`, `t.target(CONTROL_H)` for the finger size on touch |
| A font | `font(.Label)`: the list is `Role` in `theme.blood` |
| A message | `t.tr("settings.title")` |
| With arguments | `t.fill("filesPanel.fold.line", [("line", "12")])` |
| A count | `t.count("settings.servers.remove.tabs", n)`: `key.one` or `key.other`, with `{count}` |
| The languages | `strings.LOCALES`, `strings.Locale.find(tag)`, `.tag()`, `.name()`, `.rtl()` |
| Palettes | `PALETTES`, `built_in(id, dark)`, `default_palette(dark)`, `FIELDS`, `Inputs.from_json`, `Inputs.to_json`, `parse_hex` |

Messages come from the Rust catalogues: `node blood/theme/strings/generate.mjs` rewrites `strings/*.blood`.
