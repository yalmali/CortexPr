//! How two pieces of glass merge and part, shared by everything that draws
//! several pieces as one surface.
//!
//! Glass behaves like liquid. Two pieces that rest near each other keep their
//! shapes. When a press or an animation brings them close enough they flow
//! together and stay one drop, and when motion pulls them apart the drop
//! splits. Both states are stable, so nothing ever rests half way.

use crate::animation::{Spring, Tuning};

/// Apart they flow together on this spring.
const JOIN: Tuning = Tuning::new(0.24, 0.85);

/// A drop splits on this one. It gives a little, which ripples through the
/// sides that let go.
const PART: Tuning = Tuning::new(0.32, 0.60);

/// Motion smaller than this, in points, is no approach and no parting: the
/// overshoot of a press settles inside it.
const SLACK: f32 = 1.0;

/// After they part, pieces come back by more than this share of the way they
/// went before it counts as an approach, so a bounce does not join them.
const BOUNCE: f32 = 0.4;

/// Pieces no further apart than this touch.
const TOUCH: f32 = 0.01;

/// The state between two pieces of glass, kept from frame to frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Merge {
    joined: bool,
    /// The largest gap since the pieces parted, or the smallest since they
    /// joined, in points.
    turn: f32,
    /// The gap when they last parted, or at rest.
    from: f32,
    /// The gap of the frame before.
    last: f32,
    amount: Spring,
}

impl Default for Merge {
    /// One drop.
    fn default() -> Self {
        Self::new(0.0)
    }
}

impl Merge {
    /// Two pieces `gap` points apart at rest: one drop if they touch, else
    /// two pieces.
    pub fn new(gap: f32) -> Self {
        let joined = gap <= TOUCH;
        Self { joined, turn: gap, from: gap, last: gap, amount: Spring::new(joined as u32 as f32) }
    }

    /// Follows the gap for a frame. Pieces that approach join once they are
    /// closer than `reach`. `goal` is the gap they are on their way to, the
    /// same as `gap` where that is not known. Returns `true` while still
    /// moving.
    pub fn step(
        &mut self,
        gap: f32,
        goal: f32,
        reach: f32,
        tune: impl Fn(Tuning) -> Tuning,
        dt: f32,
    ) -> bool {
        if self.joined {
            self.turn = self.turn.min(gap);
            if gap > self.turn + SLACK {
                (self.joined, self.turn, self.from) = (false, goal, gap);
            }
        } else {
            self.turn = self.turn.max(goal);
            let back = SLACK.max(BOUNCE * (self.turn - self.from));
            if gap <= TOUCH || (gap < reach && goal < self.turn - back) {
                (self.joined, self.turn) = (true, gap);
            }
        }
        self.settle(gap, tune, dt)
    }

    /// A frame of two pieces that keep apart at any gap, such as glass on its
    /// way into another neighbour. One drop splits. Returns `true` while
    /// still moving.
    pub fn part(&mut self, gap: f32, tune: impl Fn(Tuning) -> Tuning, dt: f32) -> bool {
        (self.joined, self.turn, self.from) = (false, gap, gap);
        self.settle(gap, tune, dt)
    }

    fn settle(&mut self, gap: f32, tune: impl Fn(Tuning) -> Tuning, dt: f32) -> bool {
        let (to, tuning) = if self.joined { (1.0, JOIN) } else { (0.0, PART) };
        let moving = self.amount.step(to, tune(tuning), dt);
        if !moving && !self.joined && gap == self.last && self.from != self.turn {
            // At rest the bounce is over, and the next approach starts here.
            (self.turn, self.from) = (gap, gap);
        }
        self.last = gap;
        moving
    }

    /// How far the pieces are one drop, from 0 to 1. It swings a little past
    /// both ends as they join and part.
    pub fn amount(&self) -> f32 {
        self.amount.value
    }

    /// The share of the blend between the pieces, from 0 to 1.
    pub fn blend(&self) -> f32 {
        self.amount.value.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// Moves the gap from one value to the other in `frames`, then rests, and
    /// returns the largest change of the amount in one frame.
    fn go(m: &mut Merge, from: f32, to: f32, frames: usize) -> f32 {
        let mut most = 0.0f32;
        for i in 1..=frames + 90 {
            let gap = from + (to - from) * (i as f32 / frames as f32).min(1.0);
            let before = m.amount();
            m.step(gap, gap, 8.0, |t| t, DT);
            most = most.max((m.amount() - before).abs());
        }
        most
    }

    #[test]
    fn close_pieces_at_rest_stay_apart() {
        for gap in [0.5, 2.0, 6.0, 20.0] {
            let mut m = Merge::new(gap);
            for _ in 0..60 {
                assert!(!m.step(gap, gap, 8.0, |t| t, DT));
            }
            assert_eq!(m.amount(), 0.0);
        }
    }

    #[test]
    fn an_approach_joins_and_the_way_back_parts() {
        let mut m = Merge::new(6.0);
        // A press swells one of them: they flow together and stay joined
        // while it is held.
        assert!(go(&mut m, 6.0, 3.5, 10) < 0.35);
        assert_eq!(m.amount(), 1.0);
        assert!(go(&mut m, 3.5, 6.0, 10) < 0.35);
        assert_eq!(m.amount(), 0.0);
    }

    #[test]
    fn pieces_that_stay_out_of_reach_never_join() {
        let mut m = Merge::new(20.0);
        go(&mut m, 20.0, 9.0, 20);
        assert_eq!(m.amount(), 0.0);
    }

    #[test]
    fn a_bounce_does_not_join_again() {
        let mut m = Merge::new(0.0);
        let mut gap = Spring::new(0.0);
        for _ in 0..120 {
            gap.step(6.0, Tuning::new(0.5, 0.6), DT);
            m.step(gap.value.max(0.0), gap.value.max(0.0), 8.0, |t| t, DT);
        }
        assert_eq!((gap.value, m.amount()), (6.0, 0.0));
    }

    #[test]
    fn pieces_that_rested_approach_alike_whatever_came_before() {
        // One pair rested where it is, the other just split off a drop.
        let (mut a, mut b) = (Merge::new(16.0), Merge::new(0.0));
        go(&mut b, 0.0, 16.0, 20);
        // Slid together in small steps with rests, then apart.
        for i in 0..64 {
            let gap = if i < 32 { 16.0 - i as f32 * 0.4 } else { 3.2 + (i - 32) as f32 * 0.4 };
            for _ in 0..3 {
                a.step(gap, gap, 12.0, |t| t, DT);
                b.step(gap, gap, 12.0, |t| t, DT);
                assert_eq!(a.joined, b.joined, "at {gap}");
            }
            assert!(i != 31 || a.joined, "never joined");
        }
        assert!(!a.joined, "never parted");
    }

    #[test]
    fn it_always_settles_joined_or_apart() {
        for to in [0.0, 1.0, 3.0, 7.0, 7.9, 8.1, 12.0] {
            for from in [0.0, 2.0, 5.0, 9.0, 30.0] {
                let mut m = Merge::new(from);
                go(&mut m, from, to, 12);
                assert!(m.amount() == 0.0 || m.amount() == 1.0, "{from} to {to}: {}", m.amount());
            }
        }
    }
}
