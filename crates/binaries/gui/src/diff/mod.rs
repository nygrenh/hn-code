//! Diff model: line numbers, hunks and side-by-side pairing. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// Context lines kept around each change.
pub(crate) const CONTEXT: usize = 3;

/// What a diff line does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiffKind {
    Ctx,
    Add,
    Del,
}

/// One input line.
pub(crate) type DiffLine = (DiffKind, String);

/// A numbered line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Row<'a> {
    pub(crate) kind: DiffKind,
    pub(crate) old: Option<usize>,
    pub(crate) new: Option<usize>,
    pub(crate) text: &'a str,
}

/// Rows around a group of nearby changes, with a unified-diff header.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Hunk<'a> {
    pub(crate) header: String,
    pub(crate) rows: Vec<Row<'a>>,
}

/// Added and removed line counts.
pub(crate) fn stats(lines: &[DiffLine]) -> (usize, usize) {
    let n = |k| lines.iter().filter(|l| l.0 == k).count();
    (n(DiffKind::Add), n(DiffKind::Del))
}

/// Lines of context kept where `before` and `after` share their ends.
const SHARED: usize = 2;

/// The lines that turn `before` into `after`: shared ends are trimmed to [`SHARED`] lines of context.
pub(crate) fn between(before: &str, after: &str) -> Vec<DiffLine> {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(old.len().saturating_sub(head))
        .min(new.len().saturating_sub(head));
    let line = |kind, text: &&str| (kind, (*text).to_owned());
    let changed = |all: &[&str]| all.len().saturating_sub(head).saturating_sub(tail);
    let mut lines: Vec<DiffLine> = old
        .iter()
        .take(head)
        .skip(head.saturating_sub(SHARED))
        .map(|text| line(DiffKind::Ctx, text))
        .collect();
    lines.extend(
        old.iter()
            .skip(head)
            .take(changed(&old))
            .map(|text| line(DiffKind::Del, text)),
    );
    lines.extend(
        new.iter()
            .skip(head)
            .take(changed(&new))
            .map(|text| line(DiffKind::Add, text)),
    );
    lines.extend(
        old.iter()
            .skip(old.len().saturating_sub(tail))
            .take(SHARED)
            .map(|text| line(DiffKind::Ctx, text)),
    );
    lines
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used once diffs reach the view types")
)]
/// 1-based line of `src` where the diff starts, or 1 when unknown.
pub(crate) fn locate(src: &str, lines: &[DiffLine]) -> usize {
    let Some(first) = lines.iter().find(|l| l.0 != DiffKind::Add) else {
        return 1;
    };
    src.lines()
        .position(|l| l.trim() == first.1.trim())
        .map_or(1, |i| i + 1)
}

/// Splits `lines` into hunks with numbered rows; the first line is line `start` on both sides.
pub(crate) fn hunks(lines: &[DiffLine], start: usize) -> Vec<Hunk<'_>> {
    let (mut old, mut new) = (start, start);
    let rows: Vec<Row<'_>> = lines
        .iter()
        .map(|(kind, text)| {
            let kind = *kind;
            let r = match kind {
                DiffKind::Ctx => Row {
                    kind,
                    old: Some(old),
                    new: Some(new),
                    text,
                },
                DiffKind::Del => Row {
                    kind,
                    old: Some(old),
                    new: None,
                    text,
                },
                DiffKind::Add => Row {
                    kind,
                    old: None,
                    new: Some(new),
                    text,
                },
            };
            old += usize::from(kind != DiffKind::Add);
            new += usize::from(kind != DiffKind::Del);
            r
        })
        .collect();

    let changes: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind != DiffKind::Ctx)
        .map(|(i, _)| i)
        .collect();
    if changes.is_empty() {
        return if rows.is_empty() {
            vec![]
        } else {
            vec![hunk(rows)]
        };
    }
    // Changes closer than two context windows share a hunk.
    let mut groups: Vec<(usize, usize)> = vec![];
    for c in changes {
        match groups.last_mut() {
            Some(g) if c - g.1 <= 2 * CONTEXT + 1 => g.1 = c,
            _ => groups.push((c, c)),
        }
    }
    groups
        .into_iter()
        .map(|(a, b)| {
            let range = a.saturating_sub(CONTEXT)..(b + CONTEXT + 1).min(rows.len());
            hunk(rows.get(range).unwrap_or_default().to_vec())
        })
        .collect()
}

fn hunk(rows: Vec<Row<'_>>) -> Hunk<'_> {
    let span = |side: fn(&Row<'_>) -> Option<usize>| {
        let first = rows.iter().find_map(side).unwrap_or(0);
        (first, rows.iter().filter(|r| side(r).is_some()).count())
    };
    let ((os, oc), (ns, nc)) = (span(|r| r.old), span(|r| r.new));
    // Empty ranges point at the line before, as in unified diffs.
    let at = |s: usize, c: usize, other: usize| if c == 0 { other.saturating_sub(1) } else { s };
    let header = format!(
        "@@ -{},{} +{},{} @@",
        at(os, oc, ns),
        oc,
        at(ns, nc, os),
        nc
    );
    Hunk { header, rows }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the side-by-side view once built")
)]
/// Aligns removed and added lines for the side-by-side view.
pub(crate) fn pairs<'a>(rows: &[Row<'a>]) -> Vec<(Option<Row<'a>>, Option<Row<'a>>)> {
    let mut out = vec![];
    let mut rest = rows;
    while let Some((first, tail)) = rest.split_first() {
        if first.kind == DiffKind::Ctx {
            out.push((Some(*first), Some(*first)));
            rest = tail;
            continue;
        }
        let (dels, after) = split_run(rest, DiffKind::Del);
        let (adds, after) = split_run(after, DiffKind::Add);
        rest = after;
        for j in 0..dels.len().max(adds.len()) {
            out.push((dels.get(j).copied(), adds.get(j).copied()));
        }
    }
    out
}

#[cfg_attr(not(test), expect(dead_code, reason = "used by `pairs`"))]
/// The leading rows of `kind`, and the rest.
fn split_run<'r, 'a>(rows: &'r [Row<'a>], kind: DiffKind) -> (&'r [Row<'a>], &'r [Row<'a>]) {
    let n = rows.iter().take_while(|r| r.kind == kind).count();
    rows.split_at_checked(n).unwrap_or((rows, &[]))
}
