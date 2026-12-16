//! The variants: one row each. Adding one is adding a row.
use crate::prelude::*;

use crate::event::{Event, Moment};
use crate::memory::Memory;
use crate::rng::Rng;
use crate::scene::Scene;
use crate::state::State;
use crate::step::{Script, Step};
use crate::units::Now;

pub(crate) use root::{Family, Login, Prefix, Route};

mod root;
mod rows;

/// How rare a variant is.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Tier {
    /// The default.
    Base,
    /// A frequent alternate.
    Common,
    /// At most one in ten minutes across the tier.
    Uncommon,
    /// At most one a day.
    Rare,
    /// At most one a week.
    Epic,
}

impl Tier {
    /// Every tier.
    pub const ALL: [Self; 5] = [
        Self::Base,
        Self::Common,
        Self::Uncommon,
        Self::Rare,
        Self::Epic,
    ];

    /// A stable name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Common => "common",
            Self::Uncommon => "uncommon",
            Self::Rare => "rare",
            Self::Epic => "epic",
        }
    }

    pub(crate) const fn weight(self) -> u64 {
        match self {
            Self::Base => 100,
            Self::Common => 50,
            Self::Uncommon => 20,
            Self::Rare => 6,
            Self::Epic => 3,
        }
    }

    /// The least time between any two plays of the tier.
    pub(crate) const fn gap(self) -> Duration {
        const DAY: u64 = 24 * 60 * 60;
        match self {
            Self::Base | Self::Common => Duration::ZERO,
            Self::Uncommon => Duration::from_secs(10 * 60),
            Self::Rare => Duration::from_secs(DAY),
            Self::Epic => Duration::from_secs(7 * DAY),
        }
    }
}

/// A variant's stable name.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct VariantId(&'static str);

impl VariantId {
    /// The name.
    pub const fn name(self) -> &'static str {
        self.0
    }

    /// The variant called `name`, if there is one.
    pub fn find(name: &str) -> Option<Self> {
        rows::ROWS.iter().map(|v| v.id).find(|id| id.0 == name)
    }
}

/// What a variant takes over while it plays, least first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Disruption {
    /// Nothing that reads as the app acting.
    Quiet,
    /// Types a command.
    Types,
    /// Prints output, which hides the prompt and cursor.
    Prints,
}

/// What a condition or a script may look at.
pub(crate) struct Ctx<'a> {
    pub(crate) event: Event,
    pub(crate) from: &'a Scene,
    pub(crate) to: &'a Scene,
    pub(crate) state: &'a State,
    pub(crate) memory: &'a Memory,
    /// How root mode was entered in this session; decides the exit word.
    pub(crate) entered: Family,
    pub(crate) now: Now,
}

/// How a row builds its steps.
pub(crate) enum Play {
    Script(fn(&Ctx<'_>) -> Vec<Step>),
    /// Root entry: a method and word; the flourish is drawn per play.
    Root(Route),
}

pub(crate) struct Variant {
    pub(crate) id: VariantId,
    pub(crate) moment: Moment,
    pub(crate) tier: Tier,
    pub(crate) weight: u64,
    pub(crate) cooldown: Duration,
    pub(crate) disruption: Disruption,
    pub(crate) when: fn(&Ctx<'_>) -> bool,
    pub(crate) play: Play,
}

impl Variant {
    pub(crate) fn script(&self, ctx: &Ctx<'_>, rng: &mut Rng) -> Script {
        match &self.play {
            Play::Script(script) => script(ctx).into(),
            Play::Root(route) => route.script(rng),
        }
    }

    pub(crate) fn family(&self) -> Option<Family> {
        match &self.play {
            Play::Script(_) => None,
            Play::Root(route) => Some(route.family()),
        }
    }
}

pub(crate) fn rows() -> &'static [Variant] {
    rows::ROWS
}

pub(crate) fn row(id: VariantId) -> Option<&'static Variant> {
    rows::ROWS.iter().find(|variant| variant.id == id)
}

/// A variant's public description.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VariantInfo {
    /// Name.
    pub id: VariantId,
    /// When it plays.
    pub moment: Moment,
    /// Rarity.
    pub tier: Tier,
}

/// Every variant.
pub fn variants() -> impl Iterator<Item = VariantInfo> {
    rows::ROWS.iter().map(|v| VariantInfo {
        id: v.id,
        moment: v.moment,
        tier: v.tier,
    })
}
