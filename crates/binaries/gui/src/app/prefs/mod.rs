//! Applying preferences and driving the settings modal.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use crate::settings::{Modal, Settings, SettingsMsg};

use super::App;

impl App {
    /// Whether the settings modal is open and not closing.
    pub(crate) fn settings_open(&self) -> bool {
        self.layers.settings_ui().is_some_and(|m| !m.closing())
    }

    /// Applies preferences, fading the colours towards the result.
    pub(crate) fn apply_settings(&mut self, next: Settings) {
        self.appearance.apply(next, Instant::now());
    }

    /// Handles a settings message.
    pub(crate) fn settings_update(&mut self, msg: SettingsMsg) {
        let s = self.appearance.settings();
        let reduce = self.appearance.reduce_motion();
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
                if let Some(undo) = self.appearance.reset(Instant::now()) {
                    self.set_undo(undo);
                }
            }
        }
    }

    fn settings_close(&mut self) {
        let reduce = self.appearance.reduce_motion();
        if reduce {
            self.layers.set_settings_ui(None);
        } else if let Some(m) = self.layers.settings_ui_mut() {
            m.close(false);
        }
    }
}
