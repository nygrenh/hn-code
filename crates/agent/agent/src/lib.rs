#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, agent_err { Internal });

pub mod prelude;

pub mod re_exports;
