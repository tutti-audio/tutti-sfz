//! [`Late`]: what a voice gives while the frames it reads are not in memory.

use tutti_buffers::Float;

/// The frames of a slide to silence, and of the fade back.
const FADE: u8 = 64;

/// Where the voice is between its sample and silence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Sounding,
    /// `done` frames of the slide from [`Late::last`] are given.
    Sliding(u8),
    Silent,
    /// `done` frames of the fade in are given.
    FadingIn(u8),
}

/// The voice's rule for a frame that read one that is not there: the last value given slides to
/// zero over 64 frames, and the sample fades back in over 64. It steps frame by frame, so what
/// it gives for the same frames present does not depend on how they are cut into blocks.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Late<F> {
    state: State,
    /// The last value the sample gave, or a slide starts from.
    last: [F; 2],
}

impl<F: Float> Late<F> {
    /// Whether a slide is still to be finished.
    pub(crate) fn is_sliding(&self) -> bool {
        matches!(self.state, State::Sliding(_))
    }

    /// Makes `left` and `right`, a block read with the frames marked in `missing` absent, into what
    /// the voice gives. Returns how many of them are a slide's or silence in place of the sample.
    #[inline]
    pub(crate) fn apply(&mut self, left: &mut [F], right: &mut [F], missing: &[bool]) -> usize {
        if self.state == State::Sounding && !missing.contains(&true) {
            if let (Some(&l), Some(&r)) = (left.last(), right.last()) {
                self.last = [l, r];
            }
            return 0;
        }
        let mut replaced = 0;
        for ((l, r), &absent) in left.iter_mut().zip(right).zip(missing) {
            self.state = match self.state {
                State::Sounding if !absent => {
                    self.last = [*l, *r];
                    State::Sounding
                }
                State::Sounding => self.slide(l, r, 0, &mut replaced),
                State::Sliding(done) => self.slide(l, r, done, &mut replaced),
                State::Silent if absent => {
                    (*l, *r) = (F::ZERO, F::ZERO);
                    replaced += 1;
                    State::Silent
                }
                State::Silent => self.fade(l, r, 0),
                State::FadingIn(done) if !absent => self.fade(l, r, done),
                State::FadingIn(_) => self.slide(l, r, 0, &mut replaced),
            };
        }
        replaced
    }

    /// Gives frame `done` of the slide from the last value.
    fn slide(&mut self, l: &mut F, r: &mut F, done: u8, replaced: &mut usize) -> State {
        let gain = F::from_design(f64::from(FADE - 1 - done) / f64::from(FADE));
        (*l, *r) = (self.last[0] * gain, self.last[1] * gain);
        *replaced += 1;
        if done + 1 == FADE {
            self.last = [F::ZERO; 2];
            State::Silent
        } else {
            State::Sliding(done + 1)
        }
    }

    /// Gives frame `done` of the fade in of `l` and `r`. A slide that starts from here starts from
    /// what this gave.
    fn fade(&mut self, l: &mut F, r: &mut F, done: u8) -> State {
        let gain = F::from_design(f64::from(done + 1) / f64::from(FADE));
        (*l, *r) = (*l * gain, *r * gain);
        self.last = [*l, *r];
        if done + 1 == FADE {
            State::Sounding
        } else {
            State::FadingIn(done + 1)
        }
    }
}
