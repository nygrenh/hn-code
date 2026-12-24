//! What each kind of sighting leaves known, and what a stored list brings back.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::*;

fn path(name: impl std::fmt::Display) -> WorkspacePath {
    WorkspacePath::new(name.to_string()).expect("path")
}

fn of(text: &str) -> BlobDigest {
    BlobDigest::of(text.as_bytes())
}

/// The ledger the next script of the branch gets.
fn stored(seen: &SeenFiles, lost: bool) -> SeenFiles {
    let bytes = seen.unsaved().expect("fits").expect("changed").encode();
    let record = event_records::SeenFiles::decode(&bytes.expect("encoded")).expect("decoded");
    let seen = SeenFiles::restore(Some(&record), lost).expect("restored");
    assert!(seen.unsaved().expect("fits").is_none(), "nothing new");
    seen
}

#[test]
fn only_a_whole_read_makes_up_for_a_change() {
    let (a, one, two, three) = (path("a"), of("one"), of("two"), of("three"));
    let edit = |from, to| Sighting::Edit { from, to };
    let (whole, part) = (Sighting::Whole, |version| Sighting::Part(Some(version)));
    for (sightings, present, want) in [
        (vec![], one, Standing::Unseen),
        (vec![whole(one)], one, Standing::Current),
        (vec![whole(one)], two, Standing::Changed),
        (vec![part(one)], one, Standing::Current),
        (vec![part(one)], two, Standing::Changed),
        (vec![part(one), part(two)], two, Standing::Changed),
        (vec![whole(one), part(two)], two, Standing::Changed),
        (
            vec![whole(one), part(two), whole(two)],
            two,
            Standing::Current,
        ),
        (vec![Sighting::Part(None)], one, Standing::Unknown),
        (
            vec![whole(one), Sighting::Part(None)],
            two,
            Standing::Changed,
        ),
        (vec![whole(one), edit(one, two)], two, Standing::Current),
        (vec![whole(one), edit(two, three)], three, Standing::Changed),
        (vec![edit(one, two)], two, Standing::Current),
        (vec![edit(one, two)], three, Standing::Changed),
    ] {
        let seen = SeenFiles::default();
        for sighting in &sightings {
            seen.record(&a, *sighting);
        }
        assert_eq!(seen.compare(&a, &present), want, "{sightings:?}");
        if !sightings.is_empty() {
            assert_eq!(stored(&seen, false).compare(&a, &present), want);
        }
    }
}

#[test]
fn after_a_loss_a_file_that_is_not_listed_needs_a_whole_read() {
    let seen = SeenFiles::default();
    seen.record(&path("dir/a"), Sighting::Whole(of("one")));
    let seen = stored(&seen, true);
    assert_eq!(seen.compare(&path("dir/a"), &of("one")), Standing::Current);
    let b = path("b");
    for sighting in [
        Sighting::Part(Some(of("two"))),
        Sighting::Edit {
            from: of("one"),
            to: of("two"),
        },
    ] {
        seen.record(&b, sighting);
        assert_eq!(seen.compare(&b, &of("two")), Standing::Unknown);
    }
    seen.record(&b, Sighting::Whole(of("two")));
    assert_eq!(seen.compare(&b, &of("two")), Standing::Current);
    let next = stored(&seen, false);
    assert_eq!(next.compare(&path("c"), &of("one")), Standing::Unknown);
}

#[test]
fn seeing_the_same_versions_again_stores_nothing() {
    let first = SeenFiles::default();
    assert!(first.unsaved().expect("fits").is_none());
    first.record(&path("a"), Sighting::Whole(of("one")));
    let seen = stored(&first, false);
    seen.record(&path("a"), Sighting::Whole(of("one")));
    seen.record(&path("a"), Sighting::Part(Some(of("two"))));
    assert!(seen.unsaved().expect("fits").is_none());
}

#[test]
fn the_file_recorded_longest_ago_is_forgotten_first_and_then_not_trusted() {
    let version = of("one");
    let seen = SeenFiles::default();
    for index in 0..MAX_FILES {
        seen.record(&path(index), Sighting::Whole(version));
    }
    assert_eq!(seen.compare(&path("new"), &version), Standing::Unseen);
    seen.record(&path(0), Sighting::Whole(version));
    seen.record(&path(MAX_FILES), Sighting::Whole(version));
    let seen = stored(&seen, false);
    assert_eq!(seen.compare(&path(0), &version), Standing::Current);
    assert_eq!(seen.compare(&path(1), &version), Standing::Unknown);
    assert_eq!(seen.compare(&path(2), &version), Standing::Current);
}
