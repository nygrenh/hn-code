//! User preferences: model, sanitising, and the settings modal.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Extent;

use std::time::Duration;

pub(crate) use modal::{Modal, SettingsMsg};
pub(crate) use view::view;

pub(crate) use crate::theme::{CODE_FONT, UI_FONT};

mod modal;
mod view;

/// Default sidebar width.
pub(crate) const SIDEBAR_W: f32 = Extent::Sidebar.base();
pub(crate) const UI_RANGE: (f32, f32) = (11.0, 17.0);
pub(crate) const CODE_RANGE: (f32, f32) = (10.5, 18.0);
pub(crate) const SIDEBAR_RANGE: (f32, f32) = (200.0, 360.0);

/// Accent colour choice.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Accent {
    #[default]
    Indigo,
    Violet,
    Teal,
    Green,
    Amber,
    Rose,
}

impl Accent {
    pub(crate) const ALL: [Self; 6] = [
        Self::Indigo,
        Self::Violet,
        Self::Teal,
        Self::Green,
        Self::Amber,
        Self::Rose,
    ];

    /// Display and persisted name.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Indigo => "Indigo",
            Self::Violet => "Violet",
            Self::Teal => "Teal",
            Self::Green => "Green",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
        }
    }

    /// Accent and the text colour on top of it, as 0xRRGGBB.
    pub(crate) const fn hex(self, dark: bool) -> (u32, u32) {
        let (d, l) = match self {
            Self::Indigo => (0x8f98ff, 0x4f5bdb),
            Self::Violet => (0xc29bff, 0x8250df),
            Self::Teal => (0x4fd1c5, 0x0f766e),
            Self::Green => (0x6fd98f, 0x1a8045),
            Self::Amber => (0xf0b45a, 0xb45f06),
            Self::Rose => (0xff8fa8, 0xd6336c),
        };
        if dark { (d, 0x101018) } else { (l, 0xffffff) }
    }
}

/// Light, dark, or follow the desktop.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// Display and persisted name.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// Whether this mode is dark, given the desktop's preference.
    pub(crate) const fn resolve(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// When desktop notifications go out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DesktopPolicy {
    Off,
    /// Only while the window is in the background.
    #[default]
    WhenAway,
}

impl DesktopPolicy {
    pub(crate) const ALL: [Self; 2] = [Self::Off, Self::WhenAway];

    /// Display and persisted name.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::WhenAway => "When the window is in the background",
        }
    }
}

/// All user preferences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) ui_font: f32,
    pub(crate) code_font: f32,
    pub(crate) accent: Accent,
    pub(crate) theme: ThemeMode,
    pub(crate) reduce_motion: bool,
    pub(crate) sidebar_width: f32,
    /// When to send desktop notifications.
    pub(crate) desktop: DesktopPolicy,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_font: UI_FONT,
            code_font: CODE_FONT,
            accent: Accent::default(),
            theme: ThemeMode::default(),
            reduce_motion: false,
            sidebar_width: SIDEBAR_W,
            desktop: DesktopPolicy::default(),
        }
    }
}

fn clamp(v: f32, (lo, hi): (f32, f32), default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        default
    }
}

impl Settings {
    /// Pulls hand-edited or corrupt values back into range.
    pub(crate) fn sanitized(mut self) -> Self {
        self.ui_font = clamp(self.ui_font, UI_RANGE, UI_FONT);
        self.code_font = clamp(self.code_font, CODE_RANGE, CODE_FONT);
        self.sidebar_width = clamp(self.sidebar_width, SIDEBAR_RANGE, SIDEBAR_W);
        self
    }
}

/// Animation length; reduced motion makes everything effectively instant.
pub(crate) fn motion(d: Duration, reduce: bool) -> Duration {
    if reduce { Duration::from_millis(1) } else { d }
}

/// Best-effort desktop colour scheme; dark when it can't be told.
///
/// Blocks on `gsettings` when `GTK_THEME` is unset; call it before the event loop starts.
pub(crate) fn system_dark() -> bool {
    if let Ok(t) = std::env::var("GTK_THEME") {
        return !t.to_lowercase().contains("light");
    }
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output();
    match out {
        Ok(o) if o.status.success() => !String::from_utf8_lossy(&o.stdout).contains("default"),
        Ok(_) | Err(_) => true,
    }
}
