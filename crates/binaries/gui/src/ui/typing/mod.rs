//! Reports the keys a focused field used, which the key subscription leaves out.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::advanced::layout::Layout;
use iced::advanced::{Clipboard, Shell};
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Event, Rectangle, mouse};

use crate::app::Message;
use crate::logo::LogoMsg;

use super::host::{Custom, Kids, host};

struct Typing;

/// `content`, telling the logo about typing in any of its fields.
pub(crate) fn typing<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    host(Typing, vec![content.into()])
}

impl Custom<Message> for Typing {
    type State = ();

    fn state(&self) {}

    fn update(
        &mut self,
        (): &mut (),
        mut children: Kids<'_, '_, Message>,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some(mut child) = children.get(0) {
            child.update(event, layout, cursor, renderer, clipboard, shell, viewport);
        }
        // Published with the field's own message, so both cost one rebuild.
        if let Event::Keyboard(key @ keyboard::Event::KeyPressed { key: pressed, .. }) = event
            && matches!(
                pressed.as_ref(),
                Key::Character(_) | Key::Named(Named::Space | Named::Backspace | Named::Delete)
            )
            && shell.is_event_captured()
            && !crate::app::relevant_key(key, shell.event_status())
        {
            shell.publish(Message::Logo(LogoMsg::Typed));
        }
    }
}
