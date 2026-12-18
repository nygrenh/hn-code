//! A panic reaches the log with its message, location and backtrace.
use std::io;
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[test]
fn panic_is_logged_with_message_location_and_backtrace() {
    let capture = Capture::default();
    let _guard = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .finish()
        .set_default();
    hn_code_process_base::install_panic_hook();
    let caught = std::panic::catch_unwind(|| panic!("boom for the log"));
    let _restored = std::panic::take_hook();
    assert!(caught.is_err());
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("panic: boom for the log"), "{log}");
    assert!(log.contains("panic_hook.rs:"), "{log}");
    assert!(log.contains("backtrace"), "{log}");
    assert!(log.contains("panic_is_logged"), "{log}");
}
