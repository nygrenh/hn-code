//! vt100 snapshots of each widget.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

use crate::PhaseState;

fn at_name(wizard: &mut Wizard) {
    key(wizard, Key::Enter);
}

fn at_model(wizard: &mut Wizard) {
    keys(wizard, &[Key::Enter, Key::Enter]);
    typed(wizard, "sk-1234");
    key(wizard, Key::Enter);
}

fn last_row(text: &str) -> &str {
    text.lines().last().unwrap_or("")
}

#[test]
fn header_counts_steps_and_footer_hints_the_keys() {
    let wizard = profile_wizard();
    let text = screen(&wizard, 70, 12);
    assert_eq!(text.lines().next(), Some("Add a model \u{b7} Step 1 of 6"));
    assert!(last_row(&text).contains("Esc cancel"));
    assert!(last_row(&text).contains("choose"));
}

#[test]
fn select_shows_descriptions_and_the_default_selected() {
    let wizard = profile_wizard();
    let text = screen(&wizard, 70, 12);
    assert!(text.contains("Which provider?"));
    assert!(text.contains("hn-code talks to the provider for you."));
    assert!(text.contains("\u{203a} OpenRouter (default)"));
    assert!(text.contains("    Many providers, one key"));
    assert!(text.contains("  OpenAI"));
}

#[test]
fn select_scrolls_to_keep_the_cursor_visible() {
    let mut select = Select::new();
    for n in 0..20 {
        select = select.item(SelectItem::new(&n.to_string(), &format!("Item {n}")).describe("d"));
    }
    let mut wizard = Wizard::new("Long", vec![Step::select("s", "Pick", select)]);
    for _ in 0..15 {
        key(&mut wizard, Key::Down);
    }
    let text = screen(&wizard, 40, 10);
    assert!(text.contains("\u{203a} Item 15"));
    assert!(!text.contains("Item 0\n"));
}

#[test]
fn text_field_shows_value_cursor_and_placeholder() {
    let mut wizard = profile_wizard();
    at_name(&mut wizard);
    let parser = emulate(&wizard, 60, 12);
    assert!(parser.screen().contents().contains("\u{203a} my-model"));
    assert_eq!(parser.screen().cursor_position(), (4, 10));
    assert!(!parser.screen().hide_cursor());
    key(&mut wizard, Key::Ctrl('u'));
    assert!(screen(&wizard, 60, 12).contains("a short name"));
}

#[test]
fn long_text_scrolls_inside_the_width() {
    let mut wizard = profile_wizard();
    at_name(&mut wizard);
    typed(&mut wizard, &"x".repeat(60));
    let parser = emulate(&wizard, 30, 12);
    assert!(parser.screen().contents().contains("xxx"));
    let (_, col) = parser.screen().cursor_position();
    assert!(col < 30);
}

#[test]
fn validation_message_sits_under_the_field() {
    let mut wizard = profile_wizard();
    at_name(&mut wizard);
    keys(&mut wizard, &[Key::Ctrl('u'), Key::Enter]);
    let text = screen(&wizard, 60, 12);
    let rows: Vec<&str> = text.lines().collect();
    let field = rows.iter().position(|r| r.starts_with('\u{203a}')).unwrap();
    assert!(
        rows.iter()
            .skip(field + 1)
            .any(|r| r.contains("Give the model a name."))
    );
}

#[test]
fn secret_shows_length_not_content() {
    let mut wizard = profile_wizard();
    keys(&mut wizard, &[Key::Enter, Key::Enter]);
    assert!(screen(&wizard, 60, 12).contains("paste your key"));
    wizard.handle(Input::Paste("sk-1234".to_owned()));
    let text = screen(&wizard, 60, 12);
    assert!(text.contains("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}"));
    assert!(text.contains("7 characters entered"));
    assert!(!text.contains("sk-1234"));
}

#[test]
fn search_list_shows_loading_columns_rows_and_selection() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    assert!(screen(&wizard, 70, 14).contains("Loading"));
    wizard.set_rows(
        "model",
        vec![
            row(
                "vendor/big-model",
                &["vendor/big-model", "1048k", "$0.24", "tools, reasoning"],
            ),
            row("vendor/small", &["vendor/small", "8k", "$0.01", ""]),
        ],
    );
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("Filter:"));
    assert!(text.contains("2 shown"));
    assert!(
        text.contains("Model")
            && text.contains("Context")
            && text.contains("Price")
            && text.contains("Tags")
    );
    assert!(text.contains("\u{203a} vendor/big-model"));
    assert!(text.contains("1048k") && text.contains("tools, reasoning"));
    typed(&mut wizard, "small");
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("1 shown") && !text.contains("big-model"));
}

#[test]
fn search_list_failure_offers_retry() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    wizard.set_load_failed("model", "Could not load the model list.");
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("Could not load the model list."));
    assert!(last_row(&text).contains("F5 try again"));
}

#[test]
fn confirm_marks_the_default() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    wizard.set_rows("model", vec![row("m", &["m", "", "", ""])]);
    key(&mut wizard, Key::Enter);
    let text = screen(&wizard, 60, 12);
    assert!(text.contains("\u{203a} Yes (default)") && text.contains("  No"));
    key(&mut wizard, Key::Char('n'));
    assert!(screen(&wizard, 60, 12).contains("\u{203a} No"));
}

#[test]
fn review_lists_sections_and_the_confirm_row() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    wizard.set_rows("model", vec![row("m1", &["m1", "", "", ""])]);
    keys(&mut wizard, &[Key::Enter, Key::Enter]);
    let text = screen(&wizard, 70, 16);
    assert!(text.contains("Provider") && text.contains("OpenRouter"));
    assert!(text.contains("my-model"));
    assert!(text.contains("API key") && text.contains("(7 characters)"));
    assert!(!text.contains("sk-1234"));
    assert!(text.contains("\u{203a} Create model"));
    key(&mut wizard, Key::Home);
    assert!(screen(&wizard, 70, 16).contains("[Enter to edit]"));
}

#[test]
fn progress_and_done_screens() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    wizard.set_rows("model", vec![row("m1", &["m1", "", "", ""])]);
    keys(&mut wizard, &[Key::Enter, Key::Enter, Key::Enter]);
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("\u{25cb} Save the profile"));
    wizard.set_phase("submit", 0, PhaseState::Done);
    wizard.set_phase("submit", 1, PhaseState::Running);
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("\u{2713} Save the profile"));
    assert!(text.contains("Check the connection"));
    assert!(last_row(&text).contains("Working"));
    wizard.set_phase(
        "submit",
        1,
        PhaseState::Failed("The key was rejected.".to_owned()),
    );
    let text = screen(&wizard, 70, 14);
    assert!(
        text.contains("\u{2717} Check the connection") && text.contains("The key was rejected.")
    );
    assert!(last_row(&text).contains("Enter try again"));
    wizard.set_phase("submit", 1, PhaseState::Done);
    let text = screen(&wizard, 70, 14);
    assert!(
        text.contains("\u{2713} Model ready") && text.contains("Run hn-code to start chatting.")
    );
    assert!(!text.contains("Step "));
    assert!(last_row(&text).contains("Enter finish"));
}

#[test]
fn cancel_confirmation_shows_the_note() {
    let mut wizard = profile_wizard();
    wizard.set_cancel_note("Nothing has been created yet.");
    key(&mut wizard, Key::Ctrl('c'));
    let text = screen(&wizard, 60, 12);
    assert!(text.contains("Cancel this setup?") && text.contains("Nothing has been created yet."));
    assert!(text.contains("y cancel"));
}

#[test]
fn tiny_and_narrow_terminals_do_not_panic_or_overflow() {
    let mut wizard = profile_wizard();
    at_name(&mut wizard);
    for (cols, rows) in [(1, 1), (5, 2), (12, 4), (20, 6), (200, 3)] {
        let text = screen(&wizard, cols, rows);
        assert!(text.lines().count() <= usize::from(rows));
        assert!(text.lines().all(|l| l.chars().count() <= usize::from(cols)));
    }
}

#[test]
fn repaint_after_resize_leaves_no_stale_rows() {
    let wizard = profile_wizard();
    let big = TermSize::new(70, 12);
    let small = TermSize::new(40, 8);
    let mut parser = vt100::Parser::new(12, 70, 0);
    parser.process(&paint(&render(&wizard, big), big));
    parser.set_size(8, 40);
    parser.process(&paint(&render(&wizard, small), small));
    let text = parser.screen().contents();
    assert!(text.lines().count() <= 8);
    assert!(text.contains("Step 1 of 6"));
}

#[test]
fn spinner_advances_with_ticks() {
    let mut wizard = profile_wizard();
    at_model(&mut wizard);
    let before = screen(&wizard, 70, 14);
    wizard.handle(Input::Tick);
    assert_ne!(before, screen(&wizard, 70, 14));
}

#[test]
fn a_narrow_list_drops_trailing_columns_before_cutting_the_first() {
    let mut wizard = profile_wizard();
    to_model_step(&mut wizard);
    wizard.set_rows(
        "model",
        vec![row(
            "vendor/some-long-model-name",
            &[
                "vendor/some-long-model-name",
                "1M",
                "$0.24 / $8.15",
                "tools, reasoning",
            ],
        )],
    );
    let text = screen(&wizard, 40, 14);
    assert!(text.contains("vendor/some-long-model-name"), "{text}");
    assert!(!text.contains("tools, reasoning"), "{text}");
}

fn to_model_step(wizard: &mut Wizard) {
    for _ in 0..2 {
        wizard.handle(Input::Key(Key::Enter));
    }
    for c in "sk-1".chars() {
        wizard.handle(Input::Key(Key::Char(c)));
    }
    wizard.handle(Input::Key(Key::Enter));
}
