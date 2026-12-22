use crate::{kit, tokens};
use rune::Span;
use rune_kit::syntax::{self, Syntax, SyntaxTheme};
use std::{
    borrow::Borrow,
    cell::RefCell,
    collections::HashMap,
    hash::{Hash, Hasher},
    mem::size_of,
};

const MAX_THEME_ENTRIES: usize = 16;
pub(super) const MAX_SYNTAX_CACHE_ENTRIES: usize = 128;
pub(super) const MAX_SYNTAX_ENTRY_SOURCE_BYTES: usize = 64 * 1024;
pub(super) const MAX_SYNTAX_CACHE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct PaletteFingerprint {
    dark: bool,
    palette: Option<crate::palettes::PaletteKey>,
}

pub(super) fn palette_fingerprint(dark: bool) -> PaletteFingerprint {
    PaletteFingerprint {
        dark,
        palette: crate::palettes::effective(dark).map(|p| p.cache_key()),
    }
}

fn color_bits(color: rune::Color) -> [u32; 4] {
    [
        color.r.to_bits(),
        color.g.to_bits(),
        color.b.to_bits(),
        color.a.to_bits(),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct KitSyntaxInputs {
    kit_dark: bool,
    colors: [[u32; 4]; 6],
}

impl KitSyntaxInputs {
    fn from_kit(kit: &rune_kit::Kit) -> Self {
        let c = &kit.c;
        Self {
            kit_dark: kit.dark,
            colors: [
                color_bits(c.text_base),
                color_bits(c.text_muted),
                color_bits(c.text_faint),
                color_bits(c.text_contrast),
                color_bits(c.success.icon),
                color_bits(c.danger.icon),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ThemeCacheKey {
    appearance: PaletteFingerprint,
    inputs: KitSyntaxInputs,
}

#[derive(Default)]
struct ThemeCache {
    entries: Vec<(ThemeCacheKey, SyntaxTheme)>,
}

impl ThemeCache {
    fn get_or_insert(&mut self, kit: &rune_kit::Kit, dark: bool) -> SyntaxTheme {
        let key = ThemeCacheKey {
            appearance: palette_fingerprint(dark),
            inputs: KitSyntaxInputs::from_kit(kit),
        };
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            let entry = self.entries.remove(pos);
            let theme = entry.1;
            self.entries.push(entry);
            return theme;
        }
        // Match Solid's github-dark / github-light-high-contrast string ink (off-white in dark,
        // high-contrast dark ink in light) instead of rune-kit's green default.
        let theme =
            SyntaxTheme::from_kit(kit).with(Syntax::String, tokens(dark).color("text-primary"));
        if self.entries.len() >= MAX_THEME_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push((key, theme));
        theme
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SpanCacheKey {
    appearance: PaletteFingerprint,
    language: Box<str>,
    source: Box<str>,
}

trait SpanKeyLookup {
    fn as_key(&self) -> (PaletteFingerprint, &str, &str);
}

impl PartialEq for dyn SpanKeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.as_key() == other.as_key()
    }
}

impl Eq for dyn SpanKeyLookup + '_ {}

impl Hash for dyn SpanKeyLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_key().hash(state);
    }
}

impl Hash for SpanCacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_key().hash(state);
    }
}

impl SpanKeyLookup for SpanCacheKey {
    fn as_key(&self) -> (PaletteFingerprint, &str, &str) {
        (self.appearance, &self.language, &self.source)
    }
}

impl SpanKeyLookup for (PaletteFingerprint, &str, &str) {
    fn as_key(&self) -> (PaletteFingerprint, &str, &str) {
        *self
    }
}

impl<'a> Borrow<dyn SpanKeyLookup + 'a> for SpanCacheKey {
    fn borrow(&self) -> &(dyn SpanKeyLookup + 'a) {
        self
    }
}

struct SpanCacheEntry {
    theme: SyntaxTheme,
    spans: Vec<Span>,
    bytes: usize,
    last_used: u64,
}

#[derive(Default)]
struct SpanCache {
    map: HashMap<SpanCacheKey, SpanCacheEntry>,
    total_bytes: usize,
    tick: u64,
    #[cfg(test)]
    hits: usize,
    #[cfg(test)]
    misses: usize,
}

impl SpanCache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn get(
        &mut self,
        appearance: PaletteFingerprint,
        theme: SyntaxTheme,
        language: &str,
        source: &str,
    ) -> Option<Vec<Span>> {
        let lookup = (appearance, language, source);
        let tick = self.next_tick();
        if let Some(entry) = self.map.get_mut(&lookup as &dyn SpanKeyLookup)
            && entry.theme == theme
        {
            entry.last_used = tick;
            #[cfg(test)]
            {
                self.hits += 1;
            }
            return Some(entry.spans.clone());
        }
        #[cfg(test)]
        {
            self.misses += 1;
        }
        None
    }

    fn insert(
        &mut self,
        appearance: PaletteFingerprint,
        theme: SyntaxTheme,
        language: &str,
        source: &str,
        mut spans: Vec<Span>,
    ) {
        if source.len() > MAX_SYNTAX_ENTRY_SOURCE_BYTES {
            return;
        }
        spans.shrink_to_fit();
        let entry_bytes = language.len()
            + source.len()
            + spans.capacity() * size_of::<Span>()
            + size_of::<SpanCacheKey>()
            + size_of::<SpanCacheEntry>();
        if entry_bytes > MAX_SYNTAX_CACHE_BYTES {
            return;
        }
        let key = SpanCacheKey {
            appearance,
            language: language.into(),
            source: source.into(),
        };
        if let Some(old) = self.map.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        while self.map.len() >= MAX_SYNTAX_CACHE_ENTRIES
            || self.total_bytes.saturating_add(entry_bytes) > MAX_SYNTAX_CACHE_BYTES
        {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        let tick = self.next_tick();
        self.total_bytes += entry_bytes;
        self.map.insert(
            key,
            SpanCacheEntry {
                theme,
                spans,
                bytes: entry_bytes,
                last_used: tick,
            },
        );
    }
}

thread_local! {
    static THEME_CACHE: RefCell<ThemeCache> = RefCell::new(ThemeCache::default());
    static SPAN_CACHE: RefCell<SpanCache> = RefCell::new(SpanCache::default());
}

pub(crate) fn cached_syntax_theme(kit: &rune_kit::Kit, dark: bool) -> SyntaxTheme {
    THEME_CACHE.with_borrow_mut(|cache| cache.get_or_insert(kit, dark))
}

pub(super) fn cached_syntax_spans(dark: bool, language: &str, source: &str) -> Vec<Span> {
    if source.is_empty() || !syntax::known(language) {
        return Vec::new();
    }
    let appearance = palette_fingerprint(dark);
    let theme = cached_syntax_theme(&kit(dark), dark);
    if let Some(spans) =
        SPAN_CACHE.with_borrow_mut(|cache| cache.get(appearance, theme, language, source))
    {
        return spans;
    }
    let spans = theme.spans(
        &syntax::Highlighter::builtin().highlight(Some(language), source),
        0,
    );
    // The browser's first request starts the lazy lexer. Don't cache its fallback.
    #[cfg(target_arch = "wasm32")]
    if syntax::web_ready_generation() == 0 {
        return spans;
    }
    if source.len() <= MAX_SYNTAX_ENTRY_SOURCE_BYTES {
        SPAN_CACHE.with_borrow_mut(|cache| {
            cache.insert(appearance, theme, language, source, spans.clone());
        });
    }
    spans
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SyntaxCacheStats {
    pub(super) hits: usize,
    pub(super) misses: usize,
    pub(super) entries: usize,
    pub(super) total_bytes: usize,
}

#[cfg(test)]
pub(super) fn syntax_cache_stats() -> SyntaxCacheStats {
    SPAN_CACHE.with_borrow(|cache| SyntaxCacheStats {
        hits: cache.hits,
        misses: cache.misses,
        entries: cache.map.len(),
        total_bytes: cache.total_bytes,
    })
}

pub(super) fn trim_for_memory_pressure() {
    THEME_CACHE.with_borrow_mut(|cache| {
        cache.entries.clear();
        cache.entries.shrink_to_fit();
    });
    SPAN_CACHE.with_borrow_mut(|cache| {
        cache.map.clear();
        cache.map.shrink_to_fit();
        cache.total_bytes = 0;
    });
}

#[cfg(test)]
pub(super) fn clear_syntax_cache() {
    THEME_CACHE.with_borrow_mut(|cache| cache.entries.clear());
    SPAN_CACHE.with_borrow_mut(|cache| {
        cache.map.clear();
        cache.total_bytes = 0;
        cache.tick = 0;
        cache.hits = 0;
        cache.misses = 0;
    });
}
