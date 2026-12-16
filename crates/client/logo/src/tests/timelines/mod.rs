//! What representative sequences look like.
use crate::prelude::*;

use crate::{Cells, Motion, Seed, VariantId, rehearse, variants};

use super::support::{WIDTHS, show, story};

fn play(name: &str) -> Vec<String> {
    let id = VariantId::find(name).unwrap();
    story(&rehearse(id, Cells::SIDEBAR, Motion::Full, Seed(7)).unwrap())
}

#[test]
fn root_front_types_sudo_ahead_of_the_name() {
    let story = play("R-front");
    let expected = [
        "› [h]n-code",
        "› s[h]n-code",
        "› su[h]n-code",
        "› sud[h]n-code",
        "› sudo[h]n-code",
        "› sudo [h]n-code",
        "# hn-code█",
    ];
    assert_eq!(story, expected);
}

#[test]
fn a_typo_is_taken_back_and_retyped() {
    let story = play("R-typo");
    assert!(story.contains(&"› sduo [h]n-code".to_owned()), "{story:?}");
    assert!(story.contains(&"› s[h]n-code".to_owned()), "{story:?}");
    assert!(story.contains(&"› sudo [h]n-code".to_owned()), "{story:?}");
}

#[test]
fn a_question_takes_the_line() {
    assert_eq!(
        play("A1"),
        [
            "› hn-code█",
            "run cargo? [y/N]█",
            "run cargo?      █",
            "run cargo? [y/N]█",
            "run cargo?      █",
            "run cargo? [y/N]█",
            "run cargo?      █",
            "run cargo? [y/N]█",
            "run cargo?      █",
            "run cargo? [y/N]█",
        ]
    );
}

#[test]
fn the_real_answer_is_echoed_and_the_prompt_returns_whole() {
    assert_eq!(play("N1"), ["run cargo? [y/N] n█", "› hn-code▒"]);
}

#[test]
fn a_failure_prints_its_reason_then_keeps_its_status() {
    let story = play("X-fail");
    assert_eq!(story, ["› hn-code█", "timed out", "› hn-code [1]█"]);
}

#[test]
fn interrupt_echoes_control_c() {
    assert_eq!(play("I-c"), ["› hn-code^C█", "› hn-code█"]);
}

#[test]
fn a_mode_is_a_typed_flag() {
    let story = play("M-type");
    assert!(story.contains(&"› hn-code --pl█".to_owned()), "{story:?}");
    assert_eq!(story.last().unwrap(), "› hn-code --plan█");
    assert_eq!(play("M-leave").last().unwrap(), "› hn-code█");
}

#[test]
fn a_login_shell_is_left_with_logout() {
    assert!(play("Q-logout").contains(&"# logout█".to_owned()));
    assert!(play("Q-exit").contains(&"# exit█".to_owned()));
}

#[test]
fn the_refusal_prints_three_lines_and_still_lands_root() {
    let story = play("R-incident");
    for line in ["not in sudoers.", "this incident will", "be reported."] {
        assert!(story.contains(&line.to_owned()), "{story:?}");
    }
    assert_eq!(story.last().unwrap(), "# hn-code█");
}

#[test]
fn every_variant_rehearses_within_the_wide_sidebar_and_never_asks_for_a_password() {
    for info in variants() {
        for cells in WIDTHS {
            let timeline = rehearse(info.id, cells, Motion::Full, Seed(3)).unwrap();
            let story = story(&timeline);
            assert!(
                story.iter().all(|line| !line.contains("assword")),
                "{story:?}"
            );
            // The refusal's longest line needs 18 cells; narrower widths skip it.
            if info.id.name() != "R-incident" {
                assert!(
                    timeline.fits(cells),
                    "{} {cells:?} {story:?}",
                    info.id.name()
                );
            }
        }
        let still = rehearse(info.id, Cells::SIDEBAR, Motion::Reduced, Seed(3)).unwrap();
        assert!(still.duration().is_zero());
    }
}

#[test]
fn sampling_walks_the_frames_and_lands() {
    let id = VariantId::find("I-c").unwrap();
    let timeline = rehearse(id, Cells::SIDEBAR, Motion::Full, Seed(1)).unwrap();
    let mut elapsed = Duration::ZERO;
    for (length, frame, _) in timeline.frames() {
        let sample = timeline.sample(elapsed);
        assert_eq!(show(sample.frame), show(frame));
        assert_eq!(sample.next, Some(length));
        elapsed += length;
    }
    assert_eq!(elapsed, timeline.duration());
    let landed = timeline.sample(elapsed);
    assert_eq!(landed.frame, timeline.landing());
    assert_eq!(landed.next, None);
}
