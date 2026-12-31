//! Glass containers: the glass of several widgets drawn as one surface that
//! merges, splits and morphs.
//!
//! Glass painted inside [`GlassContainer::show`] is collected and drawn when
//! the container ends. Pieces that rest beside each other keep their shapes
//! at any distance. When a press or an animation brings two of them within
//! half the container's spacing they flow together like drops of liquid and
//! stay one drop until motion pulls them apart. Glass that joins a
//! [`GlassContainer::union`] becomes one shape around all of its members.
//!
//! Every piece of glass in a container has an identity: [`Glass::id`], else
//! the id its widget measures the backdrop with, else its place in the
//! container. Glass that appears within the spacing of glass that was
//! already there splits off it: it starts tucked inside its neighbour and
//! springs out to its place. Glass that disappears springs back into its
//! nearest neighbour. Glass further away fades in and out by thickening, the
//! way [`Glass::presence`] forms glass. What a widget paints on its glass
//! after it, such as an icon or a label, moves with the glass and fades with
//! it.
//!
//! Glass that flows together reaches out for its neighbour with the side that
//! faces it. When the two part, a neck stretches between those sides until it
//! snaps, and they spring back with a ripple, like two drops of water pulling
//! apart.
//!
//! ```
//! # use rust_glass::prelude::*;
//! # fn f(ui: &mut Ui, editing: bool) {
//! GlassContainer::new("tools").spacing(16.0).show(ui, |ui| {
//!     ui.horizontal(|ui| {
//!         ui.add(Button::new("Share"));
//!         if editing {
//!             ui.add(Button::new("Done"));
//!         }
//!     });
//! });
//! # }
//! ```

use std::hash::Hash;

use crate::animation::{POINTS, Spring, SpringRect, Tuning};
use crate::context::{Context, Id};
use crate::geometry::{Rect, Vec2, vec2, within};
use crate::material::{Glass, GlassPart, GlassShape};
use crate::paint::{Collected, Collector, ImageId, Paint, ShapeInst};
use crate::ui::Ui;
use crate::widgets::merge::Merge;

/// Draws the glass of its content as one surface. See the
/// [module](self) for how glass merges and morphs inside it.
pub struct GlassContainer {
    id: Id,
    spacing: f32,
}

impl GlassContainer {
    /// Creates a container. Its id keeps the identity of its glass from frame
    /// to frame.
    pub fn new(id: impl Hash) -> Self {
        Self { id: Id::new(("glass container", Id::new(id).0)), spacing: Glass::DEFAULT_FUSE }
    }

    /// Sets how far glass reaches for its neighbours, in points. Moving glass
    /// flows into a neighbour closer than half of it, and glass that comes or
    /// goes within it splits off its neighbour. Glass at rest keeps its shape
    /// at any distance. The default is [`Glass::DEFAULT_FUSE`].
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing.max(0.0);
        self
    }

    /// Shows the content drawn by `f` and then its glass.
    pub fn show<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
        let mut state: State = ui.ctx.take(self.id);
        let items = std::mem::take(&mut state.items);
        ui.ctx.paint.collect.push(Collector { items, union: None });
        let r = f(ui);
        let items = ui.ctx.paint.collect.pop().map(|c| c.items).unwrap_or_default();
        finish(ui.ctx, self.id, self.spacing, state, items);
        r
    }

    /// Joins the glass that `f` paints into one shape with the other glass of
    /// the same `id` in the enclosing container, at any distance: the shape
    /// of the first member, stretched around all of them. Glass of another
    /// material stays apart. Outside a container it paints as usual.
    pub fn union<R>(ui: &mut Ui, id: impl Hash, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = Id::new(("glass union", Id::new(id).0)).0;
        let Some(c) = ui.ctx.paint.collect.last_mut() else { return f(ui) };
        let outer = c.union.replace(id);
        let r = f(ui);
        if let Some(c) = ui.ctx.paint.collect.last_mut() {
            c.union = outer;
        }
        r
    }
}

/// What a container remembers of its glass from the frame before.
#[derive(Default)]
struct State {
    frame: u64,
    pieces: Vec<Piece>,
    bonds: Vec<Bond>,
    /// The list the glass of the next frame is collected into.
    items: Vec<Collected>,
    /// Lists kept from frame to frame, so a container that has settled
    /// allocates nothing.
    spare: Spare,
}

/// Working lists of a container, empty between frames.
#[derive(Default)]
struct Spare {
    pieces: Vec<Piece>,
    /// Lists of shape and slot indices for the pieces of the next frame.
    lists: Vec<Vec<u32>>,
    ends: Vec<u32>,
    from: Vec<bool>,
    /// The glass that stays: its key, where it is, and how far its widget moved
    /// it since the frame before.
    targets: Vec<(u64, Rect, Vec2)>,
    bonds: Vec<Bond>,
    group: Vec<usize>,
}

/// One piece of glass in a container.
#[derive(Clone)]
struct Piece {
    key: u64,
    glass: Glass,
    layer: usize,
    clip: Rect,
    mask: u32,
    opacity: f32,
    /// Where the widget puts the glass.
    rect: Rect,
    /// Free slots of the layer's draw list that its glass may go into. Empty
    /// for glass that is leaving.
    slots: Vec<u32>,
    /// Where the glass is while it splits off or flows back into a
    /// neighbour.
    motion: Option<SpringRect>,
    /// How formed the glass is while it fades in or out, from 0 to 1.
    presence: Spring,
    /// Set while the glass is leaving: the neighbour it flows into, if any.
    leaving: Option<Option<u64>>,
    /// Seconds since the glass started to leave.
    gone_for: f32,
    /// How far the neighbour it flows into moved since then, which takes the
    /// glass along.
    carried: Vec2,
    /// How far the left, right, top and bottom sides reach out of the
    /// rectangle for the neighbours the glass is one drop with.
    sides: [f32; 4],
    /// How far it blends with its neighbours, from 0 to 1.
    blend: f32,
    /// The shapes its widget painted on it this frame, such as its icon, as
    /// indices into the layer's shapes.
    content: Vec<u32>,
    /// A copy of that content, drawn while the glass leaves.
    kept: Vec<(ShapeInst, ImageId)>,
    /// How visible the content is, from 0 to 1, apart from the presence of
    /// the glass.
    shade: Spring,
}

/// Two neighbours, and how far they are one drop.
#[derive(Clone, Copy)]
struct Bond {
    a: u64,
    b: u64,
    merge: Merge,
}

impl Piece {
    /// Where the glass is, before its sides stretch.
    fn base(&self) -> Rect {
        self.motion.as_ref().map_or(self.rect, |m| m.rect())
    }

    fn shown(&self) -> Rect {
        stretched(self.base(), &self.sides)
    }

    fn joins(&self, other: &Piece) -> bool {
        self.layer == other.layer
            && self.clip == other.clip
            && self.mask == other.mask
            && self.glass.at_rest() == other.glass.at_rest()
    }
}

/// The tuning glass fades in and out with.
const FORM: Tuning = Tuning::SMOOTH;

/// Glass that splits off its neighbour moves on this spring, the one Apple's
/// renderer uses for matched glass.
const ARRIVE: Tuning = Tuning::new(0.50, 0.70);

/// Glass that flows back into its neighbour moves on this spring.
const DEPART: Tuning = Tuning::new(0.46, 0.84);

/// Glass that flows back into its neighbour stays formed this long, in
/// seconds, before it fades.
const FADE_AFTER: f32 = 0.16;

/// The content of glass that splits off or flows back fades in and out on
/// this spring, the one Apple's renderer fades matched glass with.
const SHADE: Tuning = Tuning::new(0.28, 1.0);

/// Moving pieces closer than this share of the spacing flow together.
const JOIN: f32 = 0.5;

/// A side reaches at most this share of the spacing for its neighbour.
const STRETCH: f32 = 0.3;

/// Below this, glass that fades out is gone.
const GONE: f32 = 0.01;

fn finish(ctx: &mut Context, id: Id, spacing: f32, mut state: State, mut items: Vec<Collected>) {
    let fresh = state.frame == 0 || state.frame + 1 != ctx.frame;
    let mut s = std::mem::take(&mut state.spare);
    // The lists of the pieces before serve the pieces of this frame.
    for p in &mut state.pieces {
        s.lists.push(std::mem::take(&mut p.slots));
        s.lists.push(std::mem::take(&mut p.content));
    }
    let mut now = std::mem::take(&mut s.pieces);
    pieces(&mut now, &mut items, &ctx.paint, &mut s);

    // Glass that is still there, or new.
    s.targets.clear();
    for p in &mut now {
        let mut by = Vec2::ZERO;
        match state.pieces.iter().position(|old| old.key == p.key) {
            Some(i) => {
                let mut old = state.pieces.swap_remove(i);
                p.motion = old.motion;
                if old.leaving.is_none() {
                    // It moves relative to its place, which a scrolling page or
                    // a new layout takes with it.
                    by = p.rect.center() - old.rect.center();
                    if let Some(m) = &mut p.motion {
                        m.follow(old.rect, p.rect);
                    }
                }
                p.presence = old.presence;
                p.shade = old.shade;
                // Reuse the memory of the copy.
                old.kept.clear();
                p.kept = old.kept;
            }
            None if !fresh => p.presence = Spring::new(0.0),
            None => {}
        }
        s.targets.push((p.key, p.rect, by));
    }
    if !fresh {
        // New glass near glass that was there splits off it. New glass next
        // to new glass that splits off follows it out of the same place.
        let from = &mut s.from;
        from.clear();
        from.extend(now.iter().map(|p| p.presence.value > 0.0 || p.motion.is_some()));
        let mut found = true;
        while found {
            found = false;
            for i in 0..now.len() {
                if from[i] {
                    continue;
                }
                if let Some(j) = nearest(&now, i, spacing, |j| from[j]) {
                    now[i].motion = Some(SpringRect::new(tucked(now[i].rect, now[j].base())));
                    now[i].presence = Spring::new(1.0);
                    now[i].shade = Spring::new(0.0);
                    from[i] = true;
                    found = true;
                }
            }
        }
    }
    // Glass that is gone flows into the nearest glass that stays, through
    // gone neighbours that flow there too, or else fades out.
    let mut leaving = std::mem::take(&mut state.pieces);
    if fresh {
        leaving.clear();
    }
    let mut found = true;
    while found {
        found = false;
        for i in 0..leaving.len() {
            if leaving[i].leaving.is_some() {
                continue;
            }
            let rect = leaving[i].base();
            let stays = now.iter().filter(|o| o.joins(&leaving[i])).map(|o| (o.rect.distance(&rect), o.key));
            let through = leaving
                .iter()
                .filter(|o| o.joins(&leaving[i]))
                .filter_map(|o| Some((o.base().distance(&rect), o.leaving.flatten()?)));
            let into = stays.chain(through).filter(|c| c.0 < spacing).min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, key)) = into {
                let p = &mut leaving[i];
                p.motion.get_or_insert_with(|| SpringRect::new(rect));
                p.leaving = Some(Some(key));
                found = true;
            }
        }
    }
    for p in &mut leaving {
        p.leaving.get_or_insert(None);
    }

    // Motion.
    let (arrive, depart) = (ctx.tuning(ARRIVE), ctx.tuning(DEPART));
    let (form, shade) = (ctx.tuning(FORM), ctx.tuning(SHADE));
    let dt = ctx.dt;
    let mut moving = false;
    for p in &mut now {
        moving |= p.shade.step(1.0, shade, dt);
        if let Some(m) = &mut p.motion {
            if m.step_within(p.rect, arrive, arrive, dt, POINTS) {
                moving = true;
            } else {
                p.motion = None;
            }
        }
        moving |= p.presence.step(1.0, form, dt);
    }
    let targets = &mut s.targets;
    for (t, p) in targets.iter_mut().zip(&now) {
        t.1 = p.base();
    }
    leaving.retain_mut(|p| {
        (p.sides, p.blend) = ([0.0; 4], 0.0);
        p.gone_for += dt;
        if p.shade.value > 0.0 {
            moving |= p.shade.step(0.0, shade, dt);
        }
        let into = p.leaving.flatten().and_then(|k| targets.iter().find(|t| t.0 == k));
        let into = into.map(|&(_, to, by)| {
            p.carried += by;
            if let Some(m) = &mut p.motion {
                m.follow(p.rect, p.rect.translate(by));
            }
            to
        });
        match (&mut p.motion, into) {
            (Some(m), Some(to)) => {
                // Springs into the neighbour until it is part of it.
                let going =
                    m.step_within(tucked(p.rect.translate(p.carried), to), depart, depart, dt, POINTS);
                let formed =
                    p.gone_for < FADE_AFTER || (p.presence.step(0.0, form, dt) && p.presence.value > GONE);
                moving |= going || formed;
                going || formed
            }
            _ => {
                // The neighbour went away too, or there was none: fade out.
                p.leaving = Some(None);
                let going = p.presence.step(0.0, form, dt) && p.presence.value > GONE;
                moving |= going;
                going
            }
        }
    });

    // Neighbours flow together and part. The sides that face each other meet
    // half way as they do.
    let (join, flow, stretch) = match ctx.theme.reduce_motion {
        true => (0.0, 0.0, 0.0),
        false => (JOIN * spacing, spacing, STRETCH * spacing),
    };
    let count = now.len() + leaving.len();
    let bonds = &mut s.bonds;
    bonds.clear();
    for i in 0..count {
        for j in i + 1..count {
            let n = now.len();
            let at = |i: usize| if i < n { &now[i] } else { &leaving[i - n] };
            if !at(i).joins(at(j)) {
                continue;
            }
            let (a, b, ka, kb) = (at(i).base(), at(j).base(), at(i).key, at(j).key);
            let gap = a.distance(&b);
            let before = state.bonds.iter().find(|o| (o.a == ka && o.b == kb) || (o.a == kb && o.b == ka));
            let mut merge = before.map_or_else(|| Merge::new(gap), |o| o.merge);
            let tune = |t| ctx.tuning(t);
            // Glass on its way out is one drop with the neighbour it flows
            // into and with the glass that flows there with it, from the
            // moment it sets off. It passes everything else by.
            let (hi, hj) = (at(i).leaving.flatten(), at(j).leaving.flatten());
            moving |= if hi == Some(kb) || hj == Some(ka) || (hi.is_some() && hi == hj) {
                merge.step(gap, 0.0, flow, tune, dt)
            } else if at(i).leaving.is_some() || at(j).leaving.is_some() {
                merge.part(gap, tune, dt)
            } else {
                merge.step(gap, at(i).rect.distance(&at(j).rect), join, tune, dt)
            };
            if gap >= spacing && merge.amount() == 0.0 {
                continue;
            }
            bonds.push(Bond { a: ka, b: kb, merge });
            let reach = merge.amount() * (gap * 0.5).min(stretch);
            for (k, side) in [(i, facing(a, b)), (j, facing(b, a))] {
                let p = if k < n { &mut now[k] } else { &mut leaving[k - n] };
                if reach.abs() > p.sides[side].abs() {
                    p.sides[side] = reach;
                }
                p.blend = p.blend.max(merge.blend());
            }
        }
    }
    std::mem::swap(&mut state.bonds, bonds);
    if moving {
        ctx.request_repaint();
    }
    carry_content(ctx, &mut now, &leaving);

    // Glass that lies close is one draw, whether or not it blends, so nothing
    // changes in the frame it starts to.
    let n = now.len();
    let at = |i: usize| if i < n { &now[i] } else { &leaving[i - n] };
    let group = &mut s.group;
    group.clear();
    group.extend(0..count);
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for i in 0..count {
        for j in i + 1..count {
            if at(i).joins(at(j)) && near(at(i), at(j), spacing) {
                let (a, b) = (root(group, i), root(group, j));
                group[a.max(b)] = a.min(b);
            }
        }
    }
    for i in 0..count {
        group[i] = root(group, i);
    }
    let group = &*group;
    for i in (0..count).filter(|&i| group[i] == i) {
        draw(ctx, (i..count).filter(|&j| group[j] == i).map(at), spacing);
    }

    state.frame = ctx.frame;
    now.append(&mut leaving);
    state.pieces = now;
    s.pieces = leaving;
    items.clear();
    state.items = items;
    state.spare = s;
    ctx.set(id, state);
}

/// Moves the content of every piece with its glass and fades it with the
/// glass, and draws the content of glass that is leaving from its copy.
fn carry_content(ctx: &mut Context, now: &mut [Piece], leaving: &[Piece]) {
    let ppp = ctx.paint.ppp;
    let shift = |s: &mut ShapeInst, by: Vec2, alpha: f32| {
        for (i, v) in s.rect.iter_mut().enumerate() {
            *v += if i % 2 == 0 { by.x } else { by.y };
        }
        s.color[3] *= alpha;
        s.color2[3] *= alpha;
    };
    for p in now.iter_mut() {
        let layer = &mut ctx.paint.layers[p.layer];
        p.kept.extend(p.content.iter().map(|&i| (layer.shapes[i as usize], layer.image_of(i))));
        let by = (p.shown().center() - p.rect.center()) * ppp;
        let alpha = (p.shade.value * p.presence.value).clamp(0.0, 1.0);
        if by == Vec2::ZERO && alpha >= 1.0 {
            continue;
        }
        for &i in &p.content {
            shift(&mut layer.shapes[i as usize], by, alpha);
        }
    }
    for p in leaving {
        let alpha = (p.shade.value * p.presence.value).clamp(0.0, 1.0);
        if alpha <= 0.002 || p.kept.is_empty() {
            continue;
        }
        let by = (p.shown().center() - p.rect.center()) * ppp;
        let mut painter = ctx.painter(p.layer, p.clip);
        for &(s, image) in &p.kept {
            let mut s = s;
            shift(&mut s, by, alpha);
            painter.push(s, image);
        }
    }
}

/// The side of `a` that faces `b`: 0 left, 1 right, 2 top, 3 bottom. It is
/// on the axis along which they lie furthest apart.
fn facing(a: Rect, b: Rect) -> usize {
    let gx = (b.min.x - a.max.x).max(a.min.x - b.max.x);
    let gy = (b.min.y - a.max.y).max(a.min.y - b.max.y);
    let d = b.center() - a.center();
    if gx >= gy { usize::from(d.x > 0.0) } else { 2 + usize::from(d.y > 0.0) }
}

/// Where glass of `rect` hides inside its neighbour `into`: no larger than
/// the neighbour, against the side that faces `rect`.
fn tucked(rect: Rect, into: Rect) -> Rect {
    let size = rect.size().min(into.size());
    let half = size * 0.5;
    let c = rect.center();
    let mut at = vec2(
        within(c.x, into.min.x + half.x, into.max.x - half.x),
        within(c.y, into.min.y + half.y, into.max.y - half.y),
    );
    match facing(into, rect) {
        0 => at.x = into.min.x + half.x,
        1 => at.x = into.max.x - half.x,
        2 => at.y = into.min.y + half.y,
        _ => at.y = into.max.y - half.y,
    }
    Rect::from_center_size(at, size)
}

/// `rect` with its sides moved out by `sides`. Like a drop it keeps its
/// area: stretched one way, it gets thinner the other way.
fn stretched(rect: Rect, sides: &[f32; 4]) -> Rect {
    let [l, r, t, b] = *sides;
    if l == 0.0 && r == 0.0 && t == 0.0 && b == 0.0 {
        return rect;
    }
    let out = Rect { min: rect.min - vec2(l, t), max: rect.max + vec2(r, b) };
    let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
    let (ow, oh) = (out.width().max(1.0), out.height().max(1.0));
    Rect::from_center_size(out.center(), vec2(ow * h / oh, oh * w / ow))
}

/// Turns what the container collected into pieces, with unions joined and
/// every piece given its key.
fn pieces(out: &mut Vec<Piece>, items: &mut Vec<Collected>, paint: &Paint, spare: &mut Spare) {
    // Content goes up to the next glass on the same layer, or to the end.
    let ends = &mut spare.ends;
    ends.clear();
    ends.extend((0..items.len()).map(|i| {
        let l = items[i].layer;
        let next = items[i + 1..].iter().find(|o| o.layer == l).map(|o| o.content);
        next.unwrap_or(paint.layers[l].shapes.len() as u32)
    }));
    let mut list = || {
        let mut l = spare.lists.pop().unwrap_or_default();
        l.clear();
        l
    };
    out.clear();
    for (index, c) in items.drain(..).enumerate() {
        // Shapes painted after the glass and inside it belong to it.
        let inside = c.glass.bounds().expand(2.0);
        let ppp = paint.ppp;
        let shapes = &paint.layers[c.layer].shapes;
        let content = (c.content..ends[index]).filter(|&i| {
            let r = shapes[i as usize].rect;
            inside.contains(vec2(r[0] + r[2], r[1] + r[3]) * (0.5 / ppp))
        });
        if let Some(u) = c.union
            && let Some(p) = out
                .iter_mut()
                .find(|p| p.key == u && p.layer == c.layer && p.glass.material == c.glass.material)
        {
            // One shape of the first member's kind around every member.
            let rect = p.rect.union(c.glass.bounds());
            p.rect = rect;
            let first = p.glass.shapes[0];
            p.glass.shapes.clear();
            p.glass.shapes.push(GlassShape { rect, ..first });
            p.slots.push(c.slot);
            p.content.extend(content);
            p.glass.brightness = p.glass.brightness.max(c.glass.brightness);
            p.glass.glow = strongest(p.glass.glow, c.glass.glow);
            continue;
        }
        let mut key = c.union.or(c.glass.id.map(|i| i.0)).or(c.glass.stat_key).unwrap_or(index as u64);
        // The same widget may paint more than one piece.
        while out.iter().any(|p| p.key == key) {
            key = Id(key).with("again").0;
        }
        let mut glass = c.glass;
        if c.union.is_some() {
            let rect = glass.bounds();
            let first = glass.shapes[0];
            glass.shapes.clear();
            glass.shapes.push(GlassShape { rect, ..first });
        }
        let mut slots = list();
        slots.push(c.slot);
        let mut owned = list();
        owned.extend(content);
        out.push(Piece {
            key,
            rect: glass.bounds(),
            glass,
            layer: c.layer,
            clip: c.clip,
            mask: c.mask,
            opacity: c.opacity,
            slots,
            motion: None,
            presence: Spring::new(1.0),
            leaving: None,
            gone_for: 0.0,
            carried: Vec2::ZERO,
            sides: [0.0; 4],
            blend: 0.0,
            content: owned,
            kept: Vec::new(),
            shade: Spring::new(1.0),
        });
    }
}

/// The piece nearest to piece `i` within `spacing` that `eligible` allows,
/// measured where the widgets put them.
fn nearest(pieces: &[Piece], i: usize, spacing: f32, eligible: impl Fn(usize) -> bool) -> Option<usize> {
    let r = pieces[i].rect;
    (0..pieces.len())
        .filter(|&j| j != i && eligible(j) && pieces[j].joins(&pieces[i]))
        .map(|j| (j, pieces[j].rect.distance(&r)))
        .filter(|&(_, d)| d < spacing)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(j, _)| j)
}

/// Whether two pieces are drawn together: they lie within the spacing, or
/// are still one drop.
fn near(a: &Piece, b: &Piece, spacing: f32) -> bool {
    a.base().distance(&b.base()) < spacing || a.shown().distance(&b.shown()) <= 0.0
}

fn strongest(a: Option<(Vec2, f32)>, b: Option<(Vec2, f32)>) -> Option<(Vec2, f32)> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.1 > x.1 { y } else { x }),
        (x, y) => x.or(y),
    }
}

/// The glass of a piece as it is drawn this frame.
fn shown_glass(p: &Piece) -> Glass {
    let mut g = p.glass.clone();
    let shown = p.shown();
    if shown != p.rect {
        // Every shape keeps its place inside the piece as the piece moves.
        let (from, to) = (p.rect, shown);
        let size = from.size().max(Vec2::splat(1.0));
        let scale = vec2(to.width() / size.x, to.height() / size.y);
        let at = |p: Vec2| to.min + vec2((p.x - from.min.x) * scale.x, (p.y - from.min.y) * scale.y);
        for s in g.shapes.iter_mut() {
            let (min, max) = (at(s.rect.min), at(s.rect.max));
            s.rect = Rect { min, max };
        }
    }
    g.presence *= p.presence.value.clamp(0.0, 1.0);
    g
}

/// Draws a group of pieces that blend: one piece as it is, several as one
/// glass element in the earliest slot any of them kept free.
fn draw<'a>(ctx: &mut Context, members: impl Iterator<Item = &'a Piece> + Clone, spacing: f32) {
    let Some(first) = members.clone().next() else { return };
    let lead = members.clone().filter(|p| !p.slots.is_empty()).min_by_key(|p| p.slots[0]).unwrap_or(first);
    let mut glass = shown_glass(lead);
    if members.clone().nth(1).is_some() {
        // Where shapes lie over each other their outlines face the same way,
        // so the blend in the shader leaves them as they are and only
        // bridges the gaps between them.
        glass.fuse = spacing;
        // Every piece keeps its own press. The element has the optics of the
        // strongest one, and each shape its share of them.
        let rest = lead.glass.at_rest();
        let raised = |p: &Piece| {
            let m = &p.glass.material;
            (m.refraction / rest.refraction.max(1e-3), m.shadow / rest.shadow.max(1e-3))
        };
        let most = members.clone().map(raised).fold((1.0f32, 1.0f32), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        glass.material = rest;
        glass.material.refraction *= most.0;
        glass.material.shadow *= most.1;
        glass.shapes.clear();
        glass.parts.clear();
        for p in std::iter::once(lead).chain(members.filter(|p| !std::ptr::eq(*p, lead))) {
            let g = shown_glass(p);
            let (refraction, shadow) = raised(p);
            // Glass of several shapes keeps its own blend between them.
            let own = if g.shapes.len() > 1 { (g.fuse / spacing.max(1e-3)).min(1.0) } else { 0.0 };
            let part = GlassPart {
                fuse: p.blend.max(own),
                refraction: if rest.refraction > 0.0 { refraction / most.0 } else { 1.0 },
                shadow: if rest.shadow > 0.0 { shadow / most.1 } else { 1.0 },
                brightness: g.brightness,
                glow: g.glow,
            };
            glass.parts.extend(g.shapes.iter().map(|_| part));
            glass.shapes.extend(g.shapes.iter().copied());
            glass.presence = glass.presence.max(g.presence);
            glass.brightness = glass.brightness.max(g.brightness);
            glass.glow = strongest(glass.glow, g.glow);
        }
        spread_light(&mut glass.parts);
    }
    let slot = lead.slots.iter().copied().min();
    if let Some(outer) = ctx.paint.collect.last_mut() {
        // Inside another container: hand the result on.
        let slot = match slot {
            Some(s) => s,
            None => ctx.paint.layers[lead.layer].reserve_glass(),
        };
        outer.items.push(Collected {
            glass,
            layer: lead.layer,
            slot,
            clip: lead.clip,
            mask: lead.mask,
            opacity: lead.opacity,
            union: outer.union,
            content: ctx.paint.layers[lead.layer].shapes.len() as u32,
        });
        return;
    }
    let mut painter = ctx.painter(lead.layer, lead.clip);
    painter.mask = lead.mask;
    painter.opacity = lead.opacity;
    match slot {
        Some(s) => painter.glass_into(s, &glass),
        None => painter.glass(&glass),
    }
}

/// Lets the light of a press run over into the glass it is one drop with.
fn spread_light(parts: &mut [GlassPart]) {
    let Some(from) = parts.iter().copied().max_by(|a, b| {
        let light = |p: &GlassPart| p.glow.map_or(0.0, |g| g.1);
        light(a).total_cmp(&light(b))
    }) else {
        return;
    };
    let Some((at, light)) = from.glow else { return };
    for p in parts {
        let light = light * p.fuse.min(from.fuse);
        if light > p.glow.map_or(0.0, |g| g.1) {
            p.glow = Some((at, light));
            p.brightness = p.brightness.max(from.brightness * p.fuse.min(from.fuse));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::geometry::{rect, vec2};
    use crate::material::Corner;
    use crate::widgets::panel::region;

    /// Draws glass at `rects` inside a container of spacing 12, the rects with
    /// a union id joined, and returns the glass draws of the frame as their
    /// shapes and presence.
    fn frame(ctx: &mut Context, rects: &[(u64, Rect, Option<u64>)]) -> Vec<(Vec<Rect>, f32)> {
        let t = ctx.time + 1.0 / 60.0;
        ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, &[]);
        region(ctx, "page", rect(0.0, 0.0, 800.0, 600.0), |ui| {
            GlassContainer::new("c").spacing(12.0).show(ui, |ui| {
                for &(id, r, union) in rects {
                    let m = ui.ctx.theme.regular;
                    let g = Glass::new(r, Corner::Capsule, m).id(id);
                    match union {
                        Some(u) => GlassContainer::union(ui, u, |ui| ui.painter().glass(&g)),
                        None => ui.painter().glass(&g),
                    }
                    // Its content: a dot in the middle.
                    ui.painter().fill(Rect::from_center_size(r.center(), vec2(4.0, 4.0)), 0.0, Color::BLACK);
                }
            });
        });
        ctx.end_frame();
        let d = &ctx.paint.data;
        d.glasses
            .iter()
            .map(|g| {
                let shapes = d.gshapes[g.shape_start as usize..(g.shape_start + g.shape_count) as usize]
                    .iter()
                    .map(|s| {
                        Rect::from_center_size(
                            vec2(s.center[0], s.center[1]),
                            vec2(s.half[0], s.half[1]) * 2.0,
                        )
                    })
                    .collect();
                (shapes, g.opacity)
            })
            .collect()
    }

    fn near(a: Rect, b: Rect) -> bool {
        (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5
    }

    const A: Rect = rect(100.0, 100.0, 44.0, 44.0);
    const NEXT: Rect = rect(150.0, 100.0, 44.0, 44.0);
    const FAR: Rect = rect(400.0, 100.0, 44.0, 44.0);

    #[test]
    fn far_glass_stays_apart_and_close_glass_blends() {
        let mut ctx = Context::new();
        let drawn = frame(&mut ctx, &[(1, A, None), (2, FAR, None)]);
        assert_eq!(drawn.len(), 2);
        assert!(drawn.iter().all(|d| d.0.len() == 1 && d.1 == 1.0));
        let drawn = frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].0.len(), 2);
    }

    #[test]
    fn a_union_is_one_shape_around_its_members() {
        let mut ctx = Context::new();
        let drawn = frame(&mut ctx, &[(1, A, Some(9)), (2, FAR, Some(9))]);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].0.len(), 1);
        assert!(near(drawn[0].0[0], A.union(FAR)));
    }

    #[test]
    fn new_glass_splits_off_its_neighbour() {
        let mut ctx = Context::new();
        frame(&mut ctx, &[(1, A, None)]);
        let drawn = frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        // It starts tucked inside the glass it comes from.
        assert_eq!(drawn.len(), 1);
        let b = drawn[0].0[1];
        assert!(A.contains(b.center()));
        for _ in 0..150 {
            frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        }
        let drawn = frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        assert!(near(drawn[0].0[1], NEXT));
        assert!(!ctx.wants_repaint());
    }

    /// The dots drawn in the frame: their centers and opacity.
    fn dots(ctx: &Context) -> Vec<(Vec2, f32)> {
        let shapes = ctx.paint.data.shapes.iter();
        let dots = shapes.filter(|s| (s.rect[2] - s.rect[0] - 4.0).abs() < 0.01);
        dots.map(|s| (vec2(s.rect[0] + s.rect[2], s.rect[1] + s.rect[3]) * 0.5, s.color[3])).collect()
    }

    #[test]
    fn content_moves_and_fades_with_its_glass() {
        let mut ctx = Context::new();
        frame(&mut ctx, &[(1, A, None)]);
        frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        // The dot of the new glass starts inside A, hidden, and follows it out.
        let d = dots(&ctx);
        assert_eq!(d.len(), 2);
        assert!(A.contains(d[1].0) && d[1].1 < 0.5);
        for _ in 0..150 {
            frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        }
        let d = dots(&ctx);
        assert!((d[1].0 - NEXT.center()).length() < 0.01 && d[1].1 == 1.0);
        // Gone: its dot is still drawn while the glass flows back, then not.
        frame(&mut ctx, &[(1, A, None)]);
        assert_eq!(dots(&ctx).len(), 2);
        for _ in 0..150 {
            frame(&mut ctx, &[(1, A, None)]);
        }
        assert_eq!(dots(&ctx).len(), 1);
        // Far glass fades its content in with its glass.
        frame(&mut ctx, &[(1, A, None), (3, FAR, None)]);
        let d = dots(&ctx);
        assert!((d[1].0 - FAR.center()).length() < 0.01 && d[1].1 < 0.5);
    }

    /// How far each shape of the first glass drawn blends with the others.
    fn blends(ctx: &Context) -> Vec<f32> {
        let d = &ctx.paint.data;
        let g = &d.glasses[0];
        let shapes = g.shape_start as usize..(g.shape_start + g.shape_count) as usize;
        d.gshapes[shapes].iter().map(|s| s.fuse).collect()
    }

    #[test]
    fn glass_at_rest_keeps_its_shape() {
        // However close it lies: no neck and no pull towards each other.
        for gap in [0.5, 2.0, 5.0, 8.0] {
            let mut ctx = Context::new();
            let b = A.translate(vec2(A.width() + gap, 0.0));
            for _ in 0..3 {
                let drawn = frame(&mut ctx, &[(1, A, None), (2, b, None)]);
                assert!(near(drawn[0].0[0], A) && near(drawn[0].0[1], b));
                assert_eq!(blends(&ctx), [0.0, 0.0]);
            }
            assert!(!ctx.wants_repaint());
        }
    }

    #[test]
    fn a_press_merges_close_glass_and_the_release_parts_it_without_a_jump() {
        use crate::widgets::press::PressEffect;
        let mut ctx = Context::new();
        let mut press = Spring::new(0.0);
        let mut last: Option<(Vec<[f32; 4]>, Vec<f32>)> = None;
        let mut merged = 0.0f32;
        for i in 0..240 {
            let held = (30..120).contains(&i);
            press.step(held as u32 as f32, Tuning::new(0.24, 0.78), 1.0 / 60.0);
            let t = ctx.time + 1.0 / 60.0;
            ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, &[]);
            region(&mut ctx, "page", rect(0.0, 0.0, 800.0, 600.0), |ui| {
                GlassContainer::new("c").spacing(12.0).show(ui, |ui| {
                    let m = ui.ctx.theme.regular;
                    let effect = PressEffect {
                        rect: NEXT.expand(3.5 * press.value),
                        scale: 1.0,
                        amount: press.value,
                        hover: 0.0,
                        bend: 0.0,
                        glow: None,
                    };
                    let mut pressed = Glass::new(effect.rect, Corner::Capsule, m).id(2);
                    effect.apply(&mut pressed);
                    ui.painter().glass(&Glass::new(A, Corner::Capsule, m).id(1));
                    ui.painter().glass(&pressed);
                });
            });
            ctx.end_frame();
            let d = &ctx.paint.data;
            assert_eq!(d.glasses.len(), 1, "one surface in every frame");
            let shapes: Vec<_> =
                d.gshapes.iter().map(|s| [s.center[0], s.center[1], s.half[0], s.half[1]]).collect();
            let now = (shapes, blends(&ctx));
            if let Some(last) = &last {
                for (a, b) in now.0.iter().flatten().zip(last.0.iter().flatten()) {
                    assert!((a - b).abs() < 1.2, "a side jumps from {b} to {a} in frame {i}");
                }
                for (a, b) in now.1.iter().zip(&last.1) {
                    assert!((a - b).abs() < 0.4, "the blend jumps from {b} to {a} in frame {i}");
                }
            }
            if i == 119 {
                merged = now.1[0];
            }
            last = Some(now);
        }
        assert_eq!(merged, 1.0, "one drop while held");
        assert_eq!(blends(&ctx), [0.0, 0.0], "two pieces again");
        assert!(!ctx.wants_repaint());
    }

    #[test]
    fn parting_glass_stretches_snaps_and_ripples() {
        let mut ctx = Context::new();
        let at = |gap: f32| A.translate(vec2(A.width() + gap, 0.0));
        // The side of the moving glass that faces A, against where it is put.
        let side = |drawn: &[(Vec<Rect>, f32)], b: Rect| {
            let shapes = drawn.iter().flat_map(|d| d.0.iter());
            let s = shapes.min_by(|x, y| {
                (x.center() - b.center()).length().total_cmp(&(y.center() - b.center()).length())
            });
            b.min.x - s.unwrap().min.x
        };
        frame(&mut ctx, &[(1, A, None), (2, at(0.0), None)]);
        let (mut stretched, mut rippled, mut gap) = (0.0f32, 0.0f32, 0.0);
        while gap < 20.0 {
            gap += 0.5;
            let drawn = frame(&mut ctx, &[(1, A, None), (2, at(gap), None)]);
            stretched = stretched.max(side(&drawn, at(gap)));
            rippled = rippled.min(side(&drawn, at(gap)));
        }
        assert!(stretched > 0.5, "the side follows A while the neck holds");
        for _ in 0..150 {
            let drawn = frame(&mut ctx, &[(1, A, None), (2, at(gap), None)]);
            rippled = rippled.min(side(&drawn, at(gap)));
        }
        assert!(rippled < -0.1, "the side springs back past its place");
        let drawn = frame(&mut ctx, &[(1, A, None), (2, at(gap), None)]);
        assert_eq!(side(&drawn, at(gap)), 0.0);
        assert!(!ctx.wants_repaint());
    }

    #[test]
    fn far_glass_forms_and_fades() {
        let mut ctx = Context::new();
        frame(&mut ctx, &[(1, A, None)]);
        let drawn = frame(&mut ctx, &[(1, A, None), (2, FAR, None)]);
        assert_eq!(drawn.len(), 2);
        assert!(drawn[1].1 < 0.5);
        for _ in 0..90 {
            frame(&mut ctx, &[(1, A, None), (2, FAR, None)]);
        }
        let drawn = frame(&mut ctx, &[(1, A, None), (2, FAR, None)]);
        assert!(near(drawn[1].0[0], FAR) && drawn[1].1 > 0.99);
        // Gone: it fades where it was, then is no longer drawn.
        let drawn = frame(&mut ctx, &[(1, A, None)]);
        assert_eq!(drawn.len(), 2);
        assert!(near(drawn[1].0[0], FAR) && drawn[1].1 < 1.0);
        for _ in 0..90 {
            frame(&mut ctx, &[(1, A, None)]);
        }
        assert_eq!(frame(&mut ctx, &[(1, A, None)]).len(), 1);
    }

    #[test]
    fn gone_glass_flows_into_its_neighbour() {
        let mut ctx = Context::new();
        for _ in 0..3 {
            frame(&mut ctx, &[(1, A, None), (2, NEXT, None)]);
        }
        let drawn = frame(&mut ctx, &[(1, A, None)]);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].0.len(), 2);
        let mut frames = 0;
        while frame(&mut ctx, &[(1, A, None)])[0].0.len() == 2 {
            frames += 1;
            assert!(frames < 120, "never merged");
        }
    }

    /// Four pieces in a row `gap` points apart inside a container of
    /// `spacing`, the last two only while `more`. Returns the shapes with
    /// their blend in the order of the draw.
    fn row(ctx: &mut Context, gap: f32, spacing: f32, more: bool) -> Vec<(Rect, f32)> {
        let t = ctx.time + 1.0 / 60.0;
        ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, &[]);
        region(ctx, "page", rect(0.0, 0.0, 800.0, 600.0), |ui| {
            GlassContainer::new("c").spacing(spacing).show(ui, |ui| {
                for i in 0..if more { 4 } else { 2 } {
                    let m = ui.ctx.theme.regular;
                    let r = A.translate(vec2((A.width() + gap) * i as f32, 0.0));
                    ui.painter().glass(&Glass::new(r, Corner::Capsule, m).id(i));
                }
            });
        });
        ctx.end_frame();
        let shapes = ctx.paint.data.gshapes.iter();
        shapes
            .map(|s| {
                let size = vec2(s.half[0], s.half[1]) * 2.0;
                (Rect::from_center_size(vec2(s.center[0], s.center[1]), size), s.fuse)
            })
            .collect()
    }

    #[test]
    fn leaving_glass_joins_only_the_neighbour_it_flows_into() {
        for (gap, spacing) in [(4.0, 16.0), (10.0, 16.0), (10.0, 24.0), (10.0, 40.0), (2.0, 40.0)] {
            let mut ctx = Context::new();
            for _ in 0..3 {
                row(&mut ctx, gap, spacing, true);
            }
            let mut joined_at = None;
            for i in 0..200 {
                let drawn = row(&mut ctx, gap, spacing, false);
                // The first piece takes no part, in any frame.
                let first = drawn.iter().find(|s| near(s.0, A)).copied();
                assert_eq!(first.map(|s| s.1), Some(0.0), "gap {gap}, spacing {spacing}, frame {i}");
                // The liquid is there before the outlines cross.
                if drawn.len() == 4 && joined_at.is_none() && drawn[2].0.distance(&drawn[1].0) <= 0.0 {
                    joined_at = Some(drawn[2].1);
                }
            }
            assert!(gap < 4.0 || joined_at.unwrap() > 0.5, "gap {gap}, spacing {spacing}: {joined_at:?}");
            assert_eq!(row(&mut ctx, gap, spacing, false).len(), 2);
            assert!(!ctx.wants_repaint());
        }
    }

    #[test]
    fn glass_that_comes_and_goes_moves_along_with_its_page() {
        // The same motion on a page at rest and on one that scrolls.
        let run = |speed: f32| {
            let mut ctx = Context::new();
            let mut seen = Vec::new();
            for i in 0..120 {
                let by = vec2(0.0, speed * i as f32);
                let mut rects = vec![(1, A.translate(by), None)];
                if (3..60).contains(&i) {
                    rects.push((2, NEXT.translate(by), None));
                }
                let drawn = frame(&mut ctx, &rects);
                let shapes = drawn.iter().flat_map(|d| d.0.iter());
                seen.push(shapes.map(|r| r.translate(-by)).collect::<Vec<_>>());
            }
            seen
        };
        for (i, (still, moved)) in run(0.0).iter().zip(&run(3.0)).enumerate() {
            assert_eq!(still.len(), moved.len(), "frame {i}");
            assert!(still.iter().zip(moved).all(|(a, b)| near(*a, *b)), "frame {i}: {still:?} {moved:?}");
        }
    }

    #[test]
    fn glass_outside_a_container_is_unchanged() {
        let mut ctx = Context::new();
        frame(&mut ctx, &[(1, A, None), (2, FAR, None)]);
        let inside: Vec<_> = ctx.paint.data.glasses.iter().map(|g| bytemuck::bytes_of(g).to_vec()).collect();
        let t = ctx.time + 1.0 / 60.0;
        ctx.begin_frame(vec2(800.0, 600.0), 1.0, t, &[]);
        region(&mut ctx, "page", rect(0.0, 0.0, 800.0, 600.0), |ui| {
            for (id, r) in [(1u64, A), (2, FAR)] {
                let m = ui.ctx.theme.regular;
                ui.painter().glass(&Glass::new(r, Corner::Capsule, m).id(id));
            }
        });
        ctx.end_frame();
        let outside: Vec<_> = ctx.paint.data.glasses.iter().map(|g| bytemuck::bytes_of(g).to_vec()).collect();
        assert_eq!(inside, outside);
    }
}
