//! Loads the blobs the context shows: user messages, scripts, their outputs and replay states.
//! A fixed limit per kind bounds each text.
use crate::prelude::*;

use session::{
    BranchTurn, ContextView, RootText, RootView,
    re_exports::{ArgsContent, BlobDigest, BlobRef, Content, ReplayBody},
};

use agent::{MAX_REPLAY_STATE_BYTES, MAX_TOOL_ARGS_BYTES, MAX_TOOL_PREVIEW_BYTES, ReplayFormat};

use super::ContextLoader;
use crate::{
    BlobTexts, ContextReads,
    context::{MAX_USER_TEXT_BYTES, carries_args, decode_prefix, has_args, is_exact},
};

/// A blob text read earlier: the longest prefix read, and whether it is all.
pub(super) struct Cached {
    text: String,
    complete: bool,
}

/// One blob a turn shows, and how much of it.
struct Wanted {
    blob: BlobRef,
    kind: Kind,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    /// The arguments of a script. Loads whole or not at all.
    Args,
    /// Loads whole or not at all, and only with every script of its round.
    Replay {
        round: u32,
    },
    Message,
    Output,
}

impl Kind {
    const fn limit(self) -> usize {
        match self {
            Self::Args => MAX_TOOL_ARGS_BYTES,
            Self::Replay { .. } => MAX_REPLAY_STATE_BYTES,
            Self::Message => MAX_USER_TEXT_BYTES,
            Self::Output => MAX_TOOL_PREVIEW_BYTES,
        }
    }
}

impl ContextLoader {
    /// Texts of the view's blobs.
    pub(super) async fn blob_texts(
        &mut self,
        reads: &dyn ContextReads,
        view: &ContextView,
        replay: Option<ReplayFormat>,
    ) -> Result<BlobTexts, Error> {
        let mut texts = BlobTexts::new();
        for wanted in view.root.iter().flat_map(root_blobs) {
            self.add(reads, &mut texts, &wanted).await?;
        }
        for turn in &view.turns {
            for wanted in turn_blobs(turn, replay) {
                if let Kind::Replay { round } = wanted.kind
                    && !has_args(turn, round, &texts)
                {
                    continue;
                }
                self.add(reads, &mut texts, &wanted).await?;
            }
        }
        Ok(texts)
    }

    /// Loads one blob, as much of it as its kind shows.
    async fn add(
        &mut self,
        reads: &dyn ContextReads,
        texts: &mut BlobTexts,
        wanted: &Wanted,
    ) -> Result<(), Error> {
        let Wanted { blob, kind } = wanted;
        let size = usize::try_from(blob.size).unwrap_or(usize::MAX);
        let whole = matches!(kind, Kind::Args | Kind::Replay { .. });
        if whole && size > kind.limit() {
            return Ok(());
        }
        let want = size.min(kind.limit());
        let Some((text, complete)) = self.load_blob(reads, blob, want).await? else {
            return Ok(());
        };
        if text.is_empty() || (whole && !complete) {
            return Ok(());
        }
        // The same blob may serve another kind that shows more of it.
        if texts
            .get(blob.digest)
            .is_none_or(|(held, _)| held.len() < text.len())
        {
            texts.insert(blob.digest, text, complete);
        }
        Ok(())
    }

    /// Up to `want` bytes of `blob`, from the cache when it holds enough.
    async fn load_blob(
        &mut self,
        reads: &dyn ContextReads,
        blob: &BlobRef,
        want: usize,
    ) -> Result<Option<(String, bool)>, Error> {
        if let Some(cached) = self.blobs.get(&blob.digest)
            && (cached.complete || cached.text.len() >= want)
        {
            let text = prefix(&cached.text, want);
            let complete = cached.complete && text.len() == cached.text.len();
            return Ok(Some((text.to_owned(), complete)));
        }
        let read = reads.read_blob(blob.clone(), want).await?;
        let Some(bytes) = read else {
            return Ok(None);
        };
        let (text, complete) = decode_prefix(bytes, want, blob.size);
        self.remember(blob.digest, &text, complete);
        Ok(Some((text, complete)))
    }

    fn remember(&mut self, digest: BlobDigest, text: &str, complete: bool) {
        self.blobs.insert(
            digest,
            Cached {
                text: text.to_owned(),
                complete,
            },
        );
    }
}

/// The summary of a root and the messages it keeps. A message cut short is loaded whole.
fn root_blobs(root: &RootView) -> impl Iterator<Item = Wanted> + '_ {
    let summary = match &root.text {
        RootText::Summary { text, .. } => Some(text),
        RootText::Plan(_) => None,
    };
    let kept = root.kept.iter().map(|kept| &kept.message.content);
    summary
        .into_iter()
        .chain(kept)
        .filter_map(|content| match content {
            Content::Blob { blob, .. } => Some(Wanted {
                blob: blob.clone(),
                kind: Kind::Message,
            }),
            Content::Inline(_) => None,
        })
}

/// A turn's blobs to load. Scripts come before the replay states,
/// which go only with an exact round.
fn turn_blobs(
    turn: &BranchTurn,
    replay: Option<ReplayFormat>,
) -> impl Iterator<Item = Wanted> + '_ {
    let replays = turn.rounds.iter().filter_map(move |round| {
        let state = round.replay.as_ref()?;
        let wanted = replay.is_some_and(|format| format.as_str() == state.format.as_str())
            && is_exact(turn, round.round);
        match &state.body {
            ReplayBody::Blob(blob) if wanted => Some(Wanted {
                blob: blob.clone(),
                kind: Kind::Replay { round: round.round },
            }),
            ReplayBody::Blob(_) | ReplayBody::Inline(_) => None,
        }
    });
    let scripts = turn
        .tool_calls
        .iter()
        .filter(|call| carries_args(call))
        .filter_map(|call| match &call.args {
            ArgsContent::Blob { blob, .. } => Some(Wanted {
                blob: blob.clone(),
                kind: Kind::Args,
            }),
            ArgsContent::Inline(_) => None,
        });
    let messages = turn
        .messages
        .iter()
        .filter_map(|message| match &message.content {
            Content::Blob { blob, .. } => Some(Wanted {
                blob: blob.clone(),
                kind: Kind::Message,
            }),
            Content::Inline(_) => None,
        });
    let script_outputs = turn
        .tool_calls
        .iter()
        .filter(|call| call.origin.parent().is_none() && call.output_preview.is_none())
        .filter_map(|call| {
            Some(Wanted {
                blob: call.output.clone()?,
                kind: Kind::Output,
            })
        });
    scripts.chain(replays).chain(messages).chain(script_outputs)
}

/// The longest prefix of `text` within `max` bytes, cut at a character boundary.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default()
}
