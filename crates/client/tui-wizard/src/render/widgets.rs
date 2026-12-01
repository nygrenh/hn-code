//! Layout of each step's body.
use crate::prelude::*;

use super::text::{fit, pad, width, window_start, wrapped_lines};
use crate::widget::{LineEditor, Widget};
use crate::{
    Confirm, Done, PhaseState, Progress, Review, SearchList, SearchStatus, Select, Wizard,
};

const SPINNER: [&str; 10] = [
    "\u{280b}", "\u{2819}", "\u{2839}", "\u{2838}", "\u{283c}", "\u{2834}", "\u{2826}", "\u{2827}",
    "\u{2807}", "\u{280f}",
];

/// Body rows and the cursor (column, row within the body).
pub(super) type Body = (Vec<Line>, Option<(usize, usize)>);

fn spinner(frame: usize) -> &'static str {
    SPINNER.get(frame % SPINNER.len()).copied().unwrap_or("*")
}

/// Title, explanation, the widget and any validation error of the current step.
pub(super) fn body(wizard: &Wizard, cols: usize, rows: usize) -> Body {
    let Some(step) = wizard.steps.get(wizard.current) else {
        return (Vec::new(), None);
    };
    let mut lines = Vec::new();
    if !matches!(step.widget, Widget::Done(_)) {
        lines.push(Line::styled(&step.title, Style::Bold));
        if !step.help.is_empty() {
            lines.extend(wrapped_lines(&step.help, cols, 0, Style::Dim));
        }
        lines.push(Line::blank());
    }
    let top = lines.len();
    let error_rows = usize::from(step.error.is_some()) * 2;
    let room = rows.saturating_sub(top + error_rows);
    let (widget_lines, cursor) = match &step.widget {
        Widget::Select(w) => (select(w, cols, room), None),
        Widget::Text(w) => text_field(w.editor(), w.placeholder_text(), cols, false),
        Widget::Secret(w) => text_field(w.editor(), w.placeholder_text(), cols, true),
        Widget::Search(w) => search(w, wizard.frame, cols, room),
        Widget::Confirm(w) => (confirm(w), None),
        Widget::Review(w) => (review(wizard, w, cols), None),
        Widget::Progress(w) => (progress(w, wizard.frame, cols), None),
        Widget::Done(w) => (done(w, cols), None),
    };
    lines.extend(widget_lines);
    if let Some(message) = &step.error {
        lines.push(Line::blank());
        for row in wrapped_lines(message, cols, 2, Style::Error) {
            lines.push(row);
        }
    }
    (lines, cursor.map(|(col, row)| (col, row + top)))
}

fn select(w: &Select, cols: usize, room: usize) -> Vec<Line> {
    let per_page = (room / 2).max(1);
    let start = window_start(w.cursor(), per_page);
    let mut lines = Vec::new();
    for (index, item) in w.items().iter().enumerate().skip(start).take(per_page) {
        let chosen = index == w.cursor();
        let (marker, style) = if chosen {
            ("\u{203a} ", Style::Accent)
        } else {
            ("  ", Style::Plain)
        };
        let mut line =
            Line::styled(marker, style).with(&fit(&item.label, cols.saturating_sub(14)), style);
        if index == w.default_index() {
            line = line.with(" (default)", Style::Dim);
        }
        lines.push(line);
        if !item.description.is_empty() {
            lines.push(Line::styled(
                &format!("    {}", fit(&item.description, cols.saturating_sub(4))),
                Style::Dim,
            ));
        }
    }
    lines
}

fn text_field(editor: &LineEditor, placeholder: &str, cols: usize, masked: bool) -> Body {
    let avail = cols.saturating_sub(3).max(1);
    let shown: Vec<char> = if masked {
        editor.text().chars().map(|_| '\u{2022}').collect()
    } else {
        editor.text().chars().collect()
    };
    let (window, cursor_col) = LineEditor::window(&shown, editor.cursor(), avail);
    let mut line = Line::styled("\u{203a} ", Style::Accent);
    if shown.is_empty() {
        line = line.with(&fit(placeholder, avail), Style::Dim);
    } else {
        line = line.with(&window, Style::Plain);
    }
    let mut lines = vec![line];
    if masked && !shown.is_empty() {
        lines.push(Line::styled(
            &format!("  {} characters entered", shown.len()),
            Style::Dim,
        ));
    }
    (lines, Some((2 + cursor_col, 0)))
}

fn search(w: &SearchList, frame: usize, cols: usize, room: usize) -> Body {
    let rows = w.visible();
    let prompt = "Filter: ";
    let avail = cols.saturating_sub(prompt.len()).max(1);
    let shown: Vec<char> = w.filter().text().chars().collect();
    let (window, cursor_col) = LineEditor::window(&shown, w.filter().cursor(), avail);
    let mut lines = vec![Line::styled(prompt, Style::Accent).with(&window, Style::Plain)];
    let cursor = Some((prompt.len() + cursor_col, 0));
    let count = format!("{} shown", rows.len());
    lines.push(match w.status() {
        SearchStatus::Loading => {
            Line::styled(&format!("{} Loading\u{2026}", spinner(frame)), Style::Dim)
        }
        SearchStatus::LoadingMore => Line::styled(
            &format!("{} {count}, loading more\u{2026}", spinner(frame)),
            Style::Dim,
        ),
        SearchStatus::Ready => Line::styled(&count, Style::Dim),
        SearchStatus::Failed(message) => Line::styled(&fit(message, cols), Style::Error),
    });
    let widths = column_widths(w, &rows, cols.saturating_sub(2));
    let header: Vec<String> = w
        .columns()
        .iter()
        .zip(&widths)
        .map(|(column, cells)| pad(&column.title, *cells, column.right))
        .collect();
    lines.push(Line::styled(
        &format!("  {}", header.join("  ")),
        Style::Dim,
    ));
    let per_page = room.saturating_sub(3).max(1);
    let start = window_start(w.cursor(), per_page);
    for (index, row) in rows.iter().enumerate().skip(start).take(per_page) {
        let cells: Vec<String> = w
            .columns()
            .iter()
            .zip(&widths)
            .enumerate()
            .map(|(at, (column, cells))| {
                pad(
                    row.cells.get(at).map_or("", String::as_str),
                    *cells,
                    column.right,
                )
            })
            .collect();
        let chosen = index == w.cursor();
        let (marker, style) = if chosen {
            ("\u{203a} ", Style::Accent)
        } else {
            ("  ", Style::Plain)
        };
        lines.push(Line::styled(
            &format!("{marker}{}", fit(&cells.join("  "), cols.saturating_sub(2))),
            style,
        ));
    }
    (lines, cursor)
}

/// Cell width per column: the widest cell, capped by the column. When the row
/// would not fit, trailing columns are dropped (the list shows fewer widths
/// than columns) before the first column shrinks, so the identifying first
/// column stays readable.
fn column_widths(w: &SearchList, rows: &[&crate::SearchRow], avail: usize) -> Vec<usize> {
    let mut widths: Vec<usize> = w
        .columns()
        .iter()
        .enumerate()
        .map(|(at, column)| {
            rows.iter()
                .map(|row| width(row.cells.get(at).map_or("", String::as_str)))
                .chain([width(&column.title)])
                .max()
                .unwrap_or(0)
                .min(column.max_width.max(1))
        })
        .collect();
    let total =
        |widths: &[usize]| widths.iter().sum::<usize>() + widths.len().saturating_sub(1) * 2;
    while widths.len() > 1 && total(&widths) > avail {
        widths.pop();
    }
    let over = total(&widths).saturating_sub(avail);
    if let Some(first) = widths.first_mut() {
        *first = first.saturating_sub(over).max(4);
    }
    widths
}

fn confirm(w: &Confirm) -> Vec<Line> {
    let side = |label: &str, on: bool| {
        if on {
            Line::styled(&format!("\u{203a} {label}"), Style::Accent)
        } else {
            Line::plain(&format!("  {label}"))
        }
    };
    let mut yes = side("Yes", w.yes());
    let mut no = side("No", !w.yes());
    let default = if w.default_yes() { &mut yes } else { &mut no };
    *default = std::mem::take(default).with(" (default)", Style::Dim);
    vec![yes, no]
}

fn review(wizard: &Wizard, w: &Review, cols: usize) -> Vec<Line> {
    let rows = wizard.review_rows();
    let label_width = rows.iter().map(|row| width(&row.label)).max().unwrap_or(0);
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let chosen = index == w.cursor();
        let (marker, style) = if chosen {
            ("\u{203a} ", Style::Accent)
        } else {
            ("  ", Style::Plain)
        };
        let value = fit(&row.value, cols.saturating_sub(label_width + 12));
        let mut line = Line::styled(
            &format!("{marker}{}  {value}", pad(&row.label, label_width, false)),
            style,
        );
        if chosen {
            line = line.with("  [Enter to edit]", Style::Dim);
        }
        lines.push(line);
    }
    lines.push(Line::blank());
    if w.cursor() >= rows.len() {
        lines.push(Line::styled(
            &format!("\u{203a} {}", w.confirm_label()),
            Style::Accent,
        ));
    } else {
        lines.push(Line::plain(&format!("  {}", w.confirm_label())));
    }
    lines
}

fn progress(w: &Progress, frame: usize, cols: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for phase in w.phases() {
        let (icon, style) = match &phase.state {
            PhaseState::Pending => ("\u{25cb}", Style::Dim),
            PhaseState::Running => (spinner(frame), Style::Accent),
            PhaseState::Done => ("\u{2713}", Style::Success),
            PhaseState::Failed(_) => ("\u{2717}", Style::Error),
        };
        lines.push(
            Line::styled(&format!("{icon} "), style)
                .with(&fit(&phase.label, cols.saturating_sub(2)), Style::Plain),
        );
        if let PhaseState::Failed(message) = &phase.state {
            lines.extend(wrapped_lines(message, cols, 2, Style::Error));
        }
    }
    lines
}

fn done(w: &Done, cols: usize) -> Vec<Line> {
    let mut lines = vec![
        Line::styled(&format!("\u{2713} {}", w.heading()), Style::Success),
        Line::blank(),
    ];
    for line in w.lines() {
        lines.extend(wrapped_lines(line, cols, 0, Style::Plain));
    }
    lines
}
