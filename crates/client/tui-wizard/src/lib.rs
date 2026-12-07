//! Full-screen step wizards on the alternate screen.
//!
//! A [`Wizard`] is a pure state machine: [`Input`]s go in, [`Effect`]s come
//! out, and [`render`] turns the state into a [`Frame`] that a [`Terminal`]
//! paints through a [`Backend`]. The crate does no I/O besides the terminal;
//! the caller runs reachability checks, catalogue fetches and submission
//! phases when an [`Effect`] asks, and reports results back with the `Wizard`
//! setters (for example [`Wizard::set_phase`]).
//!
//! Keys: Enter accepts, Esc goes back (on the first step it asks to cancel),
//! Ctrl-C asks to cancel. Validation errors show under the field and never
//! discard input.
//!
//! ```
//! use hn_code_tui_wizard::{Input, Key, Outcome, Select, SelectItem, Step, TextInput, Wizard};
//!
//! let mut wizard = Wizard::new(
//!     "Add a project",
//!     vec![
//!         Step::text("name", "Name the project", TextInput::new().initial("demo"))
//!             .validate(|_, answer| match answer {
//!                 hn_code_tui_wizard::Answer::Text(name) if name.is_empty() => {
//!                     Err("The name cannot be empty.".to_owned())
//!                 }
//!                 _ => Ok(()),
//!             }),
//!         Step::select(
//!             "mode",
//!             "How should hn-code work?",
//!             Select::new()
//!                 .item(SelectItem::new("ask", "Ask first").describe("Approve each change"))
//!                 .default_key("ask"),
//!         ),
//!     ],
//! );
//! // The caller owns the loop: read terminal input, feed it in, act on effects.
//! for key in [Key::Enter, Key::Enter] {
//!     for _effect in wizard.handle(Input::Key(key)) {}
//! }
//! assert_eq!(wizard.outcome(), Some(Outcome::Completed));
//! assert_eq!(wizard.answers().text("name"), Some("demo"));
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, tui_wizard_err { Io, Mode });

pub use answer::{Answer, Answers, Secret};
pub use input::{Input, Key};
pub use render::{Frame, Line, Span, Style, render};
pub use step::{Step, StepId};
pub use terminal::{Backend, StdoutBackend, TermSize, Terminal, TerminalGuard, paint};
pub use widget::{
    Column, Confirm, Done, Phase, PhaseState, Progress, Review, SearchList, SearchRow,
    SearchStatus, SecretInput, Select, SelectItem, TextInput,
};
pub use wizard::{Adjust, Effect, Outcome, Wizard};

mod answer;
mod error;
mod input;
mod render;
mod step;
mod terminal;
mod widget;
mod wizard;

#[cfg(test)]
mod tests;

pub mod prelude;
pub mod re_exports;
