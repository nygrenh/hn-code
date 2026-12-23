//! Writes one pattern or family of patterns.
use crate::prelude::*;
use crate::{
    form::{
        Level, clip,
        words::{is_signal, known_word, safe_token},
    },
    output::{Style, escape},
    patterns::{Family, Group, MAX_GROUPS},
    shapes::map::is_name,
    tally::{Kind, SHOWN, Tally, pattern_text},
};

/// Longest pattern text in full mode.
const PATTERN_BYTES: usize = 300;
/// Longest pattern text in structure mode.
const SAFE_PATTERN_BYTES: usize = 160;
/// Lines that must share a `name=` label before structure mode may show it.
const COMMON_LINES: u64 = 20;

impl Family {
    pub(super) fn render(&self, style: Style) -> String {
        let patterns = match self.patterns {
            0 | 1 => "many patterns".to_owned(),
            // The number of patterns held is limited.
            n if n as usize >= MAX_GROUPS / 2 => format!("over {n} patterns"),
            n => format!("{n} patterns"),
        };
        if style.mode == Mode::Structure {
            let signal = self
                .signal
                .map(|word| format!(" with \"{word}\""))
                .unwrap_or_default();
            return format!(
                "  {}\n",
                style.count(self.count, &format!("free text{signal} ({patterns})"))
            );
        }
        let signal = self
            .signal
            .map(|word| format!(" {word} ..."))
            .unwrap_or_default();
        let text = format!("{} ...{signal} ({patterns})", escape(&self.start));
        let text = style.count(self.count, &text);
        format!("  {text}\n     {}: {}\n", self.first, escape(&self.sample))
    }
}

impl Group {
    /// Whether most of these lines hold a word such as `error` in the same column.
    pub(super) fn signal(&self) -> bool {
        self.columns.iter().any(|column| {
            let known = |k: &&Kind| known_word(&k.text).is_some_and(is_signal);
            let lines: u64 = column.kinds.iter().filter(known).map(|k| k.count).sum();
            column.level == Level::Mask && lines * 2 >= self.count.max(1)
        })
    }

    /// Whether two or three lines share so little that one of them says more than a pattern.
    fn is_loose(&self) -> bool {
        let same = self.columns.iter().filter(|c| c.kinds.len() == 1).count();
        self.count <= 3 && same * 2 < self.columns.len()
    }

    pub(super) fn render(&self, style: Style) -> String {
        if style.mode == Mode::Structure {
            let text = style.count(self.count, &self.safe_pattern(style));
            let place = if self.count == 1 {
                format!(" ({})", self.first)
            } else {
                String::new()
            };
            return format!("  {}{place}\n", escape(&text));
        }
        if self.count == 1 {
            let text = style.count(1, &format!("{}: {}", self.first, escape(&self.sample)));
            return format!("  {text}\n");
        }
        if self.is_loose() {
            let text = format!("similar, {}: {}", self.first, escape(&self.sample));
            return format!("  {}\n", style.count(self.count, &text));
        }
        let mut pattern = String::new();
        for (at, separator) in self.separators.iter().enumerate() {
            pattern.push_str(separator);
            if let Some(column) = self.columns.get(at) {
                pattern.push_str(&column_text(column, style, |text| text.to_owned()));
            }
        }
        pattern.push_str(if self.cut { " ..." } else { "" });
        let pattern = shorten(&pattern, PATTERN_BYTES);
        let text = style.count(self.count, &escape(&pattern));
        format!("  {text}\n     {}: {}\n", self.first, escape(&self.sample))
    }

    /// The pattern without any text that could be data; only `name=` labels on many lines stay.
    fn safe_pattern(&self, style: Style) -> String {
        let mut pattern = String::new();
        for (at, separator) in self.separators.iter().enumerate() {
            pattern.extend(
                separator
                    .chars()
                    .filter(|c| *c == ' ' || !c.is_whitespace()),
            );
            let Some(column) = self.columns.get(at) else {
                continue;
            };
            let labels = self
                .separators
                .get(at + 1)
                .is_some_and(|next| next.starts_with('='));
            match column.kinds.as_slice() {
                [only]
                    if labels
                        && self.count >= COMMON_LINES
                        && column.level == Level::Mask
                        && is_name(&only.text, false) =>
                {
                    pattern.push_str(&only.text);
                }
                _ => pattern.push_str(&column_text(column, style, safe_token)),
            }
        }
        shorten(&squash(&pattern), SAFE_PATTERN_BYTES)
    }
}

/// What a column holds: one text, a few with counts, or a wildcard.
fn column_text(column: &Tally, style: Style, show: impl Fn(&str) -> String) -> String {
    let view = column.view();
    let mut parts: Vec<(u64, String)> = Vec::new();
    for kind in view.sorted() {
        let text = show(pattern_text(view.level, &kind.text));
        match parts.iter_mut().find(|part| part.1 == text) {
            Some(part) => part.0 += kind.count,
            None => parts.push((kind.count, text)),
        }
    }
    let full = style.mode == Mode::Full;
    // Many values of one form: the most common and the rarest say more than a wildcard.
    let enough = column.kinds.len() > SHOWN && column.total() >= 3 * column.kinds.len() as u64;
    if full && parts.len() == 1 && column.level == Level::Mask && enough {
        let sorted = column.sorted();
        let last = sorted.len().saturating_sub(2);
        let some = sorted.iter().take(3).chain(sorted.iter().skip(last));
        let some: Vec<String> = some.map(|k| style.count(k.count, &k.text)).collect();
        return format!("<{} | {} other>", some.join(" | "), column.kinds.len() - 5);
    }
    match parts.as_slice() {
        [] => String::new(),
        [only] if only.1 == "*" => "<*>".to_owned(),
        [only] => only.1.clone(),
        many => {
            let many: Vec<String> = many.iter().map(|(n, text)| style.count(*n, text)).collect();
            format!("<{}>", many.join(" | "))
        }
    }
}

/// Joins neighbouring wildcards, whose number says nothing.
fn squash(pattern: &str) -> String {
    let mut out = pattern.to_owned();
    while out.contains("<*> <*>") {
        out = out.replace("<*> <*>", "<*>");
    }
    out
}

fn shorten(text: &str, limit: usize) -> String {
    let (shown, cut) = clip(text, limit);
    if cut {
        format!("{shown}...")
    } else {
        shown.to_owned()
    }
}
