//! Human typing rhythm: the wait before each character and before each backspace.
use crate::prelude::*;

use crate::rng::Rng;

/// Who types, and how fast.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pace {
    Calm,
    /// Practised root-prompt typing.
    Fast,
}

impl Pace {
    /// The held beat before Enter.
    pub(crate) const fn enter(self) -> Duration {
        match self {
            Self::Calm => ms(420),
            Self::Fast => ms(260),
        }
    }

    const fn base(self) -> f32 {
        match self {
            Self::Calm => 110.0,
            Self::Fast => 75.0,
        }
    }

    const fn lead(self) -> u16 {
        match self {
            Self::Calm => 350,
            Self::Fast => 200,
        }
    }

    const fn jitter(self) -> f32 {
        match self {
            Self::Calm => 0.10,
            Self::Fast => 0.07,
        }
    }

    /// Hand-tuned waits, one per character.
    fn tuned(self, text: &str) -> Option<&'static [u16]> {
        match (self, text) {
            (Self::Calm, "hn-code") => Some(&[0, 120, 150, 130, 85, 75, 100]),
            (Self::Calm, "exit") => Some(&[0, 125, 90, 75]),
            (Self::Calm, "logout") => Some(&[0, 100, 85, 110, 80, 70]),
            (Self::Fast, "hn-code") => Some(&[0, 85, 100, 85, 65, 60, 70]),
            (Self::Fast, "exit") => Some(&[0, 80, 65, 55]),
            (Self::Fast, "logout") => Some(&[0, 70, 60, 80, 60, 55]),
            (Self::Fast, "sudo ") => Some(&[0, 70, 55, 65, 60]),
            (Self::Calm, "--plan") => Some(&[0, 70, 210, 90, 85, 80]),
            (Self::Fast, "sudo -i") => Some(&[0, 75, 60, 70, 140, 150, 90]),
            _ => None,
        }
    }
}

/// How much longer than `base` the key after `previous` takes.
fn factor(previous: char, key: char) -> f32 {
    const FINGERS: [&str; 8] = ["qaz", "wsx", "edc", "rfvtgb", "yhnujm", "ik", "ol", "p"];
    let finger = |c: char| {
        FINGERS
            .iter()
            .position(|keys| keys.contains(c.to_ascii_lowercase()))
    };
    if key == ' ' {
        return 0.95;
    }
    let mut factor = match (finger(previous), finger(key)) {
        _ if previous == key => 1.10,
        (Some(a), Some(b)) if a == b => 1.30,
        (Some(a), Some(b)) if (a < 4) == (b < 4) => 1.05,
        (Some(_), Some(_)) => 0.90,
        _ => 1.0,
    };
    if previous == ' ' {
        factor *= 1.60;
    }
    if key == '-' {
        factor *= 1.30;
    } else if key.is_ascii_digit() {
        factor *= 1.35;
    }
    factor
}

/// The wait before each character of `text`.
pub(crate) fn delays(text: &str, pace: Pace, rng: &mut Rng) -> Vec<Duration> {
    let tuned = pace.tuned(text);
    let mut previous = None;
    text.chars()
        .enumerate()
        .map(|(index, key)| {
            let noise = rng.noise() * pace.jitter();
            let Some(before) = previous.replace(key) else {
                return ms(u64::from(pace.lead()));
            };
            let (wait, share) = match tuned.and_then(|row| row.get(index)) {
                Some(wait) => (f32::from(*wait), 0.4),
                None => ((pace.base() * factor(before, key)).clamp(55.0, 450.0), 1.0),
            };
            // `exp` gives the long right tail of real intervals.
            Duration::from_secs_f32(wait * (noise * share).exp() / 1000.0)
        })
        .collect()
}

/// The wait before each backspace while erasing `count` characters.
pub(crate) fn erase(count: usize, rng: &mut Rng) -> Vec<Duration> {
    const NOTICE: Duration = ms(260);
    const TAP: f32 = 95.0;
    const HOLD_DELAY: Duration = ms(220);
    const HOLD_RATE: Duration = ms(38);
    // Longer erases hold the key.
    const TAP_MAX: usize = 3;
    (0..count)
        .map(|index| match index {
            0 => NOTICE,
            _ if count <= TAP_MAX => {
                Duration::from_secs_f32(TAP * (1.0 + 0.08 * rng.noise()) / 1000.0)
            }
            1 => HOLD_DELAY,
            _ => HOLD_RATE,
        })
        .collect()
}
