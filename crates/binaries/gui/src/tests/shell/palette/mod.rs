//! Palette matching, ranking, grouping and geometry.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::dock::{Dir, Pane};
use crate::icons::Icon;
use crate::palette::{
    Cmd, Entry, HEADER_H, LIST_PAD, Lead, ROW_H, RowKind, Section, fuzzy, reveal, rows, search,
    span_of, step,
};

fn entry(cmd: Cmd, section: Section, title: &str) -> Entry {
    Entry {
        cmd,
        section,
        lead: Lead::Icon(Icon::Plus),
        title: title.into(),
        detail: String::new(),
        hint: "",
    }
}

fn sample() -> Vec<Entry> {
    vec![
        entry(
            Cmd::ResetLayout,
            Section::Layout,
            "Add rate limiting to the API",
        ),
        entry(Cmd::SaveLayout, Section::Layout, "Tidy terminal output"),
        entry(
            Cmd::TogglePane(Pane::Terminal),
            Section::Panes,
            "Hide Terminal",
        ),
        entry(
            Cmd::FocusPane(Pane::Terminal),
            Section::Panes,
            "Focus Terminal",
        ),
        entry(
            Cmd::MovePane(Dir::Left),
            Section::Layout,
            "Move Editor left",
        ),
        entry(Cmd::ToggleTheme, Section::Appearance, "Toggle theme"),
        entry(Cmd::Settings, Section::Appearance, "Open settings"),
    ]
}

#[test]
fn subsequence_required() {
    assert!(fuzzy("xyz", "Toggle theme").is_none());
    assert!(fuzzy("tgt", "Toggle theme").is_some());
    assert!(fuzzy("a", "").is_none());
    assert!(fuzzy("toolong", "too").is_none());
}

#[test]
fn empty_query_matches_everything_without_highlights() {
    assert_eq!(fuzzy("  ", "Anything"), Some((0, vec![])));
}

#[test]
fn case_insensitive() {
    assert_eq!(fuzzy("TERM", "terminal").unwrap().1, vec![0, 1, 2, 3]);
    assert_eq!(fuzzy("term", "Hide TERMINAL").unwrap().1, vec![5, 6, 7, 8]);
}

#[test]
fn highlight_indices_prefer_word_starts() {
    assert_eq!(fuzzy("mpl", "Move pane left").unwrap().1, vec![0, 5, 10]);
    assert_eq!(fuzzy("tt", "Toggle theme").unwrap().1, vec![0, 7]);
    assert_eq!(fuzzy("sb", "toggleSideBar").unwrap().1, vec![6, 10]);
}

#[test]
fn indices_count_chars_not_bytes() {
    assert_eq!(fuzzy("ü", "Grüße").unwrap().1, vec![2]);
}

#[test]
fn consecutive_and_word_start_bonuses() {
    assert!(
        fuzzy("term", "Terminal").unwrap().0 > fuzzy("term", "Toggle every red mode").unwrap().0
    );
    assert!(fuzzy("nt", "New theme").unwrap().0 > fuzzy("nt", "Banter").unwrap().0);
}

#[test]
fn ranking_orders_by_score() {
    let e = sample();
    let hits = search(&e, "term", &[]);
    let titles: Vec<&str> = hits.iter().map(|h| e[h.entry].title.as_str()).collect();
    assert_eq!(titles.len(), 3);
    assert!(titles[0].ends_with("Terminal"));
    assert!(titles.contains(&"Tidy terminal output"));
}

#[test]
fn hits_are_grouped_by_section() {
    let e = sample();
    for q in ["", "e", "t", "o"] {
        let hits = search(&e, q, &[Cmd::Settings]);
        let mut seen = vec![];
        for h in &hits {
            if seen.last() != Some(&h.section) {
                assert!(!seen.contains(&h.section), "section split for {q:?}");
                seen.push(h.section);
            }
        }
    }
}

#[test]
fn empty_query_puts_recent_first_then_section_order() {
    let e = sample();
    let hits = search(&e, "", &[Cmd::ToggleTheme, Cmd::SaveLayout]);
    assert_eq!(hits.len(), e.len());
    assert_eq!(
        (hits[0].section, e[hits[0].entry].cmd),
        (Section::Recent, Cmd::ToggleTheme)
    );
    assert_eq!(
        (hits[1].section, e[hits[1].entry].cmd),
        (Section::Recent, Cmd::SaveLayout)
    );
    assert!(hits[2..].windows(2).all(|w| w[0].section <= w[1].section));
    assert!(hits[2..].iter().all(|h| h.section != Section::Recent));
}

#[test]
fn recent_commands_no_longer_offered_are_skipped() {
    let e = sample();
    let hits = search(&e, "", &[Cmd::DeleteLayout(7)]);
    assert!(hits.iter().all(|h| h.section != Section::Recent));
    assert_eq!(hits.len(), e.len());
}

#[test]
fn rows_have_headers_and_fixed_heights() {
    let e = sample();
    let hits = search(&e, "", &[]);
    let (r, total) = rows(&hits);
    let headers = r
        .iter()
        .filter(|r| matches!(r.kind, RowKind::Header(_)))
        .count();
    assert_eq!(headers, 3);
    assert_eq!(r.len(), headers + hits.len());
    let expect = LIST_PAD * 2.0 + HEADER_H * 3.0 + ROW_H * 7.0;
    assert!((total - expect).abs() < 1e-3);
    // The first hit's span includes its header from the top.
    assert_eq!(span_of(&r, 0).unwrap().0, 0.0);
    assert!(span_of(&r, 99).is_none());
}

#[test]
fn reveal_keeps_selection_in_view() {
    assert_eq!(reveal(0.0, 100.0, 10.0, 50.0), 0.0);
    assert_eq!(reveal(0.0, 100.0, 90.0, 130.0), 30.0);
    assert_eq!(reveal(200.0, 100.0, 150.0, 190.0), 150.0);
}

#[test]
fn stepping_wraps_and_survives_an_empty_list() {
    assert_eq!(step(0, -1, 5), 4);
    assert_eq!(step(4, 1, 5), 0);
    assert_eq!(step(2, 7, 5), 4);
    assert_eq!(step(3, 1, 0), 0);
}
