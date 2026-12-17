# README workspace capture

`workspace-2.0.png` is a 1600×900 Chromium capture of the CodeNomad 2.0 WebAssembly interface served by `codenomad-rs` in the Classic dark palette with English labels and shortcut hints hidden. It shows six demo project tabs, expanded nested session families, a conversation with timeline navigation, and the Missions 3.0 task tree using demo data with no personal sessions or provider credentials.

# Integration Plugins captures

`integration-plugins-{light,dark}.png` show the real Plugins rows of two integrations and a plain plugin with
synthetic data: one integration's state line offers to install its application part, the other to attach a
document. The same test writes `integration-state-<state>-{light,dark}.png`, one Blender row per state line.
`packages/ui/tests/browser/integration-plugin-row.test.ts` (in a `legacy` checkout) generates them when `CODENOMAD_INTEGRATION_SCREENSHOTS`
names an output directory.

# README animated tour

`codenomad-2.0-tour.gif` (14.3 s, 960×540, 12 fps, two-pass palette) loops five demo highlights from the CodeNomad 2.0 recordings: live three-level recursive Mission sessions, real-time Message content filters, a syntax-highlighted Git split diff, the built-in Web Preview with dark mode and mobile viewport emulation, and the native Desktop Settings window (palettes, contrast, ten languages including RTL Hebrew, and Saved Servers).

# Help home tour

The help home page's `{{tour-video}}` block uses two silent CodeNomad 2.0 assets recorded against isolated demo repositories (`trailcast` and demo server entries) with no personal data, captions, or title cards.

`codenomad-tour.mp4` (44.0 s, 1280×720, 30 fps, H.264 High `yuv420p`, no audio track, `+faststart`, about 2.5 MB) joins seven scenes with 0.25 s crossfades:

- **Missions 3.0 live cascade**: three levels of nested parallel sub-missions and worker sessions spawning and transitioning from `WORKING` to `IDLE` in the session tree;
- **Mission documents**: opening the Mission Overview and a completed task brief/report document;
- **Message content filters**: toggling presets (`Nothing`, `Everything`, `Balanced`) and individual tool visibility live against a conversation transcript;
- **Built-in Git**: opening a syntax-highlighted split diff in **Files → Changes** and reviewing commit history and diffs in **Files → Commits**;
- **Built-in Web Preview**: opening the local `trailcast` web app inside the session preview, toggling dark mode, and switching to the mobile viewport (`390×844`);
- **Native Desktop Settings**: floating desktop Settings window showing palettes (`Classic`, `Basalt`, `Lichen`), High Contrast, Light/Dark mode, the ten-language switcher (including Simplified Chinese and RTL Hebrew), Saved Servers, and Remote Access;
- **Native Android client**: hardware capture of the native Rust + Rune Android app connected to the demo workspace.

Encode with `libx264 -preset slow -crf 22 -profile:v high -pix_fmt yuv420p -r 30 -an -movflags +faststart`.

`codenomad-tour-poster.jpg` (1280×720, about 119 KB) is scaled with Lanczos from the 1920×1080 Classic dark workspace frame (`ffmpeg -q:v 4`).

Keep the clip at 40–50 s and at most 3.5 MB and the poster at most 200 KB; `scripts/test-help.mjs` checks size, duration, dimensions, codec, the absent audio track, and the faststart layout.
