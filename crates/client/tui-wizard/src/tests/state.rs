//! State transitions without a terminal.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

use crate::{Outcome, PhaseState};

fn id(wizard: &Wizard) -> &str {
    wizard.current_id().map_or("", StepId::as_str)
}

/// Answers provider, name and key; returns the effects of the last Enter.
fn to_model(wizard: &mut Wizard) -> Vec<Effect> {
    key(wizard, Key::Enter);
    key(wizard, Key::Enter);
    typed(wizard, "sk-secret");
    key(wizard, Key::Enter)
}

fn to_review(wizard: &mut Wizard) {
    to_model(wizard);
    wizard.set_rows(
        "model",
        vec![
            row("m1", &["m1", "8k", "$1", "tools"]),
            row("m2", &["m2", "1M", "$2", ""]),
        ],
    );
    keys(wizard, &[Key::Down, Key::Enter, Key::Enter]);
}

#[test]
fn default_is_preselected_and_enter_accepts_it() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().choice("provider"), Some("openrouter"));
    assert_eq!(id(&wizard), "name");
}

#[test]
fn vim_keys_and_arrows_move_the_selection() {
    let mut wizard = profile_wizard();
    keys(
        &mut wizard,
        &[Key::Up, Key::Char('j'), Key::Char('k'), Key::Enter],
    );
    assert_eq!(wizard.answers().choice("provider"), Some("openai"));
}

#[test]
fn back_keeps_values() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Enter);
    typed(&mut wizard, "-x");
    key(&mut wizard, Key::Enter);
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "name");
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "provider");
    key(&mut wizard, Key::Enter);
    assert!(screen(&wizard, 60, 12).contains("my-model-x"));
    assert_eq!(wizard.answers().text("name"), Some("my-model-x"));
}

#[test]
fn validation_error_keeps_input_and_stays() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Enter);
    keys(&mut wizard, &[Key::Ctrl('u'), Key::Char(' ')]);
    key(&mut wizard, Key::Enter);
    assert_eq!(id(&wizard), "name");
    assert!(wizard.outcome().is_none());
    assert!(screen(&wizard, 60, 12).contains("Give the model a name."));
    assert_eq!(wizard.answers().text("name"), None);
    typed(&mut wizard, "ok");
    assert!(!screen(&wizard, 60, 12).contains("Give the model a name."));
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().text("name"), Some(" ok"));
    assert_eq!(id(&wizard), "key");
}

#[test]
fn esc_on_first_step_confirms_cancel() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Esc);
    assert!(wizard.confirming_cancel());
    key(&mut wizard, Key::Char('n'));
    assert!(!wizard.confirming_cancel());
    assert!(wizard.outcome().is_none());
    key(&mut wizard, Key::Ctrl('c'));
    assert!(wizard.confirming_cancel());
    key(&mut wizard, Key::Char('y'));
    assert_eq!(wizard.outcome(), Some(Outcome::Cancelled));
}

#[test]
fn ctrl_c_confirms_on_any_step_and_esc_dismisses() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Enter);
    key(&mut wizard, Key::Ctrl('c'));
    assert!(wizard.confirming_cancel());
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "name");
    assert!(wizard.outcome().is_none());
}

#[test]
fn model_step_requests_a_load_once_and_retries_after_failure() {
    let mut wizard = profile_wizard();
    let effects = to_model(&mut wizard);
    assert_eq!(effects.last(), Some(&Effect::Load(StepId::new("model"))));
    wizard.set_load_failed("model", "The catalogue could not be reached.");
    assert!(screen(&wizard, 70, 14).contains("could not be reached"));
    assert!(key(&mut wizard, Key::Enter).is_empty());
    assert!(wizard.answers().choice("model").is_none());
    let retry = key(&mut wizard, Key::F5);
    assert_eq!(retry, vec![Effect::Load(StepId::new("model"))]);
    assert!(screen(&wizard, 70, 14).contains("Loading"));
}

#[test]
fn search_filters_and_selects() {
    let mut wizard = profile_wizard();
    to_model(&mut wizard);
    wizard.set_rows(
        "model",
        vec![
            row("a/one", &["a/one", "8k", "$1", ""]),
            row("b/two", &["b/two", "1M", "$2", "tools"]),
        ],
    );
    typed(&mut wizard, "TWO");
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().choice("model"), Some("b/two"));
}

#[test]
fn incremental_rows_append() {
    let mut wizard = profile_wizard();
    to_model(&mut wizard);
    wizard.append_rows("model", vec![row("a", &["a", "", "", ""])], true);
    assert!(screen(&wizard, 70, 14).contains("loading more"));
    wizard.append_rows("model", vec![row("b", &["b", "", "", ""])], false);
    let text = screen(&wizard, 70, 14);
    assert!(text.contains("2 shown") && !text.contains("loading more"));
}

#[test]
fn review_edit_jumps_back_to_the_step_and_returns() {
    let mut wizard = profile_wizard();
    to_review(&mut wizard);
    assert_eq!(id(&wizard), "review");
    keys(&mut wizard, &[Key::Home, Key::Down, Key::Enter]);
    assert_eq!(id(&wizard), "name");
    typed(&mut wizard, "2");
    key(&mut wizard, Key::Enter);
    assert_eq!(id(&wizard), "review");
    assert_eq!(wizard.answers().text("name"), Some("my-model2"));
    assert!(screen(&wizard, 70, 16).contains("my-model2"));
}

#[test]
fn esc_during_review_edit_returns_to_the_review() {
    let mut wizard = profile_wizard();
    to_review(&mut wizard);
    keys(&mut wizard, &[Key::Home, Key::Enter, Key::Esc]);
    assert_eq!(id(&wizard), "review");
}

#[test]
fn progress_retries_from_the_failed_phase_without_losing_input() {
    let mut wizard = profile_wizard();
    to_review(&mut wizard);
    let effects = key(&mut wizard, Key::Enter);
    assert_eq!(
        effects,
        vec![Effect::Run {
            step: StepId::new("submit"),
            from: 0
        }]
    );
    wizard.set_phase("submit", 0, PhaseState::Done);
    wizard.set_phase(
        "submit",
        1,
        PhaseState::Failed("The provider rejected the key.".to_owned()),
    );
    assert!(screen(&wizard, 70, 14).contains("rejected the key"));
    let retry = key(&mut wizard, Key::Enter);
    assert_eq!(
        retry,
        vec![Effect::Run {
            step: StepId::new("submit"),
            from: 1
        }]
    );
    assert_eq!(wizard.answers().text("name"), Some("my-model"));
    wizard.set_phase("submit", 1, PhaseState::Done);
    assert_eq!(id(&wizard), "done");
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "done");
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.outcome(), Some(Outcome::Completed));
}

#[test]
fn esc_on_a_failed_progress_goes_back_but_not_while_running() {
    let mut wizard = profile_wizard();
    to_review(&mut wizard);
    key(&mut wizard, Key::Enter);
    wizard.set_phase("submit", 0, PhaseState::Running);
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "submit");
    wizard.set_phase("submit", 0, PhaseState::Failed("No network.".to_owned()));
    key(&mut wizard, Key::Esc);
    assert_eq!(id(&wizard), "review");
}

#[test]
fn single_item_select_is_auto_skipped_with_its_answer() {
    let only = Select::new()
        .item(SelectItem::new("local", "This computer"))
        .auto_skip_single();
    let wizard = Wizard::new(
        "Connect",
        vec![
            Step::select("where", "Where?", only),
            Step::text("label", "Label", TextInput::new()),
        ],
    );
    assert_eq!(wizard.current_id().map(StepId::as_str), Some("label"));
    assert_eq!(wizard.answers().choice("where"), Some("local"));
    assert_eq!(wizard.position(), Some((1, 1)));
}

#[test]
fn caller_can_skip_steps_after_an_answer() {
    let mut wizard = profile_wizard();
    let effects = key(&mut wizard, Key::Enter);
    assert!(effects.contains(&Effect::Answered(StepId::new("provider"))));
    assert!(wizard.set_skipped("key", true));
    assert_eq!(wizard.position(), Some((2, 5)));
    key(&mut wizard, Key::Enter);
    assert_eq!(id(&wizard), "model");
}

#[test]
fn secret_pastes_masks_and_never_prints() {
    let mut wizard = profile_wizard();
    keys(&mut wizard, &[Key::Enter, Key::Enter]);
    wizard.handle(Input::Paste("sk-abc\n123".to_owned()));
    let text = screen(&wizard, 70, 12);
    assert!(text.contains("9 characters entered"));
    assert!(!text.contains("sk-abc"));
    key(&mut wizard, Key::Enter);
    let secret = wizard.answers().secret("key").unwrap();
    assert_eq!(secret.expose(), "sk-abc123");
    assert!(!format!("{:?}", wizard.answers()).contains("sk-abc"));
}

#[test]
fn text_cursor_editing_and_paste() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Enter);
    keys(&mut wizard, &[Key::Ctrl('u')]);
    typed(&mut wizard, "ac");
    keys(
        &mut wizard,
        &[Key::Left, Key::Char('b'), Key::End, Key::Backspace],
    );
    wizard.handle(Input::Paste("d\te".to_owned()));
    keys(&mut wizard, &[Key::Home, Key::Delete]);
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().text("name"), Some("bde"));
}

#[test]
fn reject_returns_to_the_step_with_a_message_and_its_input() {
    let mut wizard = profile_wizard();
    to_review(&mut wizard);
    assert!(wizard.reject("name", "That name is taken."));
    assert_eq!(id(&wizard), "name");
    let text = screen(&wizard, 70, 12);
    assert!(text.contains("That name is taken.") && text.contains("my-model"));
    assert!(!wizard.reject("nothing", "x"));
}

#[test]
fn no_input_after_the_outcome() {
    let mut wizard = profile_wizard();
    keys(&mut wizard, &[Key::Esc, Key::Char('y'), Key::Enter]);
    assert_eq!(wizard.outcome(), Some(Outcome::Cancelled));
    assert!(wizard.answers().choice("provider").is_none());
}

#[test]
fn ticks_and_resizes_are_harmless() {
    let mut wizard = profile_wizard();
    assert!(wizard.handle(Input::Tick).is_empty());
    assert!(wizard.handle(Input::Resize).is_empty());
    assert!(!wizard.set_select_default("nope", "x"));
    assert!(wizard.set_select_items("provider", vec![SelectItem::new("x", "X")]));
}

#[test]
fn wizard_and_secrets_cross_threads() {
    fn send<T: Send>() {}
    send::<Wizard>();
    send::<crate::Secret>();
    send::<Effect>();
}

#[test]
fn crossterm_events_map_to_inputs() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    let press = |code, modifiers, kind| {
        Input::from_crossterm(Event::Key(KeyEvent {
            code,
            modifiers,
            kind,
            state: KeyEventState::NONE,
        }))
    };
    let plain = KeyModifiers::NONE;
    assert_eq!(
        press(
            KeyCode::Char('C'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press
        ),
        Some(Input::Key(Key::Ctrl('c')))
    );
    assert_eq!(
        press(KeyCode::Enter, plain, KeyEventKind::Press),
        Some(Input::Key(Key::Enter))
    );
    assert_eq!(press(KeyCode::Enter, plain, KeyEventKind::Release), None);
    assert_eq!(
        press(KeyCode::F(5), plain, KeyEventKind::Press),
        Some(Input::Key(Key::F5))
    );
    assert_eq!(press(KeyCode::Insert, plain, KeyEventKind::Press), None);
    assert_eq!(
        Input::from_crossterm(Event::Paste("x".to_owned())),
        Some(Input::Paste("x".to_owned()))
    );
    assert_eq!(
        Input::from_crossterm(Event::Resize(1, 1)),
        Some(Input::Resize)
    );
}

#[test]
fn rule_adjusts_the_next_step_before_it_is_entered() {
    let mut wizard = profile_wizard();
    wizard.set_rule(|answers| {
        let skip = answers.choice("provider") == Some("openai");
        vec![crate::Adjust::Skip("name".to_owned(), skip)]
    });
    keys(&mut wizard, &[Key::Up, Key::Enter]);
    assert_eq!(id(&wizard), "key", "the name step was skipped on the spot");
}

#[test]
fn rule_runs_when_a_progress_step_finishes() {
    let mut wizard = custom_wizard();
    wizard.set_rule(|_| vec![crate::Adjust::Skip("done".to_owned(), true)]);
    wizard.set_rows("model", vec![row("a", &["a"])]);
    key(&mut wizard, Key::Enter);
    wizard.set_phase("run", 0, PhaseState::Done);
    assert_eq!(wizard.outcome(), Some(Outcome::Completed));
}

fn custom_wizard() -> Wizard {
    let list = SearchList::new(vec![Column::new("Model")]).allow_custom("Use this id:");
    Wizard::new(
        "Pick",
        vec![
            Step::search("model", "Pick a model", list).review_as("Model"),
            Step::progress("run", "Working", Progress::new(&["one"])),
            Step::done("done", "Done", Done::new("Old")),
        ],
    )
}

#[test]
fn typed_text_is_offered_as_a_row_unless_it_matches_one() {
    let mut wizard = custom_wizard();
    wizard.set_rows("model", vec![row("a/one", &["a/one"])]);
    typed(&mut wizard, "my/own");
    assert!(screen(&wizard, 70, 14).contains("Use this id: my/own"));
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().choice("model"), Some("my/own"));

    let mut wizard = custom_wizard();
    wizard.set_rows("model", vec![row("a/one", &["a/one"])]);
    typed(&mut wizard, "A/ONE");
    assert!(!screen(&wizard, 70, 14).contains("Use this id"));
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().choice("model"), Some("a/one"));
}

#[test]
fn typed_text_works_while_the_catalogue_failed() {
    let mut wizard = custom_wizard();
    wizard.set_load_failed("model", "The catalogue could not be reached.");
    typed(&mut wizard, "x/y");
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.answers().choice("model"), Some("x/y"));
}

#[test]
fn reset_list_requests_a_new_load_on_reentry() {
    let mut wizard = custom_wizard();
    wizard.set_rows("model", vec![row("a", &["a"])]);
    key(&mut wizard, Key::Enter);
    key(&mut wizard, Key::Esc);
    assert!(wizard.reset_list("model"));
    assert!(!wizard.reset_list("done"));
    assert!(screen(&wizard, 70, 14).contains("Loading"));
}

#[test]
fn caller_replaces_phases_help_and_the_done_screen() {
    let mut wizard = custom_wizard();
    assert!(wizard.set_help("model", "Pick carefully."));
    assert!(screen(&wizard, 70, 14).contains("Pick carefully."));
    assert!(wizard.set_phases("run", &["first", "second"]));
    assert!(!wizard.set_phases("model", &["x"]));
    assert!(wizard.set_done("done", Done::new("Fresh heading")));
    assert!(!wizard.set_done("run", Done::new("x")));
    wizard.set_rows("model", vec![row("a", &["a"])]);
    key(&mut wizard, Key::Enter);
    assert!(screen(&wizard, 70, 14).contains("second"));
    wizard.set_phase("run", 0, PhaseState::Done);
    wizard.set_phase("run", 1, PhaseState::Done);
    assert!(screen(&wizard, 70, 14).contains("Fresh heading"));
}

#[test]
fn enter_at_the_cancel_prompt_keeps_going() {
    let mut wizard = profile_wizard();
    key(&mut wizard, Key::Ctrl('c'));
    assert!(wizard.confirming_cancel());
    key(&mut wizard, Key::Enter);
    assert!(!wizard.confirming_cancel());
    assert!(wizard.outcome().is_none());
    keys(&mut wizard, &[Key::Ctrl('c'), Key::Char('y')]);
    assert_eq!(wizard.outcome(), Some(Outcome::Cancelled));
}

#[test]
fn only_real_steps_are_numbered_and_the_total_can_stay_hidden() {
    let mut wizard = Wizard::with_rule(
        "T",
        vec![
            Step::text("a", "A", TextInput::new()),
            Step::progress("p", "P", Progress::new(&["x"])),
            Step::text("b", "B", TextInput::new()).unnumbered(),
            Step::text("c", "C", TextInput::new()),
            Step::done("d", "D", Done::new("D")),
        ],
        |_| vec![crate::Adjust::Total(false)],
    );
    assert_eq!(wizard.position(), Some((1, 2)));
    assert!(
        screen(&wizard, 60, 10)
            .lines()
            .next()
            .unwrap()
            .ends_with("Step 1")
    );
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.position(), None, "a progress screen has no number");
    wizard.set_phase("p", 0, PhaseState::Done);
    assert_eq!(wizard.position(), None, "an unnumbered step has no number");
    key(&mut wizard, Key::Enter);
    assert_eq!(wizard.position(), Some((2, 2)));
}
