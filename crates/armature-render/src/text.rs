use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use glyphon::cosmic_text::skrifa::{self, MetadataProvider};
use glyphon::{fontdb, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight, Wrap};

use crate::geometry::{Point, Size};

/// Which bundled typeface to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontFamily {
    #[default]
    Sans,
    Mono,
    Icons,
}

/// Everything that affects how a string is shaped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in logical pixels.
    pub size: f32,
    pub weight: u16,
    pub family: FontFamily,
    /// Line height as a multiple of `size`.
    pub line_height: f32,
    /// Extra space between letters in logical pixels.
    pub letter_spacing: f32,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self { size: 14.0, weight: 500, family: FontFamily::Sans, line_height: 1.4, letter_spacing: 0.0 }
    }
}

/// The typefaces a renderer draws text with. The system's own fonts are
/// always available as a fallback, for emoji, CJK and so on.
#[derive(Clone, Debug, Default)]
pub struct Fonts {
    /// Font files to load.
    pub data: Vec<std::borrow::Cow<'static, [u8]>>,
    /// Family name for [`FontFamily::Sans`]. Empty uses the system's.
    pub sans: String,
    /// Family name for [`FontFamily::Mono`]. Empty uses the system's.
    pub mono: String,
    /// Family name for [`FontFamily::Icons`]. Empty uses the sans family.
    pub icons: String,
}

impl Fonts {
    /// No fonts of its own: text is drawn with whatever the system has.
    pub fn system() -> Self {
        Self::default()
    }
}

/// A stretch of text in one manner, for [`TextSystem::layout_rich`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span<'a> {
    pub text: &'a str,
    /// A colour of its own, or the one given when it is drawn.
    pub color: Option<crate::Color>,
    pub bold: bool,
    pub italic: bool,
    /// In the fixed-width face.
    pub mono: bool,
}

impl<'a> Span<'a> {
    pub fn plain(text: &'a str) -> Self {
        Self { text, ..Self::default() }
    }
}

/// Shaped text, cheap to clone.
#[derive(Clone)]
pub struct TextLayout {
    pub(crate) buffer: Arc<Buffer>,
    size: Size,
    line_height: f32,
}

impl std::fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextLayout").field("size", &self.size).finish()
    }
}

impl TextLayout {
    /// The bounding size of the laid-out text.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Which byte of the text is at `p`, measured from the layout's own
    /// top left corner: for finding the word, or the link, under the
    /// pointer. Nothing, if that is off the text.
    pub fn index_at(&self, p: Point) -> Option<usize> {
        if p.x < 0.0 || p.y < 0.0 || p.x > self.size.w || p.y > self.size.h {
            return None;
        }
        let cursor = self.buffer.hit(p.x, p.y)?;
        // The lines before it, each with the line end that was taken off it.
        let before: usize = self.buffer.lines.iter().take(cursor.line).map(|l| l.text().len() + 1).sum();
        Some(before + cursor.index)
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    /// The byte index in the source string closest to `p` (relative to the
    /// layout's top-left corner).
    pub fn hit(&self, p: Point) -> usize {
        match self.buffer.hit(p.x, p.y) {
            Some(c) => {
                // Single-paragraph layouts only; add line offsets for multi-line text.
                let mut offset = 0;
                for (i, line) in self.buffer.lines.iter().enumerate() {
                    if i == c.line {
                        return offset + c.index;
                    }
                    offset += line.text().len() + 1;
                }
                offset
            }
            None => 0,
        }
    }

    /// The caret position (top-left, relative to the layout) before byte `index`.
    pub fn caret(&self, index: usize) -> Point {
        let mut last = Point::ZERO;
        for run in self.buffer.layout_runs() {
            for g in run.glyphs {
                if g.start >= index {
                    return Point::new(g.x, run.line_top);
                }
                last = Point::new(g.x + g.w, run.line_top);
            }
            if run.glyphs.is_empty() {
                last = Point::new(0.0, run.line_top);
            }
        }
        last
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    text: String,
    /// Byte length, RGBA and manner of each span; empty for plain text.
    spans: Vec<(usize, [u8; 4], u8)>,
    size: u32,
    weight: u16,
    family: FontFamily,
    line_height: u32,
    spacing: u32,
    max_width: Option<u32>,
}

struct Entry {
    layout: TextLayout,
    last_used: u64,
}

/// Owns the font database and caches shaped text between frames.
pub struct TextSystem {
    pub(crate) fonts: FontSystem,
    names: Fonts,
    /// The weight each family is drawn at, for each weight asked of it.
    weights: HashMap<(FontFamily, bool, u16), u16>,
    cache: HashMap<u64, Vec<(Key, Entry)>>,
    frame: u64,
}

/// Families tried, in turn, for the system's sans-serif face when the
/// system does not name one that is installed.
const SANS: &[&str] = &[
    "Noto Sans", "DejaVu Sans", "Liberation Sans", "Cantarell", "Ubuntu", "Roboto", "Inter", "FreeSans",
    "Segoe UI", "Helvetica Neue", "Helvetica", "Arial",
];
/// The same, for the fixed-width face.
const MONO: &[&str] = &[
    "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono", "Ubuntu Mono", "JetBrains Mono", "FreeMono",
    "Cascadia Mono", "Consolas", "Menlo", "Courier New",
];

/// Whether any face of `family` is loaded.
fn installed(db: &fontdb::Database, family: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(n, _)| n == family))
}

/// The family that fontconfig gives for `generic`, where there is one.
fn fontconfig_match(generic: &str) -> Option<String> {
    if !cfg!(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))) {
        return None;
    }
    let out = std::process::Command::new("fc-match")
        .args(["--format=%{family[0]}", generic])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !name.is_empty()).then_some(name)
}

/// The loaded family an app means by `name`. Font files are not always
/// named as their family: files cut from a variable font can keep the
/// name of its default instance, "Manrope ExtraLight" for each weight
/// of Manrope. A family that no face has is then read as the family of
/// the app's own faces (`own`) that begins with `name`, the shortest if
/// there are several; with none, the name is dropped, and the system's
/// face is used instead, so that text does not fall back font by font.
fn resolve_family(db: &fontdb::Database, own: &[fontdb::ID], name: &str) -> String {
    if name.is_empty() || installed(db, name) {
        return name.to_owned();
    }
    let found = own
        .iter()
        .filter_map(|&id| db.face(id))
        .flat_map(|f| f.families.iter().map(|(n, _)| n))
        .filter(|n| n.strip_prefix(name).is_some_and(|rest| rest.starts_with(' ')))
        .min_by_key(|n| n.len());
    match found {
        Some(n) => n.clone(),
        None => {
            eprintln!("armature: no font of the family {name:?} is loaded; using the system's");
            String::new()
        }
    }
}

/// Makes `generic` name an installed family. The text shaper's own default
/// may be a family that is not on this machine, and then every string
/// falls back font by font, to whichever face has each character: even
/// the colour-emoji face, for spaces and digits.
fn settle_generic(db: &mut fontdb::Database, family: Family<'_>, generic: &str, known: &[&str]) {
    if installed(db, db.family_name(&family)) {
        return;
    }
    let pick = fontconfig_match(generic)
        .filter(|n| installed(db, n))
        .or_else(|| known.iter().find(|n| installed(db, n)).map(|n| (*n).to_owned()));
    if let Some(name) = pick {
        match family {
            Family::Monospace => db.set_monospace_family(name),
            _ => db.set_sans_serif_family(name),
        }
    }
}

/// The weight nearest `want` that `family` has, chosen as CSS chooses
/// it. The shaper uses a family only at a weight one of its faces has
/// (or spans, for a variable face): at any other it passes over the
/// family for fallback fonts, and draws text in whatever has the glyphs.
fn nearest_weight(db: &fontdb::Database, family: &str, want: u16) -> u16 {
    let mut have = Vec::new();
    for face in db.faces().filter(|f| f.families.iter().any(|(n, _)| n == family)) {
        let w = face.weight.0;
        let spans = || {
            db.with_face_data(face.id, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                let axis = font.axes().get_by_tag(skrifa::Tag::new(b"wght"))?;
                Some(f32::from(want) >= axis.min_value() && f32::from(want) <= axis.max_value())
            })
            .flatten()
            .unwrap_or(false)
        };
        if w == want || spans() {
            return want;
        }
        have.push(w);
    }
    let below = || have.iter().copied().filter(|&w| w < want).max();
    let above = || have.iter().copied().filter(|&w| w > want).min();
    let pick = if (400..=500).contains(&want) {
        have.iter().copied().filter(|&w| w > want && w <= 500).min().or_else(below).or_else(above)
    } else if want < 400 {
        below().or_else(above)
    } else {
        above().or_else(below)
    };
    pick.unwrap_or(want)
}

impl TextSystem {
    /// Loads `names.data` plus system fonts for fallback (emoji, CJK, ...).
    pub fn new(mut names: Fonts) -> Self {
        let mut fonts = FontSystem::new();
        let db = fonts.db_mut();
        let mut own = Vec::new();
        for data in std::mem::take(&mut names.data) {
            own.extend(db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(data.into_owned()))));
        }
        for name in [&mut names.sans, &mut names.mono, &mut names.icons] {
            *name = resolve_family(db, &own, name);
        }
        if !names.sans.is_empty() {
            db.set_sans_serif_family(names.sans.clone());
        }
        if !names.mono.is_empty() {
            db.set_monospace_family(names.mono.clone());
        }
        if names.sans.is_empty() {
            settle_generic(db, Family::SansSerif, "sans-serif", SANS);
        }
        if names.mono.is_empty() {
            settle_generic(db, Family::Monospace, "monospace", MONO);
        }
        Self { fonts, names, weights: HashMap::new(), cache: HashMap::new(), frame: 0 }
    }

    /// The weight to ask the shaper for, so that `family` is drawn in
    /// its own face: see [`nearest_weight`].
    fn weight(&mut self, family: FontFamily, mono: bool, want: u16) -> Weight {
        let names = &self.names;
        let db = self.fonts.db();
        let w = *self.weights.entry((family, mono, want)).or_insert_with(|| {
            let generic = match family {
                _ if mono => Family::Monospace,
                FontFamily::Sans => Family::SansSerif,
                FontFamily::Mono => Family::Monospace,
                FontFamily::Icons if names.icons.is_empty() => Family::SansSerif,
                FontFamily::Icons => Family::Name(&names.icons),
            };
            nearest_weight(db, db.family_name(&generic), want)
        });
        Weight(w)
    }

    /// Reads the typefaces in, which is otherwise done the first time each
    /// is drawn with, and so in a window's first frame: for a window to do
    /// while it waits on the graphics device.
    pub fn warm(&mut self) {
        let sample = "The quick brown fox jumps over the lazy dog 0123456789 .,:;!?()[]+−×÷=%√π…";
        for family in [FontFamily::Sans, FontFamily::Mono] {
            for weight in [400, 500, 600, 700] {
                self.layout(sample, &TextStyle { weight, family, ..Default::default() }, None);
            }
        }
        if !self.names.icons.is_empty() {
            self.layout("\u{e000}", &TextStyle { family: FontFamily::Icons, ..Default::default() }, None);
        }
    }

    /// One with no fonts at all, which loads nothing: a stand-in until
    /// the real one is ready. See [`crate::Renderer::without_text`].
    pub fn empty() -> Self {
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), glyphon::fontdb::Database::new());
        Self { fonts, names: Fonts::default(), weights: HashMap::new(), cache: HashMap::new(), frame: 0 }
    }

    /// Shapes `text`, wrapping at `max_width` when given.
    pub fn layout(&mut self, text: &str, style: &TextStyle, max_width: Option<f32>) -> TextLayout {
        self.layout_inner(text, &[], style, max_width)
    }

    /// Shapes coloured spans as one run of text, for syntax highlighting.
    /// Spans with no colour of their own use the colour passed when drawing.
    pub fn layout_spans(&mut self, spans: &[(&str, Option<crate::Color>)], style: &TextStyle, max_width: Option<f32>) -> TextLayout {
        let text: String = spans.iter().map(|(t, _)| *t).collect();
        let colors: Vec<(usize, [u8; 4], u8)> = spans.iter().map(|(t, c)| (t.len(), c.map_or([0; 4], |c| c.to_rgba8()), 0)).collect();
        self.layout_inner(&text, &colors, style, max_width)
    }

    /// Shapes spans that differ in more than colour as one run of text
    /// that wraps as one: words in bold or italic, or in the fixed-width
    /// face, within a sentence. For prose with emphasis in it.
    pub fn layout_rich(&mut self, spans: &[Span<'_>], style: &TextStyle, max_width: Option<f32>) -> TextLayout {
        let text: String = spans.iter().map(|s| s.text).collect();
        let manner: Vec<(usize, [u8; 4], u8)> = spans.iter().map(|s| (s.text.len(), s.color.map_or([0; 4], |c| c.to_rgba8()), u8::from(s.bold) | u8::from(s.italic) << 1 | u8::from(s.mono) << 2)).collect();
        self.layout_inner(&text, &manner, style, max_width)
    }

    fn layout_inner(&mut self, text: &str, spans: &[(usize, [u8; 4], u8)], style: &TextStyle, max_width: Option<f32>) -> TextLayout {
        let key = Key {
            text: text.to_owned(),
            spans: spans.to_vec(),
            size: style.size.to_bits(),
            weight: style.weight,
            family: style.family,
            line_height: style.line_height.to_bits(),
            spacing: style.letter_spacing.to_bits(),
            max_width: max_width.filter(|w| w.is_finite()).map(|w| w.to_bits()),
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        let hash = h.finish();
        let frame = self.frame;
        if let Some(bucket) = self.cache.get_mut(&hash)
            && let Some((_, e)) = bucket.iter_mut().find(|(k, _)| *k == key) {
                e.last_used = frame;
                return e.layout.clone();
            }

        let line_height = (style.size * style.line_height).round();
        // Every weight a span may ask for: plain, bold, fixed-width, both.
        let bold = style.weight.max(400) + 300;
        let weights = [
            self.weight(style.family, false, style.weight),
            self.weight(style.family, false, bold),
            self.weight(style.family, true, style.weight),
            self.weight(style.family, true, bold),
        ];
        let weight = weights[0];
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(style.size, line_height));
        let family = match style.family {
            FontFamily::Sans => Family::SansSerif,
            FontFamily::Mono => Family::Monospace,
            FontFamily::Icons if self.names.icons.is_empty() => Family::SansSerif,
            FontFamily::Icons => Family::Name(&self.names.icons),
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(weight)
            .letter_spacing(style.letter_spacing / style.size.max(1.0));
        let width = max_width.filter(|w| w.is_finite());
        buffer.set_wrap(if width.is_some() { Wrap::WordOrGlyph } else { Wrap::None });
        buffer.set_size(width, None);
        if spans.is_empty() {
            buffer.set_text(text, &attrs, Shaping::Advanced, None);
        } else {
            let mut at = 0;
            let rich = spans.iter().map(|(len, rgba, manner)| {
                let t = &text[at..at + len];
                at += len;
                let mut a = if rgba[3] == 0 { attrs.clone() } else { attrs.clone().color(glyphon::Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3])) };
                a = a.weight(weights[usize::from(manner & 1 != 0) | usize::from(manner & 4 != 0) << 1]);
                if manner & 2 != 0 {
                    a = a.style(glyphon::Style::Italic);
                }
                if manner & 4 != 0 {
                    a = a.family(Family::Monospace);
                }
                (t, a)
            });
            buffer.set_rich_text(rich, &attrs, Shaping::Advanced, None);
        }
        buffer.shape_until_scroll(&mut self.fonts, false);

        let mut w: f32 = 0.0;
        let mut lines = 0;
        for run in buffer.layout_runs() {
            // Trailing letter spacing is not part of the visible width.
            w = w.max(run.line_w - if run.glyphs.is_empty() { 0.0 } else { style.letter_spacing });
            lines += 1;
        }
        let lines = lines.max(1);
        let layout = TextLayout {
            buffer: Arc::new(buffer),
            size: Size::new(w.ceil().max(0.0), line_height * lines as f32),
            line_height,
        };
        self.cache.entry(hash).or_default().push((key, Entry { layout: layout.clone(), last_used: frame }));
        layout
    }

    /// Drops cached layouts that went unused for a while.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.cache.retain(|_, bucket| {
            bucket.retain(|(_, e)| frame - e.last_used < 120);
            !bucket.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The family of the face each glyph of `text` is drawn with.
    fn faces(text: &mut TextSystem, s: &str, style: &TextStyle) -> Vec<String> {
        let layout = text.layout(s, style, None);
        let db = text.fonts.db();
        let mut seen: Vec<String> = Vec::new();
        for run in layout.buffer.layout_runs() {
            for g in run.glyphs {
                let name = db.face(g.font_id).map_or_else(String::new, |f| f.families[0].0.clone());
                if !seen.contains(&name) {
                    seen.push(name);
                }
            }
        }
        seen
    }

    const SAMPLE: &str = "North wall Step 1 0:58 #*";

    #[test]
    fn a_weight_the_family_lacks_is_drawn_in_its_nearest() {
        let text = TextSystem::new(Fonts::system());
        let db = text.fonts.db();
        assert_eq!(nearest_weight(db, "no such family", 450), 450);
        let Some(family) = SANS.iter().find(|n| installed(db, n)) else { return };
        for want in [100, 400, 450, 500, 600, 800, 900] {
            let got = nearest_weight(db, family, want);
            let has = db.faces().any(|f| f.families.iter().any(|(n, _)| n == family) && f.weight.0 == got);
            assert!(has || got == want, "{family} {want} -> {got}");
        }
    }

    /// Text in the system's face comes from one face at every weight:
    /// not word by word from whatever has each character, and never the
    /// colour-emoji face for spaces and digits.
    #[test]
    fn system_text_stays_in_one_face() {
        let mut text = TextSystem::new(Fonts::system());
        if text.fonts.db().is_empty() {
            return;
        }
        for weight in [300, 400, 500, 600, 700, 800] {
            for family in [FontFamily::Sans, FontFamily::Mono] {
                let style = TextStyle { weight, family, ..TextStyle::default() };
                let got = faces(&mut text, SAMPLE, &style);
                assert_eq!(got.len(), 1, "{family:?} at {weight}: {got:?}");
                assert!(!got[0].contains("Emoji"), "{family:?} at {weight}: {got:?}");
            }
        }
    }

    /// A family the app brings, at weights it has no face for.
    #[test]
    fn a_bundled_family_stays_in_its_face() {
        let Ok(data) = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf") else { return };
        let fonts = Fonts { data: vec![data.into()], sans: "DejaVu Sans".into(), ..Fonts::default() };
        let mut text = TextSystem::new(fonts);
        for weight in [400, 500, 600] {
            let style = TextStyle { weight, ..TextStyle::default() };
            assert_eq!(faces(&mut text, SAMPLE, &style), ["DejaVu Sans"], "at {weight}");
        }
        let spans = [Span::plain("Step "), Span { text: "1", bold: true, ..Span::default() }, Span { text: " 0:58", mono: true, ..Span::default() }];
        let layout = text.layout_rich(&spans, &TextStyle::default(), None);
        let db = text.fonts.db();
        for g in layout.buffer.layout_runs().flat_map(|r| r.glyphs.iter()) {
            assert!(!db.face(g.font_id).unwrap().post_script_name.contains("Emoji"));
        }
    }

    /// Files cut from a variable font can carry its default instance's
    /// name, so the family the app names is found by the start of it.
    #[test]
    fn a_family_is_found_by_the_start_of_its_name() {
        let Ok(data) = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf") else { return };
        let fonts = Fonts { data: vec![data.into()], sans: "DejaVu".into(), ..Fonts::default() };
        let mut text = TextSystem::new(fonts);
        assert_eq!(text.names.sans, "DejaVu Sans");
        assert_eq!(faces(&mut text, SAMPLE, &TextStyle::default()), ["DejaVu Sans"]);
        // Nothing of it at all: the system's face, not a face per character.
        let mut text = TextSystem::new(Fonts { sans: "No Such Family".into(), ..Fonts::default() });
        if !text.fonts.db().is_empty() {
            let got = faces(&mut text, SAMPLE, &TextStyle::default());
            assert_eq!(got.len(), 1, "{got:?}");
        }
    }
}
