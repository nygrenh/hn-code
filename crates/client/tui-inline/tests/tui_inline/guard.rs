//! The terminal guard restores modes on every exit path.
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use hn_code_tui_inline::{Error, ErrorKind, TerminalGuard, TerminalModes};

#[derive(Clone, Default)]
struct Recorder {
    log: Rc<RefCell<Vec<&'static str>>>,
    fail_enter: bool,
    fail_restore: bool,
}

impl Recorder {
    fn log(&self) -> Vec<&'static str> {
        self.log.borrow().clone()
    }
}

impl TerminalModes for Recorder {
    fn enter(&mut self) -> Result<(), Error> {
        if self.fail_enter {
            return Err(Error::backend(std::io::Error::other("no tty")));
        }
        self.log.borrow_mut().push("enter");
        Ok(())
    }

    fn restore(&mut self) -> Result<(), Error> {
        self.log.borrow_mut().push("restore");
        if self.fail_restore {
            return Err(Error::backend(std::io::Error::other("gone")));
        }
        Ok(())
    }
}

#[test]
fn dropping_the_guard_restores_once() {
    let modes = Recorder::default();
    let guard = TerminalGuard::new(modes.clone()).unwrap();
    drop(guard);
    assert_eq!(modes.log(), ["enter", "restore"]);
}

#[test]
fn explicit_restore_reports_failure_and_drop_does_not_retry() {
    let modes = Recorder {
        fail_restore: true,
        ..Recorder::default()
    };
    let guard = TerminalGuard::new(modes.clone()).unwrap();
    let error = guard.restore().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(modes.log(), ["enter", "restore"]);
}

#[test]
fn a_panic_while_guarded_still_restores() {
    let modes = Recorder::default();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _guard = TerminalGuard::new(modes.clone()).unwrap();
        panic!("render failed");
    }));
    assert!(result.is_err());
    assert_eq!(modes.log(), ["enter", "restore"]);
}

#[test]
fn a_failed_enter_creates_no_guard() {
    let modes = Recorder {
        fail_enter: true,
        ..Recorder::default()
    };
    let error = TerminalGuard::new(modes.clone()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Io);
    assert!(modes.log().is_empty());
}

#[test]
fn an_error_path_drops_the_guard_and_restores() {
    fn run(modes: Recorder) -> Result<(), Error> {
        let _guard = TerminalGuard::new(modes)?;
        Err(Error::backend(std::io::Error::other("stream ended")))
    }
    let modes = Recorder::default();
    assert!(run(modes.clone()).is_err());
    assert_eq!(modes.log(), ["enter", "restore"]);
}
