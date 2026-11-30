//! A scripted run over an in-memory event source.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

use crate::{Backend, Outcome, PhaseState, Terminal};
use std::collections::VecDeque;

/// Collects every paint instead of writing to a terminal.
#[derive(Default)]
struct Recorder {
    paints: Vec<Vec<u8>>,
}

impl Backend for Recorder {
    fn size(&self) -> Result<TermSize, crate::Error> {
        Ok(TermSize::new(70, 14))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), crate::Error> {
        self.paints.push(bytes.to_vec());
        Ok(())
    }
}

fn script(text: &str) -> VecDeque<Input> {
    text.chars()
        .map(|c| match c {
            '\n' => Input::Key(Key::Enter),
            '<' => Input::Key(Key::Esc),
            'v' => Input::Key(Key::Down),
            c => Input::Key(Key::Char(c)),
        })
        .collect()
}

/// Runs the wizard; the "caller" answers effects from an in-memory world.
fn run(
    wizard: &mut Wizard,
    mut inputs: VecDeque<Input>,
    submit_fails_once: bool,
) -> Terminal<Recorder> {
    let mut terminal = Terminal::new(Recorder::default());
    let mut failures = usize::from(submit_fails_once);
    let mut pending: VecDeque<Effect> = wizard.take_effects().into();
    while wizard.outcome().is_none() {
        while let Some(effect) = pending.pop_front() {
            match effect {
                Effect::Load(id) => {
                    let rows = vec![
                        row("vendor/a", &["vendor/a", "8k", "$1", "tools"]),
                        row("vendor/b", &["vendor/b", "1M", "$2", "reasoning"]),
                    ];
                    wizard.set_rows(id.as_str(), rows);
                }
                Effect::Run { step, from } => {
                    for phase in from..2 {
                        wizard.set_phase(step.as_str(), phase, PhaseState::Running);
                        if phase == 1 && failures > 0 {
                            failures -= 1;
                            let message = "The provider is unreachable.".to_owned();
                            wizard.set_phase(step.as_str(), phase, PhaseState::Failed(message));
                            break;
                        }
                        wizard.set_phase(step.as_str(), phase, PhaseState::Done);
                    }
                }
                _ => {}
            }
        }
        terminal.draw(wizard).unwrap();
        let Some(input) = inputs.pop_front() else {
            break;
        };
        pending.extend(wizard.handle(input));
    }
    terminal.draw(wizard).unwrap();
    terminal
}

#[test]
fn happy_path_with_a_failed_submit_and_a_retry() {
    let mut wizard = profile_wizard();
    // provider default, name + "x", key, second model, default streaming,
    // review confirm (submit fails once), retry, finish.
    let terminal = run(&mut wizard, script("\nx\nsk-1234\nv\n\n\n\n\n"), true);
    assert_eq!(wizard.outcome(), Some(Outcome::Completed));
    let answers = wizard.answers();
    assert_eq!(answers.choice("provider"), Some("openrouter"));
    assert_eq!(answers.text("name"), Some("my-modelx"));
    assert_eq!(
        answers
            .secret("key")
            .map(|s| s.expose().to_owned())
            .as_deref(),
        Some("sk-1234")
    );
    assert_eq!(answers.choice("model"), Some("vendor/b"));
    assert_eq!(answers.flag("stream"), Some(true));
    let paints = &terminal.backend().paints;
    assert!(paints.len() > 8);
    let all = paints
        .iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect::<Vec<_>>();
    assert!(
        all.iter()
            .any(|p| p.contains("The provider is unreachable."))
    );
    assert!(all.last().is_some_and(|p| p.contains("Model ready")));
}

#[test]
fn backing_out_and_cancelling_ends_cancelled() {
    let mut wizard = profile_wizard();
    run(&mut wizard, script("\n<<y"), false);
    assert_eq!(wizard.outcome(), Some(Outcome::Cancelled));
}

#[test]
fn every_paint_is_a_full_repaint() {
    let mut wizard = profile_wizard();
    let terminal = run(&mut wizard, script("\n<<y"), false);
    for paint in &terminal.backend().paints {
        let text = String::from_utf8_lossy(paint);
        assert!(text.starts_with("\x1b[?25l"));
        assert_eq!(text.matches("\x1b[K").count(), 14);
    }
}
