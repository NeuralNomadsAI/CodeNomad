# Soft palette sources and adaptation

CodeNomad's soft collection adapts the referenced editor themes' surface
relationships under its own localized names and semantic roles. Built-in 13-color
inputs live in `crates/rune-theme-codenomad/assets/palettes.json`, and
`crates/rune-theme-codenomad/src/palettes/derive.rs` derives all normal and
high-contrast tokens from them at runtime.
`packages/rune-app/src/settings/{general,palettes}.rs` filters the palette picker
by appearance. Auto shows one picker for the currently resolved appearance; an
in-progress draft keeps the appearance it was opened for.

| CodeNomad family | Light ID | Dark ID | Visual reference |
| --- | --- | --- | --- |
| Mist / Brume | `porcelain` | `mist` | Zed One Light / One Dark |
| Slate / Ardoise | `dawn` | `slate` | Zed Ayu Light / Ayu Mirage |
| Clay / Argile | `parchment` | `clay` | Zed Gruvbox, soft earth-gray surfaces |
| Linen / Lin | `linen` | — | Solarized's paper/gray-green relationship |
| Iris | `iris` | — | Catppuccin Latte's lavender-gray structure |
| Sage / Sauge | `sage-light` | `sage` | Everforest Soft's gray-green structure |

The first three light IDs stay stable so saved selections and overrides remain
addressable. Classic (with its canvas/panel/tool relationship), Basalt, Fjord,
Lichen, Velvet and Ember use their declared surface colors in normal contrast.
The six soft light palettes put the lightest surface in Base, followed by Secondary.

## Contrast curve

Effective high contrast transforms every palette input before the shared token
and Classic surface derivation. `high_contrast_colors` in `crates/rune-theme-codenomad/src/palettes/derive.rs`
sets contrast `1.3` and pivot shift `0.3`. Each normalized sRGB channel uses
`c' = clamp(pivot + (c - pivot) * contrast, 0, 1)`, rounded to an 8-bit channel.
The pivot mirrors around `0.5`: `0.5 - pivotShift` (`0.2`) for dark palettes,
`0.5 + pivotShift` (`0.8`) for light palettes. All palette inputs share this
image-editor contrast operation. Ordinary token derivation then uses these colors.
Filled-action ink (`--text-on-accent`, `--text-inverted`, `--text-on-success`,
`--button-danger-text`) chooses white for fills with OKLab perceptual lightness
`L < 0.70` and black otherwise. Accent ink (`--text-on-accent`, `--text-inverted`)
follows the palette's original accent, keeping the same ink in normal and high
contrast. Saved palette inputs remain intact, and Off derives the normal tokens
directly from them.

## Theme references

- Zed One, Ayu and Gruvbox: [Zed theme assets](https://github.com/zed-industries/zed/tree/main/assets/themes).
- [Catppuccin for Zed](https://github.com/catppuccin/zed).
- [Everforest for Zed](https://github.com/albertsko/zed-everforest).
- [Original Solarized](https://github.com/altercation/solarized), MIT licensed.

## Theme attribution and MIT notices

The following MIT-licensed references informed the adaptation. Copyright
notices are retained here; the common permission and warranty text below
applies to each reference independently.

- One: Copyright (c) 2014 GitHub Inc.
- Ayu: Copyright (c) 2016 Ike Ku
- Catppuccin: Copyright (c) 2021 Catppuccin
- Everforest Zed port: Copyright (c) 2025 Albert Skonieczny
- Solarized: Copyright (c) 2011 Ethan Schoonover
- Zed's Gruvbox `LICENSE` contains the literal placeholder notice:
  `Copyright (c) <YEAR> <COPYRIGHT HOLDER>`.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Agent conventions

- UI state accepts a color delta only against an existing preset. A mutation introducing a preset supplies its name, appearance and colors; the server checks this under the state owner lock before committing any selection changes in the same patch.
- Rune's built-in palettes, soft families included, declare their 13 source colors in `crates/rune-theme-codenomad/assets/palettes.json` and derive all tokens at runtime through `crates/rune-theme-codenomad/src/palettes/derive.rs`. Participant identity colors are shared within each appearance; selection uses a neutral surface tint, never a participant color; transcript/composer surfaces stay distinct. When changing palette colors or their token mapping, run `cargo +1.99.1 test --locked -p rune-theme-codenomad palettes` and inspect real rendered captures.
- Palette settings follow the resolved appearance in Auto mode. `packages/rune-app/src/settings/general.rs` passes the measured workbench and action widths to `crates/rune-theme-codenomad/src/settings/palette.rs`. The palette workbench stacks when space or touch geometry requires it; square swatches wrap and expose localized field names in tooltips and accessible labels.
