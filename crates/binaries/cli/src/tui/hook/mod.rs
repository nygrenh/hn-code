//! The panic hook that gives the terminal back before the panic message prints.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Chains a hook that runs `restore` before the previous hook. Process-global:
/// call it once, before the terminal leaves cooked mode.
pub(crate) fn install(restore: fn()) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
}

/// Restores the process's terminal; failures cannot be reported from a hook.
pub(crate) fn restore_terminal() {
    match tui_inline::restore_terminal() {
        Ok(()) | Err(_) => {}
    }
}
