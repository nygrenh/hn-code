use crate::prelude::*;

use super::*;

fn plain(text: &str) -> Run {
    styled(text, Style::default())
}

fn styled(text: &str, style: Style) -> Run {
    Run {
        text: text.into(),
        style,
        link: None,
    }
}

fn paragraph(text: &str) -> Block {
    Block::Paragraph(vec![plain(text)])
}

fn blocks(source: &str) -> Vec<Block> {
    parse(source).blocks
}

fn text_of(blocks: &[Block]) -> String {
    let runs = |runs: &[Run]| runs.iter().map(|run| run.text.as_str()).collect::<String>();
    blocks
        .iter()
        .map(|block| match block {
            Block::Paragraph(r) | Block::Heading(_, r) => runs(r),
            Block::Code { code, .. } => code.to_string(),
            Block::Quote(inner) => text_of(inner),
            Block::List { items, .. } => items.iter().map(|item| text_of(item)).collect(),
            Block::Table(table) => table
                .header
                .iter()
                .chain(table.rows.iter().flatten())
                .map(|cell| runs(cell))
                .collect(),
            Block::Rule => String::new(),
        })
        .collect()
}

fn depth(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|block| match block {
            Block::Quote(inner) => 1 + depth(inner),
            Block::List { items, .. } => 1 + items.iter().map(|i| depth(i)).max().unwrap_or(0),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

const SAMPLE: &str = "# Title\n\nSome *em*, **bold**, ~~gone~~ and `code` [link](https://a.dev).\n\
\n> quoted\n\n1. one\n2. two\n   - nested\n\n```rust title\nfn main() {}\n```\n\n\
| a | b |\n|:--|--:|\n| 1 | **2** |\n\n---\n\n<b>raw</b> é 漢 ![alt](x.png)\n";

#[test]
fn headings_paragraphs_and_rules() {
    assert_eq!(
        blocks("## Head\n\ntext\n\n---\nmore"),
        vec![
            Block::Heading(2, vec![plain("Head")]),
            paragraph("text"),
            Block::Rule,
            paragraph("more"),
        ]
    );
}

#[test]
fn inline_styles_nest_and_code_keeps_markers() {
    let bold = Style {
        bold: true,
        ..Style::default()
    };
    let both = Style {
        italic: true,
        ..bold
    };
    let code = Style {
        code: true,
        ..Style::default()
    };
    assert_eq!(
        blocks("**a *b*** `**c**`"),
        vec![Block::Paragraph(vec![
            styled("a ", bold),
            styled("b", both),
            plain(" "),
            styled("**c**", code),
        ])]
    );
}

#[test]
fn line_breaks_are_kept() {
    assert_eq!(
        blocks("one\ntwo  \nthree"),
        vec![paragraph("one\ntwo\nthree")]
    );
}

#[test]
fn fenced_code_is_one_block_with_its_language() {
    assert_eq!(
        blocks("```python\n# before\n\nx = 1\n```"),
        vec![Block::Code {
            language: Some("python".into()),
            code: "# before\n\nx = 1".into(),
        }]
    );
}

#[test]
fn an_unclosed_fence_is_already_code() {
    assert_eq!(
        blocks("text\n\n```sh\nls -la"),
        vec![
            paragraph("text"),
            Block::Code {
                language: Some("sh".into()),
                code: "ls -la".into(),
            },
        ]
    );
}

#[test]
fn lists_nest_and_keep_their_numbers() {
    assert_eq!(
        blocks("3. a\n4. b\n   - c"),
        vec![Block::List {
            start: Some(3),
            items: vec![
                vec![paragraph("a")],
                vec![
                    paragraph("b"),
                    Block::List {
                        start: None,
                        items: vec![vec![paragraph("c")]],
                    },
                ],
            ],
        }]
    );
}

#[test]
fn quotes_hold_blocks() {
    assert_eq!(
        blocks("> a\n>\n> - b"),
        vec![Block::Quote(vec![
            paragraph("a"),
            Block::List {
                start: None,
                items: vec![vec![paragraph("b")]],
            },
        ])]
    );
}

#[test]
fn tables_have_alignment_header_and_rows() {
    assert_eq!(
        blocks("| a | b |\n|:-:|--:|\n| 1 | 2 |"),
        vec![Block::Table(Table {
            align: vec![Align::Center, Align::End],
            header: vec![vec![plain("a")], vec![plain("b")]],
            rows: vec![vec![vec![plain("1")], vec![plain("2")]]],
        })]
    );
}

#[test]
fn links_and_images_carry_their_destination() {
    let [Block::Paragraph(runs)] = &blocks("[a](https://x.dev) ![b](y.png) <https://z.dev>")[..]
    else {
        panic!("one paragraph")
    };
    let links: Vec<_> = runs
        .iter()
        .filter_map(|run| Some((run.text.as_str(), run.link.as_deref()?)))
        .collect();
    assert_eq!(
        links,
        vec![
            ("a", "https://x.dev"),
            ("b", "y.png"),
            ("https://z.dev", "https://z.dev"),
        ]
    );
}

#[test]
fn html_stays_literal() {
    assert_eq!(
        text_of(&blocks("<script>x()</script>")),
        "<script>x()</script>"
    );
    assert_eq!(text_of(&blocks("a <b> c")), "a <b> c");
}

#[test]
fn every_streamed_prefix_parses() {
    for (end, _) in SAMPLE.char_indices() {
        let doc = parse(SAMPLE.get(..end).unwrap());
        assert!(!doc.truncated);
    }
}

#[test]
fn hostile_input_stays_bounded() {
    let inputs = [
        ">".repeat(5_000),
        "- ".repeat(5_000),
        "> - ".repeat(5_000),
        "[".repeat(20_000),
        "*a ".repeat(20_000),
        "`".repeat(20_000),
        "[a](".repeat(5_000),
        "|a".repeat(2_000) + "|\n" + &"|-".repeat(2_000) + "|\n" + &"|x|\n".repeat(2_000),
        "\0\r\u{202e}\t\n".repeat(2_000),
    ];
    for input in inputs {
        let doc = parse(&input);
        assert!(depth(&doc.blocks) <= MAX_DEPTH);
    }
}

#[test]
fn huge_input_is_cut_at_a_character_boundary() {
    let doc = parse(&"é".repeat(MAX_SOURCE));
    assert!(doc.truncated);
    assert!(text_of(&doc.blocks).len() <= MAX_SOURCE);
}

#[test]
fn the_event_budget_keeps_what_was_read() {
    let doc = parse(&"- a\n".repeat(MAX_EVENTS));
    assert!(doc.truncated);
    let [Block::List { items, .. }] = &doc.blocks[..] else {
        panic!("one list")
    };
    assert!(!items.is_empty() && items.len() < MAX_EVENTS);
}

#[test]
fn wide_and_long_tables_are_cut() {
    let source = format!(
        "{}|\n{}|\n{}",
        "|h".repeat(20),
        "|-".repeat(20),
        "|x|\n".repeat(300)
    );
    let doc = parse(&source);
    let [Block::Table(table)] = &doc.blocks[..] else {
        panic!("one table")
    };
    assert_eq!(table.header.len(), MAX_COLUMNS);
    assert_eq!(table.rows.len(), MAX_ROWS);
    assert!(doc.truncated);
}
