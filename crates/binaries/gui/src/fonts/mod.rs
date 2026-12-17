//! Every font the app draws with. iced's font database is replaced with a small fixed one, so a
//! lookup never scans the machine's fonts, and painted text is shaped once.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Once, PoisonError};

use iced::advanced::graphics::text::{cosmic_text, font_system};
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::alignment::Vertical;
use iced::font::{Style, Weight};
use iced::{Color, Font, Pixels, Point, Rectangle, Size};

use cosmic_text::fontdb;

pub(crate) use missing::{Coverage, note_painted};

mod missing;

/// The interface family; [`Font::DEFAULT`] resolves to it.
pub(crate) const UI_FAMILY: &str = "Open Sans";
/// The code family.
pub(crate) const CODE_FAMILY: &str = "Noto Sans Mono";

pub(crate) const MONO: Font = Font::with_name(CODE_FAMILY);
pub(crate) const MONO_BOLD: Font = Font {
    weight: Weight::Bold,
    ..MONO
};
pub(crate) const SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};
/// Open Sans ships no medium face here, and a missing weight would pick another family.
pub(crate) const MEDIUM: Font = SEMIBOLD;
pub(crate) const ITALIC: Font = Font {
    style: Style::Italic,
    ..Font::DEFAULT
};

/// `base` with inline emphasis, limited to the faces that are bundled.
pub(crate) fn emphasis(base: Font, bold: bool, italic: bool) -> Font {
    Font {
        weight: if bold { Weight::Semibold } else { base.weight },
        style: if italic && base.family != MONO.family {
            Style::Italic
        } else {
            base.style
        },
        ..base
    }
}

const BUNDLED: [&[u8]; 7] = [
    include_bytes!("../../assets/fonts/OpenSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/OpenSans-Italic.ttf"),
    include_bytes!("../../assets/fonts/OpenSans-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/OpenSans-SemiBoldItalic.ttf"),
    include_bytes!("../../assets/fonts/NotoSansMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansMono-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/NotoSansMono-Bold.ttf"),
];

/// System families kept for glyphs the bundled faces lack, besides every `Noto Sans <script>`.
const SYSTEM: [&str; 14] = [
    "Noto Sans",
    "Noto Color Emoji",
    "DejaVu Sans",
    "DejaVu Sans Mono",
    "FreeSans",
    "FreeMono",
    "Symbols Nerd Font Mono",
    "Segoe UI Emoji",
    "Segoe UI Symbol",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Apple Color Emoji",
    "PingFang SC",
];

/// Replaces iced's font database. Call before any text is shaped.
pub(crate) fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut system = font_system()
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let raw = system.raw();
        let db = curated(raw.db());
        let locale = raw.locale().to_owned();
        *raw = cosmic_text::FontSystem::new_with_locale_and_db(locale, db);
    });
}

fn fallback_family(name: &str) -> bool {
    name != CODE_FAMILY && (SYSTEM.contains(&name) || name.starts_with("Noto Sans "))
}

/// The bundled faces, iced's own embedded ones, and the fallback families `system` has.
pub(crate) fn curated(system: &fontdb::Database) -> fontdb::Database {
    let mut db = fontdb::Database::new();
    for bytes in BUNDLED {
        db.load_font_data(bytes.to_vec());
    }
    let mut families = HashSet::new();
    let mut files = HashSet::new();
    for face in system.faces() {
        let regular = face.weight == fontdb::Weight::NORMAL
            && face.style == fontdb::Style::Normal
            && face.stretch == fontdb::Stretch::Normal;
        let path = match &face.source {
            fontdb::Source::Binary(_) => {
                db.load_font_source(face.source.clone());
                continue;
            }
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path,
        };
        let Some((family, _)) = face.families.first() else {
            continue;
        };
        // A collection loads all its faces at once.
        if regular
            && fallback_family(family)
            && families.insert(family.clone())
            && files.insert(path.clone())
        {
            db.load_font_source(fontdb::Source::File(path.clone()));
        }
    }
    db.set_sans_serif_family(UI_FAMILY);
    db.set_serif_family(UI_FAMILY);
    db.set_monospace_family(CODE_FAMILY);
    db
}

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// `content` shaped on one unbounded line.
pub(crate) fn single_line(content: &str, font: Font, pixels: f32, line: f32) -> Paragraph {
    Paragraph::with_text(text::Text {
        content,
        bounds: Size::INFINITE,
        font,
        size: Pixels(pixels),
        line_height: text::LineHeight::Relative(line),
        // An explicit alignment leaves right-to-left glyphs at infinity in iced 0.14.
        align_x: text::Alignment::Default,
        align_y: Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

thread_local! {
    static ELLIPSES: RefCell<HashMap<(Font, u32, u32), Paragraph>> = RefCell::default();
}

/// The `…` of one text style, shaped once.
pub(crate) fn ellipsis(font: Font, pixels: f32, line: f32) -> Paragraph {
    ELLIPSES.with_borrow_mut(|kept| {
        kept.entry((font, pixels.to_bits(), line.to_bits()))
            .or_insert_with(|| single_line("…", font, pixels, line))
            .clone()
    })
}

/// Paragraphs of painted strings, kept in widget state so a frame reshapes nothing.
#[derive(Default)]
pub(crate) struct Paragraphs(RefCell<HashMap<(String, u32, Font), Paragraph>>);

impl std::fmt::Debug for Paragraphs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Paragraphs")
            .field("len", &self.0.borrow().len())
            .finish()
    }
}

impl Paragraphs {
    const LIMIT: usize = 128;

    /// Drops everything once full. Only between frames: the renderer holds weak references.
    pub(crate) fn trim(&self) {
        let mut kept = self.0.borrow_mut();
        if kept.len() >= Self::LIMIT {
            kept.clear();
        }
    }

    fn with<T>(&self, text: &text::Text<&str, Font>, use_it: impl FnOnce(&Paragraph) -> T) -> T {
        let key = (text.content.to_owned(), text.size.0.to_bits(), text.font);
        let mut kept = self.0.borrow_mut();
        use_it(kept.entry(key).or_insert_with(|| {
            let paragraph = Paragraph::with_text(*text);
            note_painted(&paragraph, text.font);
            paragraph
        }))
    }

    /// The width of `text` on one line.
    pub(crate) fn width(&self, text: &text::Text<&str, Font>) -> f32 {
        self.with(text, Paragraph::min_width)
    }

    /// Draws `text` anchored at `position` by its alignment, as `fill_text` would.
    pub(crate) fn fill(
        &self,
        renderer: &mut iced::Renderer,
        text: &text::Text<&str, Font>,
        position: Point,
        color: Color,
        clip: Rectangle,
    ) {
        self.with(text, |paragraph| {
            let size = paragraph.min_bounds();
            let x = match text.align_x {
                text::Alignment::Center => position.x - size.width / 2.0,
                text::Alignment::Right => position.x - size.width,
                text::Alignment::Default | text::Alignment::Left | text::Alignment::Justified => {
                    position.x
                }
            };
            let y = match text.align_y {
                Vertical::Top => position.y,
                Vertical::Center => position.y - size.height / 2.0,
                Vertical::Bottom => position.y - size.height,
            };
            renderer.fill_paragraph(paragraph, Point::new(x, y), color, clip);
        });
    }
}
