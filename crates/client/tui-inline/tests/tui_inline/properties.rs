//! Property tests: spill and commit never lose or repeat text.
use hn_code_tui_inline::{Committer, InlineOptions, InlineTerminal, WrapWidth, wrap};
use proptest::prelude::*;

use crate::common::{Vt, count, done, open, turn, view};

/// Source text: short lines of words, wide characters and fences.
fn text() -> impl Strategy<Value = String> {
    let line = prop_oneof![
        "[a-z]{0,6}( [a-z]{1,8}){0,6}",
        "[漢字😀a ]{0,12}",
        Just("```".to_owned()),
        Just(String::new()),
    ];
    (prop::collection::vec(line, 0..30), any::<bool>()).prop_map(|(lines, trailing)| {
        let mut text = lines.join("\n");
        if trailing {
            text.push('\n');
        }
        text
    })
}

/// Sorted char-boundary cut points that split `text` into deltas.
fn cuts(text: &str, seeds: &[usize]) -> Vec<usize> {
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .chain([text.len()])
        .collect();
    let mut cuts: Vec<usize> = seeds
        .iter()
        .map(|seed| bounds[seed % bounds.len()])
        .collect();
    cuts.push(text.len());
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn spilled_plus_remainder_equals_full_text(
        full in text(),
        seeds in prop::collection::vec(any::<usize>(), 0..12),
        width in 1u16..40,
        budget in 0usize..8,
    ) {
        let mut committer = Committer::new();
        let width = WrapWidth::Columns(width);
        let mut printed = Vec::new();
        for cut in cuts(&full, &seeds) {
            let partial = full.get(..cut).unwrap();
            let streaming = view(1, vec![turn(1, vec![open(1, partial)], None)]);
            let advance = committer.advance(Some(&streaming), width, budget);
            prop_assert!(!advance.clear());
            printed.extend(advance.history().iter().map(|row| row.text().to_owned()));
        }
        let complete = view(1, vec![turn(1, vec![done(1, &full)], None)]);
        let advance = committer.advance(Some(&complete), width, budget);
        printed.extend(advance.history().iter().map(|row| row.text().to_owned()));
        prop_assert!(advance.live().is_empty());

        let mut expected = wrap(&full, width);
        expected.push(String::new());
        prop_assert_eq!(printed, expected);
    }

    #[test]
    fn committed_lines_appear_exactly_once_on_the_terminal(
        lines in 1usize..40,
        seeds in prop::collection::vec(any::<usize>(), 0..10),
        rows in 2u16..12,
    ) {
        let full: String = (0..lines).map(|i| format!("line {i}\n")).collect();
        let vt = Vt::new(rows, 30);
        let mut ui = InlineTerminal::new(vt.clone(), InlineOptions::new()).unwrap();
        for cut in cuts(&full, &seeds) {
            let partial = full.get(..cut).unwrap();
            ui.draw(Some(&view(1, vec![turn(1, vec![open(1, partial)], None)]))).unwrap();
        }
        ui.draw(Some(&view(1, vec![turn(1, vec![done(1, &full)], None)]))).unwrap();
        let all = vt.all();
        let mut last = 0;
        for i in 0..lines {
            let line = format!("line {i}");
            prop_assert_eq!(count(&all, &line), 1, "{} in {:#?}", line, all);
            let at = all.iter().position(|row| *row == line).unwrap();
            prop_assert!(at >= last);
            last = at;
        }
    }
}
