//! Inline stroke icons (Lucide-style, 24px grid), tinted at draw time.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::widget::{Svg, svg};
use iced::{Color, Length};

macro_rules! ic {
    ($body:expr) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
    };
}

/// An icon of the set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Icon {
    Sidebar,
    Plus,
    Search,
    Folder,
    ChevronRight,
    ChevronLeft,
    Message,
    Terminal,
    FileCode,
    ArrowUp,
    Paperclip,
    Sun,
    Moon,
    Sliders,
    Columns,
    X,
    Sparkles,
    Maximize,
    Eye,
    ArrowDown,
    Refresh,
    Minus,
    Square,
    Alert,
    Layout,
    Trash,
    Diff,
    Crosshair,
    Move,
    Save,
    Server,
    Cpu,
    Monitor,
    MessagePlus,
    MessageOff,
    Tune,
    List,
    Check,
    ChevronDown,
    Info,
    CircleX,
    Shield,
    Bulb,
    Pencil,
    File,
    Bell,
    Copy,
    Fold,
}

impl Icon {
    /// The SVG document.
    const fn src(self) -> &'static str {
        match self {
            Self::Copy => ic!(
                r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
            ),
            Self::Fold => ic!(
                r#"<path d="M12 22v-6m0-8V2M4 12H2m8 0H8m8 0h-2m8 0h-2m-5 7-3-3-3 3m6-14-3 3-3-3"/>"#
            ),
            Self::Check => ic!(r#"<path d="M20 6 9 17l-5-5"/>"#),
            Self::ChevronDown => ic!(r#"<path d="m6 9 6 6 6-6"/>"#),
            Self::Info => ic!(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4m0-4h.01"/>"#),
            Self::CircleX => {
                ic!(r#"<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6m0-6 6 6"/>"#)
            }
            Self::Shield => ic!(r#"<path d="M20 13c0 5-3.5 7.5-8 9-4.5-1.5-8-4-8-9V6l8-3 8 3z"/>"#),
            Self::Bulb => ic!(
                r#"<path d="M15 14c.2-1 .7-1.7 1.5-2.5A5 5 0 0 0 18 8 6 6 0 0 0 6 8c0 1.3.5 2.6 1.5 3.5.8.8 1.3 1.5 1.5 2.5M9 18h6m-5 4h4"/>"#
            ),
            Self::Pencil => ic!(
                r#"<path d="M17 3a2.8 2.8 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5z"/><path d="m15 5 4 4"/>"#
            ),
            Self::File => ic!(
                r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>"#
            ),
            Self::Bell => ic!(
                r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#
            ),
            Self::Crosshair => {
                ic!(r#"<circle cx="12" cy="12" r="7"/><path d="M12 2v5m0 10v5M2 12h5m10 0h5"/>"#)
            }
            Self::Move => ic!(
                r#"<path d="M12 3v18M3 12h18m-12-6 3-3 3 3m-6 12 3 3 3-3M6 9l-3 3 3 3m12-6 3 3-3 3"/>"#
            ),
            Self::Save => ic!(r#"<path d="M4 3h13l4 4v14H3V3zm3 0v6h10V3M7 21v-7h10v7"/>"#),
            Self::Server => ic!(
                r#"<rect x="3" y="3" width="18" height="8" rx="2"/><rect x="3" y="13" width="18" height="8" rx="2"/><path d="M7 7h.01M7 17h.01"/>"#
            ),
            Self::Cpu => ic!(
                r#"<rect x="6" y="6" width="12" height="12" rx="2"/><rect x="9" y="9" width="6" height="6" rx="1"/><path d="M9 3v3m6-3v3M9 18v3m6-3v3M3 9h3m-3 6h3m12-6h3m-3 6h3"/>"#
            ),
            Self::Monitor => ic!(
                r#"<rect x="3" y="3" width="18" height="14" rx="2"/><path d="M12 17v4m-4 0h8"/>"#
            ),
            Self::MessagePlus => ic!(
                r#"<path d="M20 14a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2zM8 9h7m-3.5-3.5v7"/>"#
            ),
            Self::MessageOff => ic!(
                r#"<path d="M20 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2zM8 10h7"/>"#
            ),
            Self::Tune => {
                ic!(r#"<path d="M5 3v8m0 4v6M12 3v2m0 4v12m7-18v12m0 4v2M3 11h4m3-6h4m3 10h4"/>"#)
            }
            Self::List => ic!(r#"<path d="M9 6h12M9 12h12M9 18h12M4 6h.01M4 12h.01M4 18h.01"/>"#),
            Self::Sidebar => {
                ic!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>"#)
            }
            Self::Plus => ic!(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
            Self::Search => ic!(r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#),
            Self::Folder => ic!(
                r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
            ),
            Self::ChevronLeft => ic!(r#"<path d="m15 18-6-6 6-6"/>"#),
            Self::ChevronRight => ic!(r#"<path d="m9 18 6-6-6-6"/>"#),
            Self::Message => {
                ic!(r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#)
            }
            Self::Terminal => {
                ic!(r#"<polyline points="4 17 10 11 4 5"/><line x1="12" x2="20" y1="19" y2="19"/>"#)
            }
            Self::FileCode => ic!(
                r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/><path d="m10 13-2 2 2 2"/><path d="m14 17 2-2-2-2"/>"#
            ),
            Self::ArrowUp => ic!(r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#),
            Self::Paperclip => ic!(
                r#"<path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/>"#
            ),
            Self::Sun => ic!(
                r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#
            ),
            Self::Moon => ic!(r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>"#),
            Self::Sliders => ic!(
                r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#
            ),
            Self::Columns => {
                ic!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/>"#)
            }
            Self::X => ic!(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
            Self::Sparkles => ic!(
                r#"<path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z"/>"#
            ),
            Self::Maximize => ic!(
                r#"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"#
            ),
            Self::Eye => ic!(
                r#"<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>"#
            ),
            Self::ArrowDown => ic!(r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#),
            Self::Minus => ic!(r#"<path d="M5 12h14"/>"#),
            Self::Square => ic!(r#"<rect width="14" height="14" x="5" y="5" rx="1.5"/>"#),
            Self::Alert => ic!(
                r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#
            ),
            Self::Layout => ic!(
                r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#
            ),
            Self::Trash => ic!(
                r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#
            ),
            Self::Diff => ic!(r#"<path d="M12 3v14"/><path d="M5 10h14"/><path d="M5 21h14"/>"#),
            Self::Refresh => ic!(
                r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#
            ),
        }
    }
}

/// A reusable handle for custom widgets.
pub(crate) fn handle(i: Icon) -> svg::Handle {
    svg::Handle::from_memory(i.src().as_bytes())
}

/// The icon at `size`, tinted `color`.
pub(crate) fn icon<'a>(i: Icon, size: f32, color: Color) -> Svg<'a> {
    svg(handle(i))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_, _| svg::Style { color: Some(color) })
}
