//! Command-line options.
use crate::prelude::*;

use std::path::PathBuf;

/// Help text.
pub(crate) const USAGE: &str =
    "usage: hn-code-gui [--demo | --gallery | --reset-db] [--config-dir <dir>]

  --demo               show built-in sample sessions
  --gallery            show every UI component in every state
  --reset-db           delete paired master registry, outbox and offline cache,
                       then exit without opening a window (no confirmation)
                       device keys and preferences are preserved
  --config-dir <dir>   client config: paired masters, device keys, UI state
                       (default: HN_CODE_CONFIG_DIR, then the platform dir)
  -h, --help           print this help";

/// What the process should do.
#[derive(Debug, PartialEq)]
pub(crate) enum Parsed {
    /// Print [`USAGE`] and exit.
    Help,
    /// Reset the client database and exit without opening a window.
    ResetDb(Option<PathBuf>),
    /// Open the window.
    Run(Options),
}

/// Whether the window shows sample content.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Content {
    /// Live state from the client runtime.
    #[default]
    Live,
    /// Built-in sample sessions from [`crate::demo`].
    Demo,
    /// The component reference from [`crate::gallery`].
    Gallery,
}

/// Options of one run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Options {
    /// Sample or live content.
    pub(crate) content: Content,
    /// Explicit config directory.
    pub(crate) config_dir: Option<PathBuf>,
}

/// Parses arguments after the program name.
///
/// # Errors
/// [`ErrorKind::Usage`] for an unknown argument or a missing value.
pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Parsed, Error> {
    let mut options = Options::default();
    let mut reset_db = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "--demo" => options.content = Content::Demo,
            "--gallery" => options.content = Content::Gallery,
            "--reset-db" => reset_db = true,
            "--config-dir" => {
                let dir = args
                    .next()
                    .ok_or_else(|| gui_err!(Usage, "--config-dir needs a directory"))?;
                options.config_dir = Some(dir.into());
            }
            other => return Err(gui_err!(Usage, format!("unknown argument {other:?}"))),
        }
    }
    if reset_db {
        if options.content != Content::Live {
            return Err(gui_err!(
                Usage,
                "--reset-db cannot be combined with --demo or --gallery"
            ));
        }
        return Ok(Parsed::ResetDb(options.config_dir));
    }
    Ok(Parsed::Run(options))
}
