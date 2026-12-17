mod labels;
mod word_diff;

#[cfg(test)]
mod tests;

use crate::{kit, layout::dark};
pub(crate) use labels::diff_labels;
pub use rune::image::{Image, ImageCache};
use rune::{El, Tx, Waker};
pub use rune_kit::diff::LineRef;
pub use rune_kit::diff::{
    DiffMode, DiffOptions, DiffState, FileDiff, LineKind, LineRange, Side, parse,
};
pub use rune_kit::syntax::{Highlighter, lang_for_path};
use std::rc::Rc;
pub use word_diff::refine_word_changes_with_options;
#[cfg(test)]
pub use word_diff::{refine_word_changes, word_diff_ranges};

pub type LineAction<S> = Rc<dyn Fn(&mut S, LineRange, &mut Tx)>;

pub fn image_cache(wake: Waker) -> ImageCache {
    ImageCache::new(wake)
}

pub fn image(image: &Image) -> Option<El> {
    let [width, _] = image.size()?;
    Some(
        rune::el()
            .w_full()
            .max_w(width as f32)
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
    )
}

pub(crate) fn diff_syntax_theme(k: &rune_kit::Kit) -> rune_kit::syntax::SyntaxTheme {
    let base = rune_kit::syntax::SyntaxTheme::from_kit(k);
    // Colour YAML/JSON/object keys (`Property`) in blue (matching `Function`'s calibrated
    // blue hue) while keeping `String` values in green (`from_kit` hue 145°).
    base.with(
        rune_kit::syntax::Syntax::Property,
        base.color(rune_kit::syntax::Syntax::Function),
    )
}

pub fn view<S: 'static>(
    state: &S,
    key: String,
    get: impl Fn(&S) -> &DiffState + 'static,
    get_mut: impl Fn(&mut S) -> &mut DiffState + 'static,
    comment: Option<LineAction<S>>,
) -> El {
    let single_file = get(state).files().len() == 1;
    let k = kit(dark());
    let locale = crate::catalogue::render_locale(|| "en");
    let code_font = rune::TextStyle {
        size: 12.0,
        line_height: 18.0,
        ..k.ty.mono
    };
    let mut view = rune_kit::diff::DiffView::new(get, get_mut)
        .key(key)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .code_font(code_font)
        .syntax_theme(diff_syntax_theme(&k))
        .labels(diff_labels(locale));
    if single_file {
        view = view.header_height(0.0);
    }
    let view = match comment {
        Some(comment) => view.on_comment(move |s, lines, tx| comment(s, lines, tx)),
        None => view,
    };
    view.build(state, &k)
}
