use crate::prelude::*;

use frame_protocol::{Message, Value};
use monty_types::{MontyException, PrintWriterCallback};
use std::{
    borrow::Cow,
    io::{Read, Write},
};

use crate::{values, wire::Wire};

pub(super) struct Output {
    text: String,
    remaining: usize,
    latched: bool,
    failure: Option<Error>,
}

impl Output {
    pub(super) const fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            remaining: limit,
            latched: false,
            failure: None,
        }
    }

    pub(super) const fn latched(&self) -> bool {
        self.latched
    }

    fn append(&mut self, text: &str) -> Result<(), MontyException> {
        if self.latched {
            return Err(super::exception("script output limit exceeded"));
        }
        let Some(remaining) = self.remaining.checked_sub(text.len().max(1)) else {
            self.latched = true;
            return Err(super::exception("script output limit exceeded"));
        };
        self.remaining = remaining;
        self.text.push_str(text);
        Ok(())
    }

    pub(super) fn flush(&mut self, wire: &mut Wire<impl Read, impl Write>) -> Result<(), Error> {
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        let text = std::mem::take(&mut self.text);
        send(wire, &text, false)
    }

    pub(super) fn final_value(
        &mut self,
        wire: &mut Wire<impl Read, impl Write>,
        value: &Value,
    ) -> Result<(), Error> {
        let text = match value {
            Value::String(text) => text.clone(),
            _ => String::from_utf8(values::json(value)?)
                .map_err(|error| host_err!(Value, "invalid result encoding", error))?,
        };
        if self.append(&text).is_err() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.text);
        send(wire, &text, true)
    }
}

impl Output {
    pub(super) fn callback<'a, R: Read, W: Write>(
        &'a mut self,
        wire: &'a mut Wire<R, W>,
    ) -> Callback<'a, R, W> {
        Callback { output: self, wire }
    }
}

pub(super) struct Callback<'a, R, W> {
    output: &'a mut Output,
    wire: &'a mut Wire<R, W>,
}

impl<R: Read, W: Write> Callback<'_, R, W> {
    fn append(&mut self, text: &str) -> Result<(), MontyException> {
        self.output.append(text)?;
        if self.output.text.len() >= 4096
            && let Err(error) = self.output.flush(self.wire)
        {
            self.output.failure = Some(error);
            self.output.latched = true;
            return Err(super::exception("helper output transfer failed"));
        }
        Ok(())
    }
}

impl<R: Read, W: Write> PrintWriterCallback for Callback<'_, R, W> {
    fn stdout_write(&mut self, output: Cow<'_, str>) -> Result<(), MontyException> {
        self.append(&output)
    }
    fn stdout_push(&mut self, end: char) -> Result<(), MontyException> {
        self.append(end.encode_utf8(&mut [0; 4]))
    }
}

fn send(
    wire: &mut Wire<impl Read, impl Write>,
    mut text: &str,
    final_value: bool,
) -> Result<(), Error> {
    while !text.is_empty() {
        let end = text.floor_char_boundary(4096);
        let (chunk, remaining) = text.split_at(end);
        wire.send(Message::Print {
            bytes: chunk.as_bytes().to_vec(),
            final_value,
        })?;
        text = remaining;
    }
    Ok(())
}
