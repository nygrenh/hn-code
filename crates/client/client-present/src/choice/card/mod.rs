//! The question as every client shows it: its text, both answers and where it stands.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{ProfileId, ServerAddress, SessionId, SummaryChoiceId};
use client_state::view::{
    ActionOutcome, ChoiceEnd, ChoiceEvidence, ChoiceQuestion, ChoiceStanding, ChoiceWork, Fetch,
    IntentFailure, IntentReply, ModelUnusable, MutationKind, PendingState, PendingView, Q,
    QueueView, ReadRequest, Remote, SessionView, SummaryChoiceView, SummaryCost, SummaryForecast,
    SummaryMethod, SummaryWriter, Target, WriterOutlook, format_usd,
};

use crate::tokens;

use super::instead::goes_to_old;

/// The question that waits in a session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceCard {
    /// Its id.
    pub id: SummaryChoiceId,
    /// What it is about, once it is known.
    pub question: Option<ChoiceQuestion>,
    /// Where it stands.
    pub step: ChoiceStep,
    /// Why the last answer, change or removal of this client did not work.
    pub problem: Option<Wording>,
    /// What waits for the answer, once it was read.
    pub work: Option<ChoiceWork>,
}

/// What can be done about a question now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChoiceStep {
    /// What each answer means is being read.
    Reading,
    /// It could not be read; it can be tried again.
    Unreadable(IntentFailure),
    /// It waits for one of these, the previous model first. None is preselected.
    Ask(Box<[ChoiceAnswer; 2]>),
    /// An answer, a change or a removal of this client is on its way.
    Sending(&'static str),
    /// The master took an answer, a change or a removal.
    Taken(&'static str),
    /// It ended, and the session does not show it yet.
    Ended(ChoiceEnd),
}

/// One of the two answers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceAnswer {
    /// The answer to send.
    pub writer: SummaryWriter,
    /// The model and which of the two it is.
    pub label: String,
    /// Where the conversation goes, how, and the most that can cost; or why not.
    pub lines: Vec<String>,
    /// Whether it can be chosen now.
    pub usable: bool,
    /// Whether the model works at all, also when it cannot write the summary.
    pub reachable: bool,
}

/// This client's newest action on one thing.
#[derive(Clone, Copy, Debug, Default)]
pub struct ActionNews<'a> {
    /// While it is on its way.
    pub pending: Option<&'a PendingView>,
    /// Once it ended.
    pub outcome: Option<&'a ActionOutcome>,
}

impl ActionNews<'_> {
    pub(super) fn of(self, kind: MutationKind) -> Self {
        Self {
            pending: self.pending.filter(|pending| pending.kind == kind),
            outcome: self.outcome.filter(|outcome| outcome.kind == kind),
        }
    }

    /// Whether this action tells the user how the question ended, now or soon.
    pub(super) fn settles(self) -> bool {
        self.pending.is_some()
            || self.outcome.is_some_and(|outcome| {
                matches!(outcome.result, Ok(()) | Err(IntentFailure::ChoiceClosed(_)))
            })
    }
}

/// What an answer to `choice` is about, to look it up among this client's actions.
pub const fn choice_target(session: Q<SessionId>, choice: SummaryChoiceId) -> Target {
    Target::SummaryChoice(Q::new(session.master(), choice))
}

/// The question that waits in `view`. `queue` holds the waiting work, `remote` looks up reads and
/// `news` this client's actions.
pub fn choice_card<'a>(
    view: &SessionView,
    queue: Option<&QueueView>,
    remote: impl Fn(&ReadRequest) -> Remote<Arc<IntentReply>>,
    news: impl Fn(Target) -> ActionNews<'a>,
) -> Option<ChoiceCard> {
    let id = super::choice_open(view)?;
    let session = view.session;
    let held = remote(&ReadRequest::ReadSummaryChoice {
        session,
        choice: id,
    });
    let read = match held.value.as_deref() {
        // An answer about another question says nothing about this one.
        Some(IntentReply::SummaryChoice(read)) if read.question.id == id => Some(read.as_ref()),
        _ => None,
    };
    let recorded = view.choices.get(id).map(|choice| &choice.question);
    let question = recorded.or(read.map(|read| &read.question)).cloned();
    let answer = news(choice_target(session, id)).of(MutationKind::RespondSummaryChoice);
    let waiting = question
        .as_ref()
        .map_or_else(ActionNews::default, |question| {
            news(Target::Queue(Q::new(session.master(), question.item)))
        });
    let removal = waiting.of(MutationKind::CancelQueueItem);
    let change = waiting.of(MutationKind::SetQueueItemOptions);
    let work = read.and_then(work);
    let changed = question
        .as_ref()
        .is_some_and(|question| goes_to_old(question, queue));
    let mut step = step(work, answer, removal, change, read, held.fetch);
    let undecided = matches!(
        step,
        ChoiceStep::Ask(_) | ChoiceStep::Reading | ChoiceStep::Unreadable(_)
    );
    if changed && undecided {
        step = ChoiceStep::Taken("The previous model answers this message");
    }
    let problem = [answer, removal, change].into_iter().find_map(problem);
    Some(ChoiceCard {
        id,
        question,
        step,
        problem: problem.or_else(|| conflict(change)),
        work,
    })
}

fn step(
    work: Option<ChoiceWork>,
    answer: ActionNews<'_>,
    removal: ActionNews<'_>,
    change: ActionNews<'_>,
    read: Option<&SummaryChoiceView>,
    fetch: Fetch,
) -> ChoiceStep {
    if let Some(pending) = answer.pending {
        return ChoiceStep::Sending(crate::plan_sending(&pending.state));
    }
    if let Some(pending) = removal.pending {
        return ChoiceStep::Sending(removing(work, &pending.state));
    }
    // A change that lost against a newer one leaves the question open.
    if let Some(pending) = change.pending.filter(|it| !conflicts(it)) {
        return ChoiceStep::Sending(changing(&pending.state));
    }
    match answer.outcome.map(|outcome| &outcome.result) {
        Some(Ok(())) => return ChoiceStep::Taken("Answer received"),
        Some(Err(IntentFailure::ChoiceClosed(end))) => return ChoiceStep::Ended(*end),
        Some(Err(_)) | None => {}
    }
    if removal
        .outcome
        .is_some_and(|outcome| outcome.result.is_ok())
    {
        return ChoiceStep::Taken(match work {
            Some(ChoiceWork::Summary) => "Request removed",
            Some(ChoiceWork::Message) => "Message removed",
            None | Some(ChoiceWork::Unknown(_)) => "Removed from the queue",
        });
    }
    match (read, fetch) {
        // Older costs would not hold any more, so a failed read hides them.
        (_, Fetch::Failed(failure)) => ChoiceStep::Unreadable(failure),
        (Some(read), Fetch::Idle | Fetch::InFlight) => standing(read),
        (None, Fetch::Idle | Fetch::InFlight) => ChoiceStep::Reading,
    }
}

const fn work(read: &SummaryChoiceView) -> Option<ChoiceWork> {
    match read.standing {
        ChoiceStanding::Open { work, .. } => Some(work),
        ChoiceStanding::Closed(_) => None,
    }
}

fn standing(read: &SummaryChoiceView) -> ChoiceStep {
    match &read.standing {
        ChoiceStanding::Closed(end) => ChoiceStep::Ended(*end),
        ChoiceStanding::Open { old, new, .. } => ChoiceStep::Ask(Box::new([
            choice_answer(&read.question, SummaryWriter::Old, old),
            choice_answer(&read.question, SummaryWriter::New, new),
        ])),
    }
}

const fn conflicts(pending: &PendingView) -> bool {
    matches!(pending.state, PendingState::Conflict(_))
}

/// Why this client's change was not made, when a newer one came first.
fn conflict(change: ActionNews<'_>) -> Option<Wording> {
    let pending = change.pending.filter(|it| conflicts(it))?;
    let label = Wording::label(changing(&pending.state));
    Some(label.with_detail("The message was changed meanwhile. Choose again."))
}

const fn changing(state: &PendingState) -> &'static str {
    match state {
        PendingState::InFlight => "Changing the message",
        PendingState::Queued => "Change waiting to send",
        PendingState::Uncertain => "Waiting for confirmation",
        PendingState::Conflict(_) => "The change conflicts with a newer one",
    }
}

const fn removing(work: Option<ChoiceWork>, state: &PendingState) -> &'static str {
    match state {
        PendingState::InFlight => match work {
            Some(ChoiceWork::Summary) => "Removing the request",
            Some(ChoiceWork::Message) => "Removing the message",
            None | Some(ChoiceWork::Unknown(_)) => "Removing it from the queue",
        },
        PendingState::Queued => "Removal waiting to send",
        PendingState::Uncertain => "Waiting for confirmation",
        PendingState::Conflict(_) => "The removal conflicts with a newer change",
    }
}

fn problem(news: ActionNews<'_>) -> Option<Wording> {
    let failure = news.outcome?.result.as_ref().err()?;
    // The step tells how a closed question ended.
    (!matches!(failure, IntentFailure::ChoiceClosed(_))).then(|| crate::failure(failure, None))
}

impl ChoiceCard {
    /// A question as it was just read.
    pub fn of(read: &SummaryChoiceView) -> Self {
        Self {
            id: read.question.id,
            question: Some(read.question.clone()),
            step: standing(read),
            problem: None,
            work: work(read),
        }
    }

    /// Why there is a question.
    pub fn title(&self) -> String {
        self.question.as_ref().map_or_else(
            || super::choice_waiting().to_owned(),
            |question| super::choice_reason(&question.new.model),
        )
    }

    /// Both sizes and what has to happen.
    pub fn size(&self) -> Option<String> {
        self.question.as_ref().map(choice_size)
    }

    /// Both answers, while they can be given.
    pub fn answers(&self) -> &[ChoiceAnswer] {
        match &self.step {
            ChoiceStep::Ask(answers) => answers.as_slice(),
            _ => &[],
        }
    }

    /// Hides the buttons from the moment an answer is given, until more is known.
    pub fn answering(&mut self) {
        self.step = ChoiceStep::Sending(crate::plan_sending(&PendingState::InFlight));
    }

    /// The same for taking the waiting work back.
    pub fn removing(&mut self) {
        self.step = ChoiceStep::Sending(removing(self.work, &PendingState::InFlight));
    }

    /// The same for [`Self::old_model_instead`].
    pub fn changing(&mut self) {
        self.step = ChoiceStep::Sending(changing(&PendingState::InFlight));
    }

    /// What happens to the waiting work until then.
    pub const fn unsent(&self) -> &'static str {
        match self.work {
            Some(ChoiceWork::Summary) => "Your request is waiting and has not been sent.",
            Some(ChoiceWork::Message) => "Your message is waiting and has not been sent.",
            None | Some(ChoiceWork::Unknown(_)) => "Nothing has been sent yet.",
        }
    }

    /// The action that takes the waiting work back.
    pub const fn remove_label(&self) -> &'static str {
        match self.work {
            Some(ChoiceWork::Summary) => "Remove the request",
            Some(ChoiceWork::Message) => "Remove the message",
            None | Some(ChoiceWork::Unknown(_)) => "Remove it from the queue",
        }
    }

    /// The action that has the previous model answer this message, which needs no summary: its
    /// profile, for the overrides of the queued item, and the label. Only for a message, and
    /// only while that model can be used.
    pub fn old_model_instead(&self) -> Option<(ProfileId, String)> {
        let mut answers = self.answers().iter();
        let old = answers.find(|answer| answer.writer == SummaryWriter::Old)?;
        let model = &self.question.as_ref()?.old;
        let offered = self.work == Some(ChoiceWork::Message) && old.reachable;
        offered.then(|| {
            let label = format!("Use {} for this message instead", model.model);
            (model.profile, label)
        })
    }

    /// The answer `writer`, when it can be chosen now.
    pub fn usable(&self, writer: SummaryWriter) -> Option<&ChoiceAnswer> {
        let mut answers = self.answers().iter();
        answers.find(|answer| answer.writer == writer && answer.usable)
    }

    /// Whether the waiting request can be removed now.
    pub const fn removable(&self) -> bool {
        self.question.is_some()
            && matches!(
                self.step,
                ChoiceStep::Reading | ChoiceStep::Unreadable(_) | ChoiceStep::Ask(_)
            )
    }

    /// Whether reading it again may help: it failed, or a model may have been repaired since.
    pub fn rereadable(&self) -> bool {
        matches!(self.step, ChoiceStep::Unreadable(_))
            || self.answers().iter().any(|answer| !answer.usable)
    }

    /// The state in words, when there is nothing to choose from. `other` names the device that
    /// answered, when it is not this one.
    pub fn state(&self, other: Option<&str>) -> Option<String> {
        Some(match &self.step {
            ChoiceStep::Ask(_) => return None,
            ChoiceStep::Reading => String::from("Reading what each answer would send"),
            ChoiceStep::Unreadable(failure) => {
                let why = crate::failure(failure, None).headline(Case::Lower);
                format!("The answers could not be read: {why}")
            }
            ChoiceStep::Sending(text) | ChoiceStep::Taken(text) => (*text).to_owned(),
            ChoiceStep::Ended(end) => super::choice_ended(*end, self.question.as_ref(), other),
        })
    }
}

/// This client's answer was recorded.
pub fn choice_taken(writer: SummaryWriter, question: &ChoiceQuestion) -> String {
    let model = question.model(writer);
    let model = model.map_or("The chosen model", |model| model.model.as_str());
    format!("{model} writes the summary")
}

/// Asks for one of the two answers.
pub const fn choice_ask() -> &'static str {
    "Which model should write the summary?"
}

/// The action that reads the answers again.
pub const fn choice_reread() -> &'static str {
    "Check again"
}

/// Both sizes of `question`, as far as they are known.
pub fn choice_size(question: &ChoiceQuestion) -> String {
    let conversation = tokens(question.conversation_tokens);
    let limit = tokens(question.limit_tokens);
    let size = format!("It is about {conversation} tokens.");
    let why = match question.evidence {
        // The size this model claims to read turned out wrong.
        ChoiceEvidence::Refused if question.conversation_tokens <= question.limit_tokens => {
            format!("This model should read {limit}, but refused it as too long.")
        }
        ChoiceEvidence::Refused => {
            format!("This model can read {limit} and refused it as too long.")
        }
        ChoiceEvidence::Estimated | ChoiceEvidence::Unknown(_) => {
            format!("This model can read {limit}.")
        }
    };
    format!("{size} {why} It must be summarised first.")
}

/// What the answer `writer` means now.
pub fn choice_answer(
    question: &ChoiceQuestion,
    writer: SummaryWriter,
    outlook: &WriterOutlook,
) -> ChoiceAnswer {
    let model = question.model(writer).map_or("", |it| it.model.as_str());
    let label = match writer {
        SummaryWriter::Old => format!("{model} (previous model)"),
        SummaryWriter::New => format!("{model} (new model)"),
        SummaryWriter::Unknown(_) => model.to_owned(),
    };
    let lines = match outlook {
        WriterOutlook::Ready { server, forecast } => ready(writer, server, forecast),
        WriterOutlook::TooLong { .. } => vec![format!(
            "{model} cannot write it: the conversation is too long for it, even in parts."
        )],
        WriterOutlook::Unusable(why) => {
            vec![format!("{model} cannot be used: {}.", unusable(why))]
        }
    };
    ChoiceAnswer {
        writer,
        label,
        lines,
        usable: matches!(outlook, WriterOutlook::Ready { .. }),
        reachable: !matches!(outlook, WriterOutlook::Unusable(_)),
    }
}

fn ready(writer: SummaryWriter, server: &ServerAddress, forecast: &SummaryForecast) -> Vec<String> {
    let input = tokens(forecast.input_tokens);
    let server = place(server);
    let sends = if forecast.requests > 1 {
        format!(
            "Sends the conversation in about {} parts to {server}, about {input} tokens in all.",
            forecast.requests
        )
    } else {
        format!("Sends about {input} tokens to {server}.")
    };
    let transcript = forecast.method == SummaryMethod::Transcript;
    let cost = match forecast.cost {
        SummaryCost::Unknown => String::from("The price is not known."),
        SummaryCost::NoCharge => String::from("There is no provider charge."),
        SummaryCost::UpTo(cost) if cost.pico() == 0 => {
            String::from("Costs nothing by the listed price.")
        }
        // Only the model that read it last can have it cached, and only as it was sent before.
        SummaryCost::UpTo(cost) if writer == SummaryWriter::Old && !transcript => format!(
            "Costs up to about {}, less if the provider still has it cached.",
            format_usd(cost)
        ),
        SummaryCost::UpTo(cost) => format!("Costs up to about {}.", format_usd(cost)),
    };
    let mut lines = vec![sends, cost];
    let reads = match forecast.method {
        SummaryMethod::Whole => Some("Reads everything at once."),
        SummaryMethod::ToAnchor => Some(
            "Reads all of it up to the newest messages, which the new model gets word for word.",
        ),
        SummaryMethod::Transcript => Some("Long results are shortened, so details may be lost."),
        SummaryMethod::Unknown(_) => None,
    };
    lines.extend(reads.map(str::to_owned));
    lines
}

/// `openrouter.ai`, `localhost:8080`.
fn place(server: &ServerAddress) -> &str {
    let address = server.as_str();
    address
        .split_once("://")
        .map_or(address, |(_scheme, place)| place)
}

fn unusable(why: &ModelUnusable) -> String {
    match why {
        ModelUnusable::ProfileRemoved => String::from("its profile was removed"),
        ModelUnusable::SecretMissing => String::from("its API key is missing"),
        ModelUnusable::OtherModel(model) => format!("its profile now uses {model}"),
        ModelUnusable::InvalidProfile => String::from("the settings of its profile do not work"),
    }
}
