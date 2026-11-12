//! Reading secrets from stdin: without echo on a terminal, one line from a pipe.
//! Secrets never come from arguments, the environment or logs.
use crate::prelude::*;

use std::fmt;
use std::io::{IsTerminal, Read, Write};

use zeroize::Zeroizing;

/// Most bytes accepted, matching the protocol's secret bound.
const MAX_SECRET: usize = 8_192;

/// Secret text read from the user. Zeroized on drop; `Debug` is redacted.
pub(crate) struct SecretInput(Zeroizing<Vec<u8>>);

impl fmt::Debug for SecretInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretInput(<redacted>)")
    }
}

impl SecretInput {
    /// Whether nothing was entered.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The text, for parsing a code.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Usage`] when the input is not UTF-8.
    pub(crate) fn as_str(&self) -> Result<&str, Error> {
        std::str::from_utf8(&self.0).map_err(|_invalid| cli_err!(Usage, "input is not UTF-8"))
    }

    /// Moves the bytes out without copying; this value is left empty.
    pub(crate) fn take(mut self) -> Vec<u8> {
        std::mem::take(&mut *self.0)
    }
}

/// Reads one secret from stdin. On a terminal `prompt` goes to stderr and
/// nothing is echoed; otherwise one line is read. Blocks; call it off async workers.
///
/// # Errors
///
/// [`ErrorKind::Interrupted`] for Ctrl-C, [`ErrorKind::Usage`] for input
/// longer than the secret bound or end of input before a line, and
/// [`ErrorKind::Terminal`] when the terminal cannot be switched or read.
pub(crate) fn read_secret(prompt: &str) -> Result<SecretInput, Error> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        let mut stderr = std::io::stderr();
        // A lost prompt does not stop the read.
        match write!(stderr, "{prompt}").and_then(|()| stderr.flush()) {
            Ok(()) | Err(_) => {}
        }
        let read = read_without_echo(&mut stdin.lock());
        match writeln!(stderr) {
            Ok(()) | Err(_) => {}
        }
        read
    } else {
        read_line(&mut stdin.lock())
    }
}

/// Reads one line, without its line ending.
///
/// # Errors
///
/// As [`read_secret`].
pub(crate) fn read_line(input: &mut impl Read) -> Result<SecretInput, Error> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_SECRET + 2));
    let mut byte = [0_u8; 1];
    loop {
        let read = input
            .read(&mut byte)
            .map_err(|error| cli_err!(Terminal, "stdin cannot be read", error))?;
        match (read, byte) {
            (0, _) if bytes.is_empty() => return Err(cli_err!(Usage, "no input on stdin")),
            (0, _) | (_, [b'\n']) => break,
            (_, [other]) => push(&mut bytes, other)?,
        }
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(SecretInput(bytes))
}

/// Raw-mode read with simple line editing: backspace, Ctrl-C, Ctrl-U.
fn read_without_echo(input: &mut impl Read) -> Result<SecretInput, Error> {
    let _raw = RawMode::enter()?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_SECRET + 2));
    let mut byte = [0_u8; 1];
    loop {
        let read = input
            .read(&mut byte)
            .map_err(|error| cli_err!(Terminal, "terminal cannot be read", error))?;
        match (read, byte) {
            (0, _) | (_, [b'\r' | b'\n']) => break,
            (_, [0x03]) => return Err(cli_err!(Interrupted, "interrupted")),
            (_, [0x7f | 0x08]) => {
                bytes.pop();
            }
            (_, [0x15]) => bytes.clear(),
            (_, [other]) => push(&mut bytes, other)?,
        }
    }
    Ok(SecretInput(bytes))
}

fn push(bytes: &mut Vec<u8>, byte: u8) -> Result<(), Error> {
    if bytes.len() >= MAX_SECRET {
        return Err(cli_err!(Usage, "input is too long"));
    }
    bytes.push(byte);
    Ok(())
}

/// Raw mode without the UI's other modes; restored on drop.
struct RawMode;

impl RawMode {
    fn enter() -> Result<Self, Error> {
        crossterm::terminal::enable_raw_mode()
            .map_err(|error| cli_err!(Terminal, "cannot disable terminal echo", error))?;
        Ok(Self)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // Drop cannot report; the shell's own reset is the fallback.
        match crossterm::terminal::disable_raw_mode() {
            Ok(()) | Err(_) => {}
        }
    }
}
