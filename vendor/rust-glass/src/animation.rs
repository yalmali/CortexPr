//! Springs. Everything that moves in the framework runs on a spring, so a
//! motion can be interrupted or retargeted at any time without a jump.
//!
//! Most code animates through [`Context::animate`](crate::Context::animate),
//! which stores the spring for you. Use [`Spring`] directly when you keep the
//! state yourself.

#[cfg(test)]
use crate::geometry::rect;
use crate::geometry::{Rect, Vec2, vec2};

/// Precision for positions and sizes in points: under three hundredths of a
/// pixel at any scale.
pub(crate) const POINTS: f32 = 0.01;

/// The share of the way to a target that something covers in `dt` seconds
/// when it covers `share` of it in a 60th of a second. It smooths a value the
/// same way at any frame rate.
pub(crate) fn follow(share: f32, dt: f32) -> f32 {
    1.0 - (1.0 - share).powf(dt * 60.0)
}

/// How a spring moves, in the SwiftUI convention.
///
/// `response` is the period of the undamped spring in seconds: smaller is
/// faster. `damping` is the damping ratio: 1 arrives without overshoot, lower
/// values bounce.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Period of the undamped spring, in seconds.
    pub response: f32,
    /// Damping ratio. 1 is critically damped.
    pub damping: f32,
}

impl Tuning {
    /// Creates a tuning from a response in seconds and a damping ratio.
    pub const fn new(response: f32, damping: f32) -> Self {
        Self { response, damping }
    }
    /// Fast and without overshoot. For color and opacity.
    pub const SNAP: Tuning = Tuning::new(0.22, 1.0);
    /// The default for position and size.
    pub const SMOOTH: Tuning = Tuning::new(0.38, 0.86);
    /// Lifts, presses and stretches.
    pub const PRESS: Tuning = Tuning::new(0.36, 0.62);
    /// A clear wobble, for menus and drops.
    pub const BOUNCY: Tuning = Tuning::new(0.48, 0.68);
    /// Surfaces that appear by themselves: alerts, windows and toasts.
    pub(crate) const APPEAR: Tuning = Tuning::new(0.44, 0.70);
    /// The same surfaces on their way out.
    pub(crate) const LEAVE: Tuning = Tuning::new(0.28, 1.0);
}

/// A value that follows its target like a damped spring.
///
/// # Examples
///
/// ```
/// use rust_glass::prelude::*;
///
/// let mut width = Spring::new(100.0);
/// // Called once per frame with the frame time.
/// let moving = width.step(240.0, Tuning::SMOOTH, 1.0 / 60.0);
/// assert!(moving && width.value > 100.0);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    /// Current value.
    pub value: f32,
    /// Current velocity, in units per second.
    pub velocity: f32,
    started: bool,
}

impl Spring {
    /// How close [`Self::step`] comes to the target before it stops: half a
    /// step of an 8 bit color for values from 0 to 1, such as opacity, and a
    /// few thousandths of a pixel for positions in points.
    pub const PRECISION: f32 = 0.002;

    /// Creates a spring resting at `value`.
    pub fn new(value: f32) -> Self {
        Self { value, velocity: 0.0, started: true }
    }

    /// Moves towards `target` by `dt` seconds and returns `true` while still
    /// moving.
    ///
    /// The first step of a [`Default`] spring jumps straight to the target,
    /// so a widget never animates in from zero by accident.
    ///
    /// The step uses the exact solution of the damped oscillator, so the
    /// result is the same at any frame rate and a long frame cannot make it
    /// unstable. The spring stops once the rest of its motion stays within
    /// [`Self::PRECISION`] of the target.
    pub fn step(&mut self, target: f32, tuning: Tuning, dt: f32) -> bool {
        self.step_within(target, tuning, dt, Self::PRECISION)
    }

    /// Like [`Self::step`], but stops once the rest of the motion stays
    /// within `precision` of the target, in the units of the value. Use it
    /// for values whose units are large, such as a speed in points per
    /// second, so the window goes idle as soon as nothing visible moves.
    ///
    /// ```
    /// use rust_glass::prelude::*;
    ///
    /// // A speed in points per second: a tenth makes no visible difference.
    /// let mut speed = Spring::new(800.0);
    /// let mut frames = 0;
    /// while speed.step_within(0.0, Tuning::SMOOTH, 1.0 / 60.0, 0.1) {
    ///     frames += 1;
    /// }
    /// assert_eq!(speed.value, 0.0);
    /// assert!(frames < 60);
    /// ```
    pub fn step_within(&mut self, target: f32, tuning: Tuning, dt: f32, precision: f32) -> bool {
        if !self.started {
            *self = Spring::new(target);
            return false;
        }
        if self.value == target && self.velocity == 0.0 {
            return false;
        }
        let w = std::f32::consts::TAU / tuning.response.max(0.01);
        let z = tuning.damping.clamp(0.05, 1.0);
        let x0 = self.value - target;
        let v0 = self.velocity;
        let (x, v, reach) = if z > 0.999 {
            let c = v0 + w * x0;
            let e = (-w * dt).exp();
            let (x, v) = ((x0 + c * dt) * e, (v0 - w * c * dt) * e);
            // From here x(t) = (x + c t) e^(-w t), and t e^(-w t) peaks at
            // 1 / (e w).
            (x, v, x.abs() + (v + w * x).abs() / (std::f32::consts::E * w))
        } else {
            let wd = w * (1.0 - z * z).sqrt();
            let e = (-z * w * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let b = (v0 + z * w * x0) / wd;
            let (x, v) = (e * (x0 * c + b * s), e * (v0 * c - (z * w * b + wd * x0) * s));
            // The envelope of the oscillation from here on.
            (x, v, x.hypot((v + z * w * x) / wd))
        };
        self.value = target + x;
        self.velocity = v;
        if reach < precision {
            self.value = target;
            self.velocity = 0.0;
            return false;
        }
        true
    }

    /// Jumps to `value` and stops.
    pub fn set(&mut self, value: f32) {
        *self = Spring::new(value);
    }
}

/// Two springs, one per axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring2d {
    /// Spring of the x axis.
    pub x: Spring,
    /// Spring of the y axis.
    pub y: Spring,
}

impl Spring2d {
    /// Creates a spring resting at `value`.
    pub fn new(value: Vec2) -> Self {
        Self { x: Spring::new(value.x), y: Spring::new(value.y) }
    }
    /// Current value.
    pub fn value(&self) -> Vec2 {
        vec2(self.x.value, self.y.value)
    }
    /// Current velocity, in units per second.
    pub fn velocity(&self) -> Vec2 {
        vec2(self.x.velocity, self.y.velocity)
    }
    /// Moves towards `target` and returns `true` while still moving. See
    /// [`Spring::step`].
    pub fn step(&mut self, target: Vec2, tuning: Tuning, dt: f32) -> bool {
        self.x.step(target.x, tuning, dt) | self.y.step(target.y, tuning, dt)
    }
    /// Like [`Self::step`], with a precision. See [`Spring::step_within`].
    pub fn step_within(&mut self, target: Vec2, tuning: Tuning, dt: f32, precision: f32) -> bool {
        self.x.step_within(target.x, tuning, dt, precision)
            | self.y.step_within(target.y, tuning, dt, precision)
    }
    /// Jumps to `value` and stops.
    pub fn set(&mut self, value: Vec2) {
        *self = Self::new(value);
    }
}

/// A rectangle whose center and size move on separate springs. Surfaces that
/// change shape use it, which gives them their liquid look.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpringRect {
    /// Spring of the center.
    pub center: Spring2d,
    /// Spring of the size.
    pub size: Spring2d,
}

impl SpringRect {
    /// Creates a spring resting at `rect`.
    pub fn new(rect: Rect) -> Self {
        Self { center: Spring2d::new(rect.center()), size: Spring2d::new(rect.size()) }
    }
    /// Moves towards `target` and returns `true` while still moving.
    pub fn step(&mut self, target: Rect, center: Tuning, size: Tuning, dt: f32) -> bool {
        self.center.step(target.center(), center, dt) | self.size.step(target.size(), size, dt)
    }
    /// Like [`Self::step`], with a precision in points. See
    /// [`Spring::step_within`].
    pub fn step_within(
        &mut self,
        target: Rect,
        center: Tuning,
        size: Tuning,
        dt: f32,
        precision: f32,
    ) -> bool {
        self.center.step_within(target.center(), center, dt, precision)
            | self.size.step_within(target.size(), size, dt, precision)
    }
    /// Moves the rectangle along with a place that went from `from` to `to`,
    /// without a change to its motion.
    pub(crate) fn follow(&mut self, from: Rect, to: Rect) {
        let (at, size) = (to.center() - from.center(), to.size() - from.size());
        self.center.x.value += at.x;
        self.center.y.value += at.y;
        self.size.x.value += size.x;
        self.size.y.value += size.y;
    }
    /// Current rectangle.
    pub fn rect(&self) -> Rect {
        Rect::from_center_size(self.center.value(), self.size.value().max(Vec2::splat(1.0)))
    }
}

/// How a [`Liquid`] shape moves. [`Flow::GROW`] and [`Flow::SHRINK`] are
/// fitted frame by frame to the menus of iOS 27.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    /// The outline along the side that changes most, and the travel of the
    /// shape.
    pub stretch: Tuning,
    /// The area of the shape.
    pub volume: Tuning,
    /// How long the volume holds before it follows the outline, as the
    /// response in seconds of a spring without overshoot. 0 follows at once.
    pub drain: f32,
    /// The push a shape at rest gets as it sets off, as the speed of its
    /// outline in parts of the way per second. The press that opens a menu
    /// throws the glass out of the button.
    pub kick: f32,
}

impl Flow {
    /// A shape that grows: the volume pours in ahead of the outline, so the
    /// short side swells past its size and is pulled back as the long side
    /// stretches out.
    pub const GROW: Flow =
        Flow { stretch: Tuning::new(0.355, 0.81), volume: Tuning::new(0.22, 0.71), drain: 0.0, kick: 6.8 };
    /// A shape that shrinks: the outline pulls in first while the volume
    /// holds, so the short side bulges before the whole drop drains away and
    /// lands with a small give.
    pub const SHRINK: Flow =
        Flow { stretch: Tuning::new(0.42, 0.83), volume: Tuning::new(0.20, 0.63), drain: 0.26, kick: 0.0 };
    /// Glass that pinches into a small round drop, as the glass of a control
    /// does in the instant before its menu grows out of the drop. Quick and
    /// without overshoot.
    pub const PINCH: Flow =
        Flow { stretch: Tuning::new(0.06, 1.0), volume: Tuning::new(0.06, 1.0), drain: 0.0, kick: 0.0 };
}

/// A piece of liquid glass that flows from one rectangle into another.
///
/// The outline and the volume move on separate springs. The side that
/// changes most follows the outline, and the other side takes whatever the
/// volume leaves it, so the shape bulges and gives the way a drop does: a
/// menu that grows out of a button first swells into a round drop and then
/// stretches into the menu, pulling its short side back. A point that keeps
/// its place in both rectangles, such as the corner a menu shares with its
/// button, stays put; otherwise the shape travels.
///
/// Popups move on it.
///
/// ```
/// use rust_glass::prelude::*;
/// use rust_glass::animation::{Flow, Liquid};
///
/// let button = rect(300.0, 10.0, 44.0, 44.0);
/// let menu = rect(100.0, 10.0, 244.0, 140.0);
/// let mut shape = Liquid::new(button);
/// let mut tallest: f32 = 0.0;
/// while shape.step(menu, Flow::GROW, Flow::SHRINK, 1.0 / 60.0) {
///     tallest = tallest.max(shape.rect().height());
///     // The corner the menu shares with the button stays where it is.
///     assert!((shape.rect().max.x - 344.0).abs() < 0.01);
/// }
/// assert!(tallest > menu.height() * 1.1);
/// assert!((shape.rect().min - menu.min).length() < 0.01);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Liquid {
    /// The point of the shape that keeps its place.
    pivot: Spring2d,
    /// Where the pivot sits in the shape, 0 to 1 along each axis.
    hold: Vec2,
    /// Length of the side that changes most.
    stretch: Spring,
    /// The side that changes most: 0 for the width, 1 for the height.
    axis: usize,
    volume: Spring,
    /// What the volume follows while the shape shrinks.
    drain: Spring,
    target: Rect,
    /// The longest the other side may get: a drop spreads only so far.
    spread: f32,
    /// The most the other side may be as a part of the side that changes
    /// most.
    round: f32,
    shrinking: bool,
    started: bool,
}

/// How far the short side of a [`Liquid`] shape may swell past the larger
/// of its size where it set off and where it is going. iOS menus swell by
/// about a fifth.
const SPREAD: f32 = 1.3;

/// How much longer the other side of a [`Liquid`] shape may get than the
/// side that changes most, unless it already is or will be. A drop that
/// grows swells round and never wider than it is long, as on iOS, so a near
/// square menu grows out of a round drop instead of an oval.
const ROUND: f32 = 1.0;

fn axis(v: Vec2, i: usize) -> f32 {
    if i == 0 { v.x } else { v.y }
}

impl Liquid {
    /// Creates a shape resting as `rect`.
    pub fn new(rect: Rect) -> Self {
        let size = rect.size().max(Vec2::splat(1.0));
        Self {
            pivot: Spring2d::new(rect.center()),
            hold: Vec2::splat(0.5),
            stretch: Spring::new(size.x),
            axis: 0,
            volume: Spring::new(size.x * size.y),
            drain: Spring::new(size.x * size.y),
            target: rect,
            spread: size.y * SPREAD,
            round: f32::MAX,
            shrinking: false,
            started: true,
        }
    }

    /// Jumps to `rect` and stops.
    pub fn set(&mut self, rect: Rect) {
        *self = Self::new(rect);
    }

    fn size(&self) -> Vec2 {
        let major = self.stretch.value.max(1.0);
        let minor = (self.volume.value / major).max(1.0);
        if self.axis == 0 { vec2(major, minor) } else { vec2(minor, major) }
    }

    /// Current shape.
    pub fn rect(&self) -> Rect {
        let size = self.size();
        let min = self.pivot.value() - vec2(self.hold.x * size.x, self.hold.y * size.y);
        Rect::from_min_size(min, size)
    }

    /// How fast the size and the top left corner change, in points per
    /// second.
    fn rates(&self) -> (Vec2, Vec2) {
        let major = self.stretch.value.max(1.0);
        let dm = self.stretch.velocity;
        let dn = (self.volume.velocity * major - self.volume.value * dm) / (major * major);
        let ds = if self.axis == 0 { vec2(dm, dn) } else { vec2(dn, dm) };
        let dmin = self.pivot.velocity() - vec2(self.hold.x * ds.x, self.hold.y * ds.y);
        (dmin, ds)
    }

    /// The fastest edge, in points per second.
    pub fn speed(&self) -> f32 {
        let (dmin, ds) = self.rates();
        let fastest = dmin.abs().max((dmin + ds).abs());
        fastest.x.max(fastest.y)
    }

    /// How far the shape still has to flow, 0 once it has the shape of its
    /// target and 1 while it is a third or more off along a side. Glass is
    /// round while it flows and takes on its corners as it settles.
    pub fn unsettled(&self) -> f32 {
        let r = self.size();
        let t = self.target.size().max(Vec2::splat(1.0));
        let off = (r.x / t.x).ln().abs().max((r.y / t.y).ln().abs());
        crate::geometry::smoothstep(0.0, 0.3, off)
    }

    /// Moves the shape and its target by `offset`, as when what it is
    /// attached to scrolls.
    pub fn translate(&mut self, offset: Vec2) {
        self.pivot.x.value += offset.x;
        self.pivot.y.value += offset.y;
        self.target = self.target.translate(offset);
    }

    /// Turns towards a new target from where the shape is now, keeping every
    /// edge where it is and moving as fast as it does.
    fn retarget(&mut self, target: Rect) {
        let r = self.rect();
        let (dmin, ds) = self.rates();
        let size = r.size().max(Vec2::splat(1.0));
        let to = target.size().max(Vec2::splat(1.0));
        // The point that sits at the same place in both rectangles stays
        // still. Without one inside the shape, the shape travels.
        let hold = |a: f32, b: f32, s: f32, t: f32| {
            if (t - s).abs() > 0.5 { ((a - b) / (t - s)).clamp(0.0, 1.0) } else { 0.5 }
        };
        self.hold =
            vec2(hold(r.min.x, target.min.x, size.x, to.x), hold(r.min.y, target.min.y, size.y, to.y));
        let change = |i: usize| (axis(to, i) / axis(size, i)).ln().abs();
        if (change(0) - change(1)).abs() > 1e-3 {
            self.axis = if change(0) >= change(1) { 0 } else { 1 };
        }
        let pivot = r.min + vec2(self.hold.x * size.x, self.hold.y * size.y);
        let dpivot = dmin + vec2(self.hold.x * ds.x, self.hold.y * ds.y);
        self.pivot.x = Spring { value: pivot.x, velocity: dpivot.x, started: true };
        self.pivot.y = Spring { value: pivot.y, velocity: dpivot.y, started: true };
        self.stretch = Spring { value: axis(size, self.axis), velocity: axis(ds, self.axis), started: true };
        let area = size.x * size.y;
        self.volume = Spring { value: area, velocity: ds.x * size.y + size.x * ds.y, started: true };
        let other = 1 - self.axis;
        self.spread = axis(size, other).max(axis(to, other)) * SPREAD;
        let aspect = |v: Vec2| axis(v, other) / axis(v, self.axis);
        self.round = ROUND.max(aspect(size)).max(aspect(to));
        let shrinking = to.x * to.y < area - 0.5;
        if shrinking && !self.shrinking {
            self.drain = Spring::new(area);
        }
        self.shrinking = shrinking;
        self.target = target;
    }

    /// Flows towards `target` by `dt` seconds with `grow` while the shape
    /// gets larger and `shrink` while it gets smaller, and returns `true`
    /// while still moving.
    pub fn step(&mut self, target: Rect, grow: Flow, shrink: Flow, dt: f32) -> bool {
        self.step_within(target, grow, shrink, dt, POINTS)
    }

    /// Like [`Self::step`], but stops once the rest of the motion stays
    /// within `precision` points.
    pub fn step_within(&mut self, target: Rect, grow: Flow, shrink: Flow, dt: f32, precision: f32) -> bool {
        if !self.started {
            *self = Liquid::new(target);
            return false;
        }
        let moved = (target.min - self.target.min).abs().max((target.max - self.target.max).abs());
        let to = target.size().max(Vec2::splat(1.0));
        let mut flow = if self.shrinking { shrink } else { grow };
        if moved.x.max(moved.y) > 1e-4 {
            let still = self.speed() < 1.0;
            self.retarget(target);
            flow = if self.shrinking { shrink } else { grow };
            if still {
                self.stretch.velocity += flow.kick * (axis(to, self.axis) - self.stretch.value);
            }
        }
        let pivot = target.min + vec2(self.hold.x * to.x, self.hold.y * to.y);
        let mut moving = self.pivot.step_within(pivot, flow.stretch, dt, precision);
        moving |= self.stretch.step_within(axis(to, self.axis), flow.stretch, dt, precision);
        let area = to.x * to.y;
        // A change of area by `precision` times the longer side moves an edge
        // by about `precision`.
        let fine = precision * to.x.max(to.y);
        let fill = if self.shrinking && flow.drain > 0.0 {
            moving |= self.drain.step_within(area, Tuning::new(flow.drain, 1.0), dt, fine);
            self.drain.value
        } else {
            area
        };
        moving |= self.volume.step_within(fill, flow.volume, dt, fine);
        // Surface tension holds the drop together: the volume spreads the
        // other side only so far past its sizes.
        // Nor does it get much wider than it is long while it flows.
        let major = self.stretch.value.max(1.0);
        let (side, dside) = if major * self.round < self.spread {
            (major * self.round, 2.0 * self.round * self.stretch.velocity)
        } else {
            (self.spread, self.stretch.velocity * self.spread / major)
        };
        let most = major * side;
        if self.volume.value > most {
            self.volume.value = most;
            self.volume.velocity = self.volume.velocity.min(dside * major);
        }
        if !moving {
            *self = Liquid::new(target);
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Width and height of the menus of iOS 27 in the reference footage, 30
    /// frames per second, from the frame before the shape leaves.
    const IOS_OPEN: [(f32, f32); 14] = [
        (66.0, 65.0),
        (163.0, 136.0),
        (227.0, 164.0),
        (294.0, 180.0),
        (338.0, 176.0),
        (362.0, 165.0),
        (374.0, 157.0),
        (381.0, 151.0),
        (383.0, 149.0),
        (382.0, 148.0),
        (380.0, 148.0),
        (378.0, 149.0),
        (377.0, 149.0),
        (376.0, 149.0),
    ];
    const IOS_CLOSE: [(f32, f32); 14] = [
        (376.0, 149.0),
        (349.0, 173.0),
        (280.0, 179.0),
        (221.0, 158.0),
        (168.0, 129.0),
        (126.0, 101.0),
        (94.0, 81.0),
        (71.0, 68.0),
        (64.0, 68.0),
        (64.0, 68.0),
        (64.0, 67.0),
        (65.0, 66.0),
        (65.0, 65.0),
        (64.0, 64.0),
    ];

    /// Runs a shape from the first size to the last, held at its top right
    /// corner, and returns its size at 30 frames per second.
    fn flow(path: &[(f32, f32)]) -> Vec<Vec2> {
        let at = |(w, h): (f32, f32)| Rect::from_min_size(vec2(500.0 - w, 100.0), vec2(w, h));
        let to = at(*path.last().unwrap());
        let mut shape = Liquid::new(at(path[0]));
        let mut out = vec![];
        for _ in 0..path.len() {
            out.push(shape.rect().size());
            for _ in 0..4 {
                shape.step(to, Flow::GROW, Flow::SHRINK, 1.0 / 120.0);
                assert!(
                    (shape.rect().max.x - 500.0).abs() < 0.01 && (shape.rect().min.y - 100.0).abs() < 0.01
                );
            }
        }
        out
    }

    #[test]
    fn flows_like_the_menus_of_ios() {
        for path in [&IOS_OPEN[..], &IOS_CLOSE[..]] {
            for (i, (got, want)) in flow(path).iter().zip(path).enumerate() {
                let off = (got.x - want.0).abs().max(got.y - want.1).max(want.1 - got.y);
                assert!(off < 16.0, "frame {i}: {got:?} against {want:?}");
            }
        }
    }

    #[test]
    fn grows_round_then_stretches_and_drains_with_a_bulge() {
        let open = flow(&IOS_OPEN);
        // The short side swells past its size while the long side catches up.
        assert!(open.iter().any(|s| s.y > 149.0 * 1.15));
        let close = flow(&IOS_CLOSE);
        // The outline pulls in before the volume drains, so the short side
        // bulges first.
        assert!(close[1].y > 149.0 * 1.05 && close[1].x < 376.0);
    }

    #[test]
    fn a_drop_grows_round_into_a_square() {
        // From a small drop into a picker about as tall as it is wide: the
        // drop swells round and never turns into an oval on the way.
        let mut shape = Liquid::new(rect(100.0, 100.0, 19.0, 19.0));
        let to = rect(95.0, 95.0, 244.0, 250.0);
        while shape.step(to, Flow::GROW, Flow::SHRINK, 1.0 / 60.0) {
            let s = shape.rect().size();
            assert!(s.x.max(s.y) / s.x.min(s.y) < 1.06, "{s:?}");
        }
    }

    #[test]
    fn a_new_target_keeps_every_edge_in_place() {
        let mut shape = Liquid::new(rect(400.0, 100.0, 50.0, 50.0));
        for _ in 0..8 {
            shape.step(rect(200.0, 100.0, 250.0, 160.0), Flow::GROW, Flow::SHRINK, 1.0 / 60.0);
        }
        let before = shape.rect();
        shape.step(rect(400.0, 100.0, 50.0, 50.0), Flow::GROW, Flow::SHRINK, 1e-4);
        let after = shape.rect();
        assert!((before.min - after.min).length() < 0.5 && (before.max - after.max).length() < 0.5);
        // It ends exactly at its target.
        while shape.step(rect(400.0, 100.0, 50.0, 50.0), Flow::GROW, Flow::SHRINK, 1.0 / 60.0) {}
        assert!((shape.rect().min - vec2(400.0, 100.0)).length() < 1e-3);
    }

    #[test]
    fn travels_when_no_point_keeps_its_place() {
        let mut shape = Liquid::new(rect(0.0, 0.0, 40.0, 40.0));
        let to = rect(300.0, 200.0, 40.0, 40.0);
        let mut frames = 0;
        while shape.step(to, Flow::GROW, Flow::SHRINK, 1.0 / 60.0) {
            frames += 1;
            assert!(frames < 200);
        }
        assert!((shape.rect().min - to.min).length() < 1e-3);
    }

    #[test]
    fn first_step_snaps() {
        let mut s = Spring::default();
        assert!(!s.step(5.0, Tuning::PRESS, 0.016));
        assert_eq!(s.value, 5.0);
    }

    #[test]
    fn frame_rate_independent() {
        let run = |dt: f32, n: usize| {
            let mut s = Spring::new(0.0);
            for _ in 0..n {
                s.step(1.0, Tuning::PRESS, dt);
            }
            s.value
        };
        assert!((run(1.0 / 60.0, 12) - run(1.0 / 240.0, 48)).abs() < 1e-3);
    }

    #[test]
    fn settles_and_overshoots_only_when_underdamped() {
        let peak = |t: Tuning| {
            let mut s = Spring::new(0.0);
            let mut peak: f32 = 0.0;
            for _ in 0..400 {
                s.step(1.0, t, 1.0 / 120.0);
                peak = peak.max(s.value);
            }
            assert_eq!(s.value, 1.0);
            peak
        };
        assert!(peak(Tuning::PRESS) > 1.02);
        assert!(peak(Tuning::SNAP) <= 1.0001);
    }

    #[test]
    fn stops_when_the_rest_is_invisible() {
        // Every frame after a spring stops would have moved it by less than
        // its precision.
        for tuning in [Tuning::SNAP, Tuning::SMOOTH, Tuning::PRESS, Tuning::BOUNCY] {
            let mut s = Spring::new(0.0);
            let mut frames = 0;
            while s.step(1.0, tuning, 1.0 / 60.0) {
                frames += 1;
            }
            assert!(frames < 120, "{tuning:?} took {frames} frames");
            let mut free = Spring::new(0.0);
            let mut worst: f32 = 0.0;
            for i in 0..600 {
                free.step_within(1.0, tuning, 1.0 / 60.0, 0.0);
                if i >= frames {
                    worst = worst.max((free.value - 1.0).abs());
                }
            }
            assert!(worst < Spring::PRECISION, "{tuning:?} still moves {worst}");
        }
    }

    #[test]
    fn survives_huge_frames() {
        let mut s = Spring::new(0.0);
        s.step(100.0, Tuning::BOUNCY, 5.0);
        assert!((s.value - 100.0).abs() < 1.0);
    }
}
