//! The question which model writes a summary in the inline UI: keys, states and notices.
use crate::prelude::*;

use client_present::{ChoiceCard, ChoiceStep, EndedQuestion};
use client_state::re_exports::{
    DeviceId, ItemId, ProfileId, ServerAddress, SummaryChoiceId, TurnId,
};
use client_state::view::{
    Actor, ChoiceEnd, ChoiceEvidence, ChoiceModelView, ChoiceQuestion, ChoiceStanding, ChoiceWork,
    Delivery, ModelUnusable, SummaryChoiceView, SummaryCost, SummaryForecast, SummaryMethod,
    SummaryWriter, WithdrawnReason, WriterOutlook,
};
use tui_inline::ComposerKey;

use super::history::{step, terminal};
use crate::tui::actions::choice::ended_text;
use crate::tui::render::{QuestionShown, RenderMsg, Shown, UiEvent, apply, question_prompt};

const CHOICE: SummaryChoiceId = SummaryChoiceId::from_bytes([1; 16]);
const REQUEST: ItemId = ItemId::from_bytes([2; 16]);

fn ready() -> WriterOutlook {
    WriterOutlook::Ready {
        server: ServerAddress::of_url("https://openrouter.ai").unwrap(),
        forecast: SummaryForecast {
            method: SummaryMethod::Whole,
            requests: 1,
            input_tokens: 210_000,
            output_tokens: 4_000,
            cost: SummaryCost::Unknown,
        },
    }
}

fn question() -> ChoiceQuestion {
    let model = |byte, model: &str| ChoiceModelView {
        profile: ProfileId::from_bytes([byte; 16]),
        provider_kind: String::from("openrouter"),
        model: model.to_owned(),
    };
    ChoiceQuestion {
        id: CHOICE,
        item: REQUEST,
        leaf: TurnId::from_bytes([3; 16]),
        old: model(1, "large"),
        new: model(2, "small"),
        conversation_tokens: 210_000,
        limit_tokens: 28_000,
        evidence: ChoiceEvidence::Estimated,
    }
}

fn card(old: WriterOutlook) -> ChoiceCard {
    ChoiceCard::of(&SummaryChoiceView {
        question: question(),
        standing: ChoiceStanding::Open {
            work: ChoiceWork::Message,
            old,
            new: ready(),
        },
    })
}

fn message(card: ChoiceCard) -> RenderMsg {
    RenderMsg::Choice(Some(Box::new(QuestionShown { card, other: None })))
}

fn key(ch: char) -> RenderMsg {
    RenderMsg::Key(ComposerKey::Char(ch))
}

#[test]
fn each_key_does_one_thing_and_only_once() {
    for pressed in ['o', 'n', 'k', 'd'] {
        let mut terminal = terminal();
        let mut shown = Shown::default();
        let mut send = |message| step(&mut terminal, &mut shown, message);
        assert!(send(message(card(ready()))).is_none());
        for other in ['x', 'r', ' '] {
            assert!(send(key(other)).is_none(), "{other} is no answer");
        }
        assert!(send(RenderMsg::Submit(Delivery::NextTurn)).is_none());
        match (pressed, send(key(pressed))) {
            ('o', Some(UiEvent::AnswerChoice { choice, writer })) => {
                assert_eq!((choice, writer), (CHOICE, SummaryWriter::Old));
            }
            ('n', Some(UiEvent::AnswerChoice { choice, writer })) => {
                assert_eq!((choice, writer), (CHOICE, SummaryWriter::New));
            }
            ('k', Some(UiEvent::UseOldModel { item, profile })) => {
                assert_eq!((item, profile), (REQUEST, question().old.profile));
            }
            ('d', Some(UiEvent::RemoveRequest(item))) => assert_eq!(item, REQUEST),
            (_, event) => panic!("{pressed}: {event:?}"),
        }
        for again in ['o', 'n', 'k', 'd'] {
            assert!(send(key(again)).is_none(), "one answer only");
        }
        assert!(terminal.composer().is_empty());
    }
}

#[test]
fn a_model_that_cannot_be_used_has_no_key() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let mut send = |message| step(&mut terminal, &mut shown, message);
    let missing = WriterOutlook::Unusable(ModelUnusable::SecretMissing);
    send(message(card(missing)));
    assert!(send(key('o')).is_none() && send(key('k')).is_none());
    assert!(matches!(send(key('r')), Some(UiEvent::RereadChoice)));
    send(message(card(ready())));
    assert!(matches!(send(key('o')), Some(UiEvent::AnswerChoice { .. })));
    // It ended, so the composer has the keys again.
    send(RenderMsg::Choice(None));
    assert!(send(key('o')).is_none());
    assert_eq!(terminal.composer().text(), "o");
}

#[test]
fn an_answer_on_its_way_keeps_the_place_and_offers_nothing() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let mut sent = card(ready());
    sent.answering();
    step(&mut terminal, &mut shown, message(sent));
    for ch in ['o', 'n', 'k', 'd', 'r'] {
        assert!(step(&mut terminal, &mut shown, key(ch)).is_none());
    }
    let title = terminal.choice().map(|choice| choice.question().to_owned());
    assert_eq!(
        title.as_deref(),
        Some("This conversation does not fit small")
    );
}

#[test]
fn ends_from_elsewhere_name_the_device_or_the_reason() {
    let own = DeviceId::from_bytes([1; 32]);
    let text = |end| {
        let question = question();
        ended_text(&EndedQuestion { question, end }, Some(own), &[])
    };
    let answered = ChoiceEnd::Answered {
        writer: SummaryWriter::New,
        by: Actor::Device(DeviceId::from_bytes([2; 32])),
    };
    assert_eq!(
        text(answered),
        "Already answered on another device: small writes the summary."
    );
    assert_eq!(
        text(ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone)),
        "The request that needed this answer is gone."
    );
}

#[test]
fn a_closed_question_shows_only_its_end() {
    let end = ChoiceEnd::Withdrawn(WithdrawnReason::FitsNow);
    let mut card = card(ready());
    card.step = ChoiceStep::Ended(end);
    assert_eq!(
        crate::output::choice_text(&card, None),
        ["The conversation fits the new model now"]
    );
}

#[test]
fn a_message_being_typed_when_the_question_appears_is_no_answer() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    // One batch: the render thread draws the question only after these keys.
    let mut send = |message| apply(&mut terminal, &mut shown, message).unwrap();
    send(key('g'));
    assert!(send(message(card(ready()))).is_none());
    for ch in "o onk".chars() {
        assert!(send(key(ch)).is_none(), "{ch}");
    }
    assert!(send(RenderMsg::Submit(Delivery::NextTurn)).is_none());
    assert_eq!(terminal.composer().text(), "go onk");
    terminal.draw(None).unwrap();
    let answer = apply(&mut terminal, &mut shown, key('o')).unwrap();
    assert!(matches!(answer, Some(UiEvent::AnswerChoice { .. })));
    assert_eq!(terminal.composer().text(), "go onk");
}

#[test]
fn a_request_for_a_summary_has_no_message_for_the_previous_model() {
    let request = |work| {
        ChoiceCard::of(&SummaryChoiceView {
            question: question(),
            standing: ChoiceStanding::Open {
                work,
                old: ready(),
                new: ready(),
            },
        })
    };
    for (work, instead, remove) in [
        (ChoiceWork::Message, true, "remove the message"),
        (ChoiceWork::Summary, false, "remove the request"),
    ] {
        let shown = QuestionShown {
            card: request(work),
            other: None,
        };
        let prompt = format!("{:?}", question_prompt(&shown));
        let offer = prompt.contains("use large for this message instead");
        assert_eq!(offer, instead, "{prompt}");
        assert!(prompt.contains(remove), "{prompt}");
        let mut terminal = terminal();
        let mut state = Shown::default();
        step(&mut terminal, &mut state, message(shown.card));
        let pressed = step(&mut terminal, &mut state, key('k'));
        assert_eq!(pressed.is_some(), instead);
    }
}

#[test]
fn the_change_to_the_previous_model_keeps_the_place_until_the_question_ends() {
    let mut terminal = terminal();
    let mut shown = Shown::default();
    let mut send = |message| step(&mut terminal, &mut shown, message);
    send(message(card(ready())));
    assert!(send(key('k')).is_some());
    let mut taken = card(ready());
    taken.step = ChoiceStep::Taken("The previous model answers this message");
    send(message(taken));
    for ch in ['o', 'n', 'k', 'd', 'r'] {
        assert!(send(key(ch)).is_none(), "{ch}");
    }
    send(RenderMsg::Choice(None));
    assert!(terminal.choice().is_none());
}
