//! A vt100-backed terminal for the renderer.
use std::cell::RefCell;
use std::rc::Rc;

use hn_code_tui_inline::{Error, TermSize, TerminalBackend};

/// Clears scrollback; vt100 ignores it, so the harness emulates it.
const CLEAR_SCROLLBACK: &[u8] = b"\x1b[3J";
/// vt100 keeps at most this many rows; the harness keeps its own copy.
const SCROLLBACK: usize = 100_000;

/// An in-memory terminal shared between the test and the renderer.
///
/// vt100 0.15 cannot show scrollback deeper than the screen height, so rows
/// scrolled off the top are copied out after every line feed.
#[derive(Clone)]
pub struct Vt {
    parser: Rc<RefCell<vt100::Parser>>,
    scrolled: Rc<RefCell<Vec<String>>>,
    writes: Rc<RefCell<usize>>,
    fail: Rc<RefCell<bool>>,
    /// Bells rung by parsers replaced on a scrollback clear.
    bells: Rc<RefCell<usize>>,
}

impl Vt {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: Rc::new(RefCell::new(vt100::Parser::new(rows, cols, SCROLLBACK))),
            scrolled: Rc::new(RefCell::new(Vec::new())),
            writes: Rc::new(RefCell::new(0)),
            fail: Rc::new(RefCell::new(false)),
            bells: Rc::new(RefCell::new(0)),
        }
    }

    /// Audible bells the terminal received.
    pub fn bells(&self) -> usize {
        *self.bells.borrow() + self.parser.borrow().screen().audible_bell_count()
    }

    /// Output that was on the terminal before the UI started.
    pub fn feed(&self, bytes: &[u8]) {
        self.process(bytes);
    }

    pub fn set_failing(&self, fail: bool) {
        *self.fail.borrow_mut() = fail;
    }

    pub fn writes(&self) -> usize {
        *self.writes.borrow()
    }

    pub fn size(&self) -> TermSize {
        let (rows, cols) = self.parser.borrow().screen().size();
        TermSize::new(cols, rows)
    }

    /// Resizes like xterm: a shrinking height scrolls rows above the cursor into
    /// scrollback so the cursor's row survives; widths never reflow.
    pub fn resize(&self, rows: u16, cols: u16) {
        let (old_rows, _) = self.parser.borrow().screen().size();
        let (cursor_row, cursor_col) = self.cursor();
        if rows < old_rows && cursor_row >= rows {
            let scroll = cursor_row + 1 - rows;
            self.process(format!("\x1b[{old_rows};1H").as_bytes());
            self.process("\n".repeat(usize::from(scroll)).as_bytes());
            self.process(
                format!("\x1b[{};{}H", cursor_row - scroll + 1, cursor_col + 1).as_bytes(),
            );
        }
        self.parser.borrow_mut().set_size(rows, cols);
    }

    /// Visible rows, right-trimmed.
    pub fn screen(&self) -> Vec<String> {
        let parser = self.parser.borrow();
        let (_, cols) = parser.screen().size();
        parser
            .screen()
            .rows(0, cols)
            .map(|row| row.trim_end().to_owned())
            .collect()
    }

    /// Scrollback then screen, right-trimmed, without trailing blank rows.
    pub fn all(&self) -> Vec<String> {
        let mut out = self.scrolled.borrow().clone();
        out.extend(self.screen());
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    }

    pub fn cursor(&self) -> (u16, u16) {
        self.parser.borrow().screen().cursor_position()
    }

    pub fn cursor_hidden(&self) -> bool {
        self.parser.borrow().screen().hide_cursor()
    }

    /// The cell at row/column of the visible screen.
    pub fn cell(&self, row: u16, col: u16) -> String {
        self.parser
            .borrow()
            .screen()
            .cell(row, col)
            .map(vt100::Cell::contents)
            .unwrap_or_default()
    }

    fn process(&self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some(at) = find(rest, CLEAR_SCROLLBACK) {
            let (head, tail) = rest.split_at(at);
            self.process_lines(head);
            self.scrolled.borrow_mut().clear();
            let mut parser = self.parser.borrow_mut();
            let (rows, cols) = parser.screen().size();
            let (row, col) = parser.screen().cursor_position();
            *self.bells.borrow_mut() += parser.screen().audible_bell_count();
            *parser = vt100::Parser::new(rows, cols, SCROLLBACK);
            parser.process(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
            rest = &tail[CLEAR_SCROLLBACK.len()..];
        }
        self.process_lines(rest);
    }

    /// Feeds bytes one line feed at a time, copying out each row that scrolls off.
    fn process_lines(&self, bytes: &[u8]) {
        for chunk in bytes.split_inclusive(|byte| *byte == b'\n') {
            let mut parser = self.parser.borrow_mut();
            let before = depth(&mut parser);
            parser.process(chunk);
            if depth(&mut parser) > before {
                let (_, cols) = parser.screen().size();
                parser.set_scrollback(1);
                let row = parser.screen().rows(0, cols).next().unwrap_or_default();
                parser.set_scrollback(0);
                self.scrolled.borrow_mut().push(row.trim_end().to_owned());
            }
        }
    }
}

impl TerminalBackend for Vt {
    fn size(&self) -> Result<TermSize, Error> {
        Ok(Vt::size(self))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if *self.fail.borrow() {
            return Err(Error::backend(std::io::Error::other(
                "injected write failure",
            )));
        }
        *self.writes.borrow_mut() += 1;
        self.process(bytes);
        Ok(())
    }
}

fn depth(parser: &mut vt100::Parser) -> usize {
    parser.set_scrollback(usize::MAX);
    let depth = parser.screen().scrollback();
    parser.set_scrollback(0);
    depth
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
