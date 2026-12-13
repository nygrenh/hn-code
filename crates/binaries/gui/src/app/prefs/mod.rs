//! Applying preferences and driving the settings modal.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::settings::{Modal, Settings, SettingsMsg, ThemeMode};

use super::App;

impl App {
    /// Whether the settings modal is open and not closing.
    pub(crate) fn settings_open(&self) -> bool {
        self.layers.settings_ui().is_some_and(|m| !m.closing())
    }

    /// Sanitises and applies `next`, animating colours towards the result.
    pub(crate) fn apply_settings(&mut self, next: Settings) {
        let from = self.pal();
        self.settings = next.sanitized();
        self.settings_version = self.settings_version.saturating_add(1);
        self.dark = self.settings.theme.resolve(self.system_dark);
        if from.dark != self.dark || from.accent != self.pal_target().accent {
            self.start_theme_fade(from);
        }
    }

    /// Flips between explicit light and dark.
    pub(crate) fn toggle_theme(&mut self) {
        let theme = if self.dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.apply_settings(Settings {
            theme,
            ..self.settings
        });
    }

    /// Handles a settings message.
    pub(crate) fn settings_update(&mut self, msg: SettingsMsg) {
        let s = self.settings;
        let reduce = s.reduce_motion;
        match msg {
            SettingsMsg::Toggle if self.settings_open() => self.settings_close(),
            SettingsMsg::Toggle => match self.layers.settings_ui_mut() {
                Some(m) => m.reopen(reduce),
                None => self.layers.set_settings_ui(Some(Modal::opening(reduce))),
            },
            SettingsMsg::Close => self.settings_close(),
            SettingsMsg::Frame => {
                if self.layers.settings_ui().is_some_and(Modal::finished) {
                    self.layers.set_settings_ui(None);
                }
            }
            SettingsMsg::Theme(theme) => self.apply_settings(Settings { theme, ..s }),
            SettingsMsg::Accent(accent) => self.apply_settings(Settings { accent, ..s }),
            SettingsMsg::UiFont(ui_font) => self.apply_settings(Settings { ui_font, ..s }),
            SettingsMsg::CodeFont(code_font) => self.apply_settings(Settings { code_font, ..s }),
            SettingsMsg::Sidebar(sidebar_width) => {
                self.apply_settings(Settings { sidebar_width, ..s });
            }
            SettingsMsg::Reduce(reduce_motion) => {
                self.apply_settings(Settings { reduce_motion, ..s });
            }
            SettingsMsg::Toasts(toasts) => self.apply_settings(Settings { toasts, ..s }),
            SettingsMsg::DesktopNotify(desktop_notify) => {
                self.apply_settings(Settings {
                    desktop_notify,
                    ..s
                });
            }
            SettingsMsg::Reset => {
                let before = self.settings;
                let after = Settings::default();
                self.apply_settings(after);
                if before != self.settings {
                    self.set_undo(crate::app::undo::Undo::settings(
                        before,
                        self.settings,
                        self.settings_version,
                    ));
                }
            }
        }
    }

    fn settings_close(&mut self) {
        let reduce = self.settings.reduce_motion;
        if reduce {
            self.layers.set_settings_ui(None);
        } else if let Some(m) = self.layers.settings_ui_mut() {
            m.close(false);
        }
    }
}
