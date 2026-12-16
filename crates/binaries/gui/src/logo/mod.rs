//! Hosts the prompt logo: feeds its director from the app model and stores its memory.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use client_logo::{
    Cells, Cue, Day, Director, Memory, Motion, Now, Seed, Stamp, State, Tick, Viewing, Visibility,
};
use iced::{Element, Task};

use crate::app::{App, Layer, Message};
use crate::theme::{Control, Spacing, Type};
use crate::ui::{Ctx, SizeClass};

pub(crate) use memory::MemoryFile;
pub(crate) use watch::Watch;

mod memory;
mod watch;

#[derive(Clone, Debug)]
pub(crate) enum LogoMsg {
    /// Something is due.
    Wake,
    Saved(Result<(), Arc<Error>>),
    /// The gallery's controls.
    Lab(crate::gallery::LabMsg),
}

/// The director and everything the app keeps for it.
#[derive(Debug)]
pub(crate) struct LogoHost {
    director: Director,
    epoch: Instant,
    pub(crate) watch: Watch,
    file: MemoryFile,
}

/// A seed for a first run; only variety depends on it.
pub(crate) fn seed() -> Seed {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    Seed(u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or_default())
}

impl LogoHost {
    /// A logo that has just launched and remembers nothing on disk.
    pub(crate) fn new() -> Self {
        let memory = Memory {
            seed: seed(),
            ..Memory::default()
        };
        Self::with(memory, None)
    }

    /// A logo that remembers in `path`.
    pub(crate) fn stored(memory: Memory, path: PathBuf) -> Self {
        Self::with(memory, Some(path))
    }

    fn with(memory: Memory, path: Option<PathBuf>) -> Self {
        let file = MemoryFile::new(path, memory.clone());
        Self {
            director: Director::new(State::default(), memory, Viewing::default(), Now::default()),
            epoch: Instant::now(),
            watch: Watch::launched(),
            file,
        }
    }

    pub(crate) const fn director(&self) -> &Director {
        &self.director
    }

    /// Reads every clock once; `offset` places the local day.
    fn now(&self, offset: time::UtcOffset) -> Now {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let local = i64::try_from(secs)
            .unwrap_or(i64::MAX)
            .saturating_add(i64::from(offset.whole_seconds()));
        Now {
            tick: Tick::new(self.epoch.elapsed()),
            stamp: Stamp::new(secs),
            day: Day::new(local.div_euclid(24 * 60 * 60)),
        }
    }
}

impl App {
    /// Whether the sidebar, and with it the full logo, is on screen.
    fn sidebar_shown(&self) -> bool {
        if self.view_ctx().size == SizeClass::Compact {
            self.layers
                .iter()
                .any(|layer| matches!(layer, Layer::Sidebar))
        } else {
            self.sidebar
        }
    }

    fn logo_viewing(&self) -> Viewing {
        let cells = if self.sidebar_shown() {
            let l = self.view_ctx();
            let free = self.settings.sidebar_width
                - 2.0 * l.space(Spacing::Md)
                - l.space(Spacing::Md)
                - l.control(Control::Md);
            crate::ui::logo_cells(free, l.text_size(Type::Body))
        } else {
            Cells::COLLAPSED
        };
        let seen = self.notify.focused() && self.gallery.is_none() && !self.setup_needed();
        Viewing {
            cells,
            motion: if self.settings.reduce_motion {
                Motion::Reduced
            } else {
                Motion::Full
            },
            visibility: if seen {
                Visibility::Seen
            } else {
                Visibility::Unseen
            },
        }
    }

    /// Brings the logo up to date with the model; call after every change.
    pub(crate) fn logo_sync(&mut self) -> Task<Message> {
        let viewing = self.logo_viewing();
        let mut watch = std::mem::take(&mut self.logo.watch);
        let (state, cues) = watch.observe(self);
        self.logo.watch = watch;
        let now = self.logo.now(self.clock.offset);
        self.logo.director.view(viewing, now);
        self.logo.director.observe(state, &cues, now);
        self.logo.file.save(self.logo.director.memory())
    }

    pub(crate) fn logo_update(&mut self, message: LogoMsg) -> Task<Message> {
        match message {
            LogoMsg::Wake => {
                let now = self.logo.now(self.clock.offset);
                self.logo.director.wake(now);
            }
            LogoMsg::Saved(result) => self.logo.file.saved(result),
            LogoMsg::Lab(message) => {
                if let Some(gallery) = &mut self.gallery {
                    gallery.logo.update(message);
                }
            }
        }
        Task::none()
    }

    /// Input postpones the logo's random effects.
    pub(crate) fn logo_touch(&mut self) {
        let now = self.logo.now(self.clock.offset);
        self.logo.director.touch(now);
    }

    /// The logo as the director wants it; `cells` pins the width.
    pub(crate) fn logo_view<'a>(&'a self, l: Ctx, cells: Option<Cells>) -> Element<'a, Message> {
        let logo = crate::ui::Logo::new(l, self.logo.director.show(), self.logo.epoch)
            .on_wake(Message::Logo(LogoMsg::Wake));
        match cells {
            Some(cells) => logo.cells(cells).into(),
            None => logo.into(),
        }
    }
}
