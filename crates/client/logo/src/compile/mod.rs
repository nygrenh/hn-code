//! Runs a script once against the line and records the frames.
use crate::prelude::*;

use crate::cadence::{self, Pace};
use crate::frame::{CursorShape, Frame};
use crate::line::{AskLine, CursorAt, Line, NAME, PromptLine, Reply, frame};
use crate::rng::Rng;
use crate::scene::{Prompt, Scene, Sign};
use crate::state::{Failure, Link, Mode};
use crate::step::{Arrival, Flourish, Step};
use crate::timeline::{Effect, Timeline};
use crate::units::Cells;

mod typing;

const SLIDE: Duration = ms(130);
const FLASH: Duration = ms(130);
/// Half a blink of the question's hint, and how many blinks it gets.
const BLINK: Duration = ms(530);
const BLINKS: usize = 4;

struct Compiler<'a> {
    line: Line,
    /// The next recorded frame slides in.
    entering: bool,
    timeline: Timeline,
    to: &'a Scene,
    cells: Cells,
    rng: &'a mut Rng,
}

/// Compiles `script`, which starts on `from` and always lands on `to`.
pub(crate) fn compile(
    script: &[Step],
    from: &Scene,
    to: &Scene,
    cells: Cells,
    rng: &mut Rng,
) -> Timeline {
    let mut line = Line::resting(from, cells);
    if let Line::Prompt(prompt) = &mut line
        && prompt.shape == CursorShape::Blinking
    {
        // The cursor is solid while anything is typed.
        prompt.shape = CursorShape::Block;
    }
    let mut compiler = Compiler {
        line,
        entering: false,
        timeline: Timeline::still(frame(to, cells)),
        to,
        cells,
        rng,
    };
    for step in script {
        compiler.run(*step);
    }
    compiler.arrive();
    compiler.timeline
}

impl Compiler<'_> {
    fn painted(&self) -> Frame {
        let painted = self.line.paint(self.cells);
        match &self.line {
            // A flag gives way to what is being typed.
            Line::Prompt(prompt) if painted.width() > self.cells && !prompt.flag.is_empty() => {
                PromptLine {
                    flag: String::new(),
                    ..prompt.clone()
                }
                .paint(self.cells)
            }
            Line::Prompt(_) | Line::Ask(_) | Line::Output(_) | Line::Blank => painted,
        }
    }

    fn record(&mut self, length: Duration, effect: Option<Effect>) {
        if std::mem::take(&mut self.entering) {
            let frame = self.painted();
            self.timeline.push(SLIDE, frame, Some(Effect::SlideIn));
        }
        let frame = self.painted();
        self.timeline.push(length, frame, effect);
    }

    /// Slides the landing frame in if a feed is still open.
    fn arrive(&mut self) {
        if std::mem::take(&mut self.entering) {
            let frame = self.timeline.landing().clone();
            self.timeline.push(SLIDE, frame, Some(Effect::SlideIn));
        }
    }

    /// An empty prompt with the current sign.
    fn fresh(&self) -> PromptLine {
        let sign = match &self.line {
            Line::Prompt(prompt) => prompt.sign,
            Line::Ask(_) | Line::Output(_) | Line::Blank => Sign::Shell,
        };
        let parts = Prompt {
            sign,
            mode: Mode::Agent,
        };
        let mut line = PromptLine::new(parts, Link::Up, Failure::Clear, CursorShape::Block);
        line.name.clear();
        line
    }

    fn prompt(&mut self, change: impl FnOnce(&mut PromptLine)) {
        if let Line::Prompt(prompt) = &mut self.line {
            change(prompt);
        }
    }

    fn run(&mut self, step: Step) {
        match step {
            Step::Wait(length) => self.record(length, None),
            Step::Bell => self.record(FLASH, Some(Effect::Invert)),
            Step::Blank(length) => {
                let kept = std::mem::replace(&mut self.line, Line::Blank);
                self.record(length, None);
                self.line = kept;
            }
            Step::Fx(effect, length) => self.record(length, Some(effect)),
            Step::Feed => {
                self.record(SLIDE, Some(Effect::SlideOut));
                self.line = Line::Prompt(self.fresh());
                self.entering = true;
            }
            Step::Clear => self.line = Line::Prompt(self.fresh()),
            Step::Type(text, pace) => self.type_name(text, pace),
            Step::TypeFlag(pace) => self.type_flag(pace),
            Step::EraseFlag => self.erase_flag(),
            Step::Home => self.prompt(|p| p.cursor = CursorAt::Home),
            Step::Front(text, pace) => self.type_front(text, pace),
            Step::EraseFront(keep) => self.erase_front(keep),
            Step::Caret => self.prompt(|p| p.caret = "^C"),
            Step::Print(text, length) => {
                self.line = Line::Output(text.get());
                self.record(length, None);
            }
            Step::Question(arrival) => self.question(arrival),
            Step::Echo(answer) => {
                if let Line::Ask(ask) = &mut self.line {
                    ask.reply = Reply::Echo(answer);
                }
            }
            Step::Scramble => self.scramble(),
            Step::Land(flourish) => {
                self.arrive();
                let effect = match flourish {
                    Flourish::Plain => return,
                    Flourish::Bell => Effect::Invert,
                    Flourish::Stamp => Effect::Stamp,
                };
                let frame = self.timeline.landing().clone();
                self.timeline.push(FLASH, frame, Some(effect));
            }
        }
    }

    fn question(&mut self, arrival: Arrival) {
        let Scene::Asking(question) = self.to else {
            return;
        };
        let asked = AskLine::new(question, self.cells);
        match arrival {
            Arrival::Printed => self.line = Line::Ask(asked.clone()),
            Arrival::Machine => self.type_question(&asked),
        }
        for _ in 0..BLINKS {
            for reply in [Reply::Waiting, Reply::Dark] {
                self.line = Line::Ask(AskLine {
                    reply,
                    ..asked.clone()
                });
                self.record(BLINK, None);
            }
        }
    }

    /// Unlocks the name one character every other frame.
    fn scramble(&mut self) {
        const ALPHABET: &[u8] = b"abekqxz0479";
        const STEP: Duration = ms(50);
        for tick in 1..=NAME.len() * 2 {
            let locked = tick / 2;
            let name = NAME
                .chars()
                .enumerate()
                .map(|(index, real)| {
                    if index < locked {
                        return real;
                    }
                    let draw = usize::try_from(self.rng.below(64)).unwrap_or(0);
                    ALPHABET
                        .iter()
                        .cycle()
                        .skip(draw)
                        .map(|byte| char::from(*byte))
                        .find(|c| *c != real)
                        .unwrap_or(real)
                })
                .collect::<String>();
            self.prompt(|p| p.name = name);
            self.record(STEP, None);
        }
        self.prompt(|p| NAME.clone_into(&mut p.name));
    }

    fn pace_delays(&mut self, text: &str, pace: Pace) -> Vec<(Duration, char)> {
        cadence::delays(text, pace, self.rng)
            .into_iter()
            .zip(text.chars())
            .collect()
    }
}
