# Browser preview device emulation

The viewport picker (`packages/rune-app/src/preview/viewport_picker.rs`, rendered by `crates/rune-theme-codenomad/src/web_preview.rs` `viewport_trigger` and `viewport_strip`) exposes six fixed presets (`Preset::ALL`): responsive, desktop 1440 × 900, tablet 768 × 1024, tablet landscape 1024 × 768, mobile 390 × 844, and mobile landscape 844 × 390 CSS px. Landscape presets stand in for rotation; never add a separate rotation button.

The toolbar uses a compact icon-plus-chevron combobox trigger (`web-preview-viewport-picker-trigger`, `role="combobox"`, `aria-haspopup="listbox"`, `aria-controls="web-preview-viewport-picker-content"`) showing the active device icon (`ViewportIcon`: Responsive, Desktop, Tablet, Mobile, or Landscape) while keeping the selected preset label in its accessible value and tooltip. Opening the trigger unfolds an inline horizontal preset strip (`web-preview-viewport-picker-content`, `role="listbox"`, `surface-canvas`) between the toolbar and `web-preview-viewport`, shifting the native child WebView downward so the live page stays visible and unobstructed while choosing a preset. Toolbar tooltips open above the toolbar when docked (`Side::Top`) and horizontally along the toolbar when detached (`Side::Right` for leading navigation, `Side::Left` for trailing controls) so tooltips stay outside the native child WebView.

Rune shares the six preset dimensions between desktop child WebViews (`fit_native_viewport` in `packages/rune-app/src/preview/native.rs`) and its sandboxed Web iframe (`packages/rune-app/src/preview/web.rs`). Both fit fixed dimensions into the available canvas without upscaling. The Web `Preset::fit` also computes clip insets in unscaled coordinates.

- **Windows (WebView2)** (`crates/codenomad-desktop-webview/src/windows_impl/mobile.rs`): mobile presets (`390 × 844`, `844 × 390`) apply Chromium device emulation via DevTools protocol commands (`Emulation.setDeviceMetricsOverride`, `Emulation.setTouchEmulationEnabled` with `maxTouchPoints: 5`, `Emulation.setEmitTouchEventsForMouse`, and `Emulation.setUserAgentOverride` using `crates/codenomad-desktop-webview/assets/browser-emulation.json` and the installed WebView2 version). Switching between mobile and desktop profiles reloads the guest; resize-only updates (`same size`, changed scale) update metrics without reloading. Returning to any non-mobile preset clears all overrides and reloads.
- **macOS (`WKWebView`) and Linux X11/XWayland (`WebKitGTK`)** (`crates/codenomad-desktop-webview/src/apple_impl.rs`, `linux_impl.rs`): all six CSS viewports apply through native view geometry and fitted per-view page zoom. Linux WebView creation requires an X11 parent; a native Wayland parent returns `UnsupportedPlatform` (`crates/codenomad-desktop-webview/src/lib.rs`). The adapters apply zoom on each call. A change to the optional mobile viewport updates the user agent and reloads the guest (on Linux, when WebKit settings are available). Mobile presets use `Mozilla/5.0 (Mobile) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile Safari/605.1.15`; leaving mobile restores the desktop identity. Changes between non-mobile presets update geometry and zoom in place.
- **Web (WASM) iframe fallback** (`packages/rune-app/src/preview/web.rs`): changes dimensions and fitted scale only. Translated hints (`browser.viewport.emulationHint`, `browser.viewport.webkitEmulationHint`, `browser.viewport.dimensionsOnly`) distinguish Chromium emulation, native WebKit profiles and dimensions-only previews.
- **Android and iOS apps** (`packages/rune-app/src/preview/mobile.rs`, `packages/rune-app/src/preview/view.rs`): uses the responsive native canvas and omits the viewport picker.

Profiles exclude mobile OS text settings, keyboard occlusion and browser/system bars. Never expose application privileges or a general CDP bridge to preview pages.

## Native WebKit profile contract

Native child views receive fitted bounds and optional fixed viewport dimensions from `packages/rune-app/src/preview/native.rs`. Responsive uses the available canvas; fixed presets scale to fit within the canvas across application zoom, monitor DPI and clipped viewports.

| Property | Windows WebView2 mobile | macOS WKWebView | Linux WebKitGTK (X11/XWayland) |
| --- | --- | --- | --- |
| Portrait / landscape CSS viewport | 390 × 844 / 844 × 390 | Same | Same |
| HTTP / JS mobile identity | Android Chromium | Matching generic WebKit | Matching generic WebKit |
| DPR | 2.75 (`deviceScaleFactor`) | Native density / engine scaling | Monitor scale × fitted page zoom |
| Screen / screen orientation | Profile dimensions, portrait-primary/0 or landscape-primary/90 | Native desktop screen/orientation | Native desktop screen |
| CSS orientation | Viewport | Viewport | Viewport |
| pointer / hover media | coarse / none | Native fine / hover on desktop | Native fine / hover on desktop |
| maxTouchPoints | 5 | Engine default | Engine default |
| Input | Native touch from mouse | Native mouse | Engine input |
| Platform / mobile client hints | Linux armv8l / Android | Native desktop platform / engine hints | Native desktop platform / engine hints |

Core viewport and user-agent behavior uses native APIs; never shim JS getters. Rune restores desktop window bounds and application zoom separately from page fitting (`packages/rune-app/src/platform/window_placement.rs`, `packages/rune-app/src/platform/titlebar.rs`). Rune tests cover desktop geometry in `packages/rune-app/src/preview/native.rs`, Web fitting and clipping in `packages/rune-app/src/preview/viewport_picker.rs`, and selection in `packages/rune-app/src/preview/tests/viewport_picker.rs`.
