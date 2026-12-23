#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::*;

const END: &str =
    " bytes). You have not read them; recall(\"abababab\")[\"text\"] has the whole output ...]\n";

struct Accept;
impl ScriptOutput for Accept {
    fn print(&self, _: &str) -> OutputWrite {
        OutputWrite::Accepted
    }
}

fn preview<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let output = PreviewOutput::new(&Accept, ToolCallId::from_bytes([0xab; 16]));
    for part in parts {
        output.print(part);
    }
    let text = output.text();
    assert!(text.len() <= MAX_TOOL_PREVIEW_BYTES, "{}", text.len());
    text
}

#[test]
fn output_up_to_the_limit_is_shown_whole() {
    assert_eq!(preview([]), "");
    assert_eq!(preview(["one\n", "two\n"]), "one\ntwo\n");
    let full = "0123456\n".repeat(MAX_TOOL_PREVIEW_BYTES / 8);
    assert_eq!(preview([full.as_str()]), full);
    assert_eq!(preview(full.split_inclusive('\n')), full);
}

/// Every line is in the head, in the tail or in the marker's range, exactly once.
#[test]
fn long_output_names_the_lines_left_out() {
    for end in ["", "\n"] {
        for count in [500, 5_000] {
            let mut whole = (1..=count)
                .map(|line| format!("€ line {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            whole.push_str(end);
            for text in [
                preview([whole.as_str()]),
                preview(whole.split_inclusive('\n')),
            ] {
                let (head, rest) = text.split_once("[... NOT SHOWN: lines ").expect("marker");
                let (range, rest) = rest.split_once(" of the ").expect("range");
                let (lines, rest) = rest.split_once(" this script printed (").expect("lines");
                let (bytes, tail) = rest.split_once(END).expect("marker end");
                let (first, last) = range.split_once('-').expect("range");
                let number = |text: &str| text.parse::<usize>().expect("number");
                assert_eq!(number(lines), count);
                assert_eq!(number(bytes), whole.len() - head.len() - tail.len());
                assert!(whole.starts_with(head) && whole.ends_with(tail));
                assert_eq!(number(first), head.lines().count() + 1);
                assert_eq!(number(last), count - tail.lines().count());
                assert!(tail.starts_with(&format!("€ line {}", number(last) + 1)));
                assert!(head.len() > 1900 && tail.len() > 1900);
            }
        }
    }
}

#[test]
fn text_just_over_the_limit_is_cut_once() {
    let whole = "0123456\n".repeat(MAX_TOOL_PREVIEW_BYTES / 8 + 1);
    let text = preview(whole.split_inclusive('\n'));
    let (head, tail) = text.split_once("[... NOT SHOWN: lines ").expect("marker");
    let tail = tail.split_once(END).expect("marker end").1;
    assert!(head.len() + tail.len() < whole.len());
    assert!(whole.ends_with(tail));
}

#[test]
fn one_huge_line_is_cut_by_bytes() {
    let whole = "é".repeat(1 << 20);
    let text = preview([whole.as_str()]);
    let (head, rest) = text.split_once("\n[... NOT SHOWN: ").expect("marker");
    let (omitted, tail) = rest
        .split_once(" of the 2097152 bytes this script printed")
        .expect("count");
    let tail = tail.split_once("...]\n").expect("marker end").1;
    let omitted: usize = omitted.parse().expect("count");
    assert_eq!(head.len() + omitted + tail.len(), whole.len());
}

#[test]
fn the_marker_fits_its_room_at_any_count() {
    let max = usize::MAX;
    let what = format!("lines {max}-{max} of the {max} this script printed ({max} bytes)");
    let marker = marker(&what, ToolCallId::from_bytes([1; 16]));
    // One more byte ends a head that has no line end.
    assert!(marker.len() < MARKER_BYTES, "{}", marker.len());
}
