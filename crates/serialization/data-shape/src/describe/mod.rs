//! The two entry points.
use crate::prelude::*;
use crate::{budget::Limits, text, value};

/// Describes a text in at most [`Mode::max_bytes`].
///
/// `cancelled` is asked before the first work and then at least every
/// [`CHECK_INTERVAL`](crate::CHECK_INTERVAL) units, each a byte read or part of a value visited.
/// The call blocks on CPU work only; run it off async threads.
///
/// # Errors
///
/// Returns [`ErrorKind::Cancelled`] once `cancelled` returns true. Nothing else can fail, and no
/// state is left behind.
pub fn describe_text(
    text: &str,
    mode: Mode,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Description, Error> {
    text_within(text, mode, Limits::default(), cancelled)
}

/// Describes a structured value in at most [`Mode::max_bytes`].
///
/// Long texts directly in an outer dict, such as command output, are described after its fields.
/// Values are only borrowed. Cancellation and blocking are as for [`describe_text`]; a slow
/// [`ValueRef`] implementation makes the time between two checks longer.
///
/// # Errors
///
/// Returns [`ErrorKind::Cancelled`] once `cancelled` returns true. Nothing else can fail, and no
/// state is left behind.
pub fn describe_value<'v, V: ValueRef<'v>>(
    value: V,
    mode: Mode,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Description, Error> {
    value_within(value, mode, Limits::default(), cancelled)
}

pub(crate) fn text_within(
    text: &str,
    mode: Mode,
    limits: Limits,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Description, Error> {
    let mut meter = Meter::new(limits, cancelled);
    meter.charge(1)?;
    let (out, sampled) = text::describe(text, mode, mode.max_bytes(), &mut meter)?;
    Ok(Description::new(out, sampled, meter.work, mode))
}

pub(crate) fn value_within<'v, V: ValueRef<'v>>(
    value: V,
    mode: Mode,
    limits: Limits,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Description, Error> {
    let mut meter = Meter::new(limits, cancelled);
    meter.charge(1)?;
    let (out, sampled) = value::describe(value, mode, mode.max_bytes(), &mut meter)?;
    Ok(Description::new(out, sampled, meter.work, mode))
}
