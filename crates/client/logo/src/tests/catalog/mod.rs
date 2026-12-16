//! The tables are complete and unambiguous.
use crate::prelude::*;

use std::collections::BTreeSet;

use crate::{Moment, Tier, variants};

#[test]
fn every_variant_has_its_own_name() {
    let names: BTreeSet<_> = variants().map(|v| v.id.name()).collect();
    assert_eq!(names.len(), variants().count());
}

// A new variant of either enum fails to compile here until it is listed.
#[test]
fn all_lists_hold_every_value_once() {
    let moment = |m| match m {
        Moment::Launch => 0,
        Moment::WorkStart => 1,
        Moment::WorkDone => 2,
        Moment::Ask => 3,
        Moment::AskNext => 4,
        Moment::Answer => 5,
        Moment::Fail => 6,
        Moment::Interrupt => 7,
        Moment::RootIn => 8,
        Moment::RootOut => 9,
        Moment::ModeChange => 10,
        Moment::NewSession => 11,
        Moment::Theme => 12,
        Moment::Disconnect => 13,
        Moment::MasterStop => 14,
        Moment::Reconnect => 15,
        Moment::Idle => 16,
    };
    let tier = |t| match t {
        Tier::Base => 0,
        Tier::Common => 1,
        Tier::Uncommon => 2,
        Tier::Rare => 3,
        Tier::Epic => 4,
    };
    let moments: BTreeSet<u8> = Moment::ALL.into_iter().map(moment).collect();
    assert_eq!(moments, (0..17).collect());
    let tiers: BTreeSet<u8> = Tier::ALL.into_iter().map(tier).collect();
    assert_eq!(tiers, (0..5).collect());
}
