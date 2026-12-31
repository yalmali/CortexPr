//! Painting: shapes, text, images, masks and glass. Widgets paint in points.
//! The draw list stores pixels, ready for the GPU.

use std::rc::Rc;

use bytemuck::{Pod, Zeroable};

use crate::color::Color;
use crate::geometry::{Rect, Vec2, lerp, smoothstep, vec2};
use crate::icon::Icon;
use crate::material::{Corner, Glass, Material};
use crate::text::{MAX_RASTER_PX, TextEngine, TextLayout};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub(crate) struct ShapeInst {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub color2: [f32; 4],
    pub radius: [f32; 2],
    pub stroke: f32,
    pub soft: f32,
    pub clip: [f32; 4],
    pub kind: u32,
    pub mask: u32,
    pub power: f32,
    /// [`Corner::packed`].
    pub corners: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub(crate) struct MaskInst {
    pub rect: [f32; 4],
    pub radius: [f32; 2],
    pub power: f32,
    pub invert: f32,
    pub feather: [f32; 4],
    /// Number of the mask this one is combined with. 0 is none.
    pub parent: u32,
    /// [`Corner::packed`].
    pub corners: u32,
    pub pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub(crate) struct GShapeInst {
    pub center: [f32; 2],
    pub half: [f32; 2],
    pub radius: [f32; 2],
    pub power: f32,
    /// [`Corner::packed`].
    pub corners: u32,
    pub tint: [f32; 4],
    /// Share of the blend of the element, of its refraction and its shadow,
    /// from [`GlassPart`](crate::material::GlassPart).
    pub fuse: f32,
    pub refraction: f32,
    pub shadow: f32,
    pub brightness: f32,
    /// Where a press lights the shape and how strongly.
    pub glow_pos: [f32; 2],
    pub glow: f32,
    pub pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub(crate) struct GlassInst {
    pub bounds: [f32; 4],
    pub clip: [f32; 4],
    pub tint: [f32; 4],
    pub shape_start: u32,
    pub shape_count: u32,
    pub mask: u32,
    pub fuse: f32,
    pub inner_amount: f32,
    pub inner_height: f32,
    pub outer_amount: f32,
    pub outer_height: f32,
    pub dispersion: f32,
    pub blur: f32,
    pub magnify: f32,
    pub opacity: f32,
    pub face_lo: f32,
    pub face_hi: f32,
    pub saturation: f32,
    pub light_bend: f32,
    pub rim: f32,
    pub rim_width: f32,
    pub dark_edge: f32,
    pub light_spill: f32,
    pub inner_glow: f32,
    pub inner_shadow: f32,
    pub brightness: f32,
    pub rim_base: f32,
    pub pinch: f32,
    pub pinch_width: f32,
    pub origin: [f32; 2],
    pub shadow: f32,
    pub shadow_radius: f32,
    pub shadow_y: f32,
    pub shadow_tint: f32,
    pub glow_pos: [f32; 2],
    pub glow: f32,
    pub glow_radius: f32,
    pub edge_sides: f32,
    pub face_slope: f32,
    pub across: f32,
    pub shadow_hollow: f32,
    /// The inside of the body drawn at half resolution, in pixels. Set by the
    /// renderer; empty when the glass is drawn at full resolution.
    pub interior: [f32; 4],
    pub haze: f32,
    pub haze_radius: f32,
    pub pad: [f32; 2],
}

/// How much the haze of glass grows over the whole of [`Theme::glass_tint`],
/// and where it stops: 0.42 at the clear end of the bars, and a trace of the
/// sharp picture left from about two thirds on. Measured on the settings page
/// of iOS 27.
///
/// [`Theme::glass_tint`]: crate::Theme::glass_tint
const HAZE_RANGE: f32 = 0.78;
const HAZE_MOST: f32 = 0.9;

/// What black and white turn into on fully tinted glass, and how much color
/// it keeps on light and on dark glass. Measured on the settings page of
/// iOS 27.
const TINTED_LIGHT: (f32, f32) = (0.689, 0.998);
const TINTED_DARK: (f32, f32) = (0.145, 0.42);
const TINTED_COLOR: (f32, f32) = (0.556, 0.42);

pub(crate) const RRECT: u32 = 0;
pub(crate) const GLYPH: u32 = 1;
const SPRITE: u32 = 2;
pub(crate) const IMAGE: u32 = 3;
const ARC: u32 = 4;
const LINE: u32 = 5;

/// Handle to an uploaded image. Index 0 is a white pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct ImageId(pub u32);

#[derive(Clone, Copy, Debug)]
pub(crate) enum Cmd {
    Shapes { start: u32, end: u32, image: ImageId },
    Glass { index: u32, probe: u32 },
}

#[derive(Default)]
pub(crate) struct LayerList {
    pub shapes: Vec<ShapeInst>,
    pub glasses: Vec<(GlassInst, Option<u64>)>,
    /// (is_glass, index, image)
    order: Vec<(bool, u32, ImageId)>,
}

impl LayerList {
    /// Adds an empty glass draw to the end of the layer and returns its
    /// index, for a container to fill in later.
    pub(crate) fn reserve_glass(&mut self) -> u32 {
        let slot = self.glasses.len() as u32;
        self.order.push((true, slot, ImageId(0)));
        self.glasses.push((GlassInst::zeroed(), None));
        slot
    }

    fn clear(&mut self) {
        self.shapes.clear();
        self.glasses.clear();
        self.order.clear();
    }

    /// The image the shape at `index` is drawn with.
    pub(crate) fn image_of(&self, index: u32) -> ImageId {
        self.order.iter().rev().find(|o| !o.0 && o.1 == index).map_or(ImageId(0), |o| o.2)
    }
}

/// Flattened frame, consumed by the renderer.
#[derive(Default)]
pub(crate) struct DrawData {
    pub shapes: Vec<ShapeInst>,
    pub glasses: Vec<GlassInst>,
    pub gshapes: Vec<GShapeInst>,
    pub masks: Vec<MaskInst>,
    pub cmds: Vec<Cmd>,
    /// Keys of measured elements, in probe order.
    pub probes: Vec<(u64, [f32; 4])>,
    pub clear: [f32; 4],
    pub light: [f32; 2],
    pub time: f32,
    pub ppp: f32,
    pub quality: crate::gpu::Quality,
}

/// Glass painted inside a [`GlassContainer`](crate::widgets::container::GlassContainer),
/// set aside until the container has seen all of it.
pub(crate) struct Collected {
    pub glass: Glass,
    pub layer: usize,
    /// Index into the layer's glass list, kept free for the result.
    pub slot: u32,
    pub clip: Rect,
    pub mask: u32,
    pub opacity: f32,
    /// The union the glass joins, from [`Paint::collect`].
    pub union: Option<u64>,
    /// Index into the layer's shapes where the content painted after the
    /// glass starts: its icon or label.
    pub content: u32,
}

/// The glass of one open container, and the union its content paints into.
#[derive(Default)]
pub(crate) struct Collector {
    pub items: Vec<Collected>,
    pub union: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Paint {
    pub ppp: f32,
    pub layers: Vec<LayerList>,
    /// Open glass containers, innermost last. Glass painted while one is open
    /// goes to it instead of the draw list.
    pub collect: Vec<Collector>,
    pub data: DrawData,
    /// Global material adjustments, from the theme.
    pub glass_tint: f32,
    pub reduce_transparency: bool,
    pub increase_contrast: bool,
    /// The theme is dark: glass that does not say otherwise is dark too.
    pub dark: bool,
}

impl Paint {
    pub fn begin(&mut self, ppp: f32) {
        self.ppp = ppp;
        self.collect.clear();
        self.layers.iter_mut().for_each(LayerList::clear);
        let d = &mut self.data;
        d.shapes.clear();
        d.glasses.clear();
        d.gshapes.clear();
        d.masks.clear();
        d.cmds.clear();
        d.probes.clear();
    }

    pub fn ensure_layer(&mut self, i: usize) {
        while self.layers.len() <= i {
            self.layers.push(LayerList::default());
        }
    }

    /// Concatenate layers in the given order.
    pub fn flatten(&mut self, order: &[usize]) {
        let d = &mut self.data;
        for &li in order {
            let l = &self.layers[li];
            for &(is_glass, idx, image) in &l.order {
                if is_glass {
                    let (g, key) = l.glasses[idx as usize];
                    // A slot a container left empty.
                    if g.shape_count == 0 {
                        continue;
                    }
                    let index = d.glasses.len() as u32;
                    d.glasses.push(g);
                    let probe = match key {
                        Some(k) => {
                            let s = d.gshapes[g.shape_start as usize];
                            d.probes.push((
                                k,
                                [
                                    s.center[0] - s.half[0],
                                    s.center[1] - s.half[1],
                                    s.center[0] + s.half[0],
                                    s.center[1] + s.half[1],
                                ],
                            ));
                            d.probes.len() as u32 - 1
                        }
                        None => u32::MAX,
                    };
                    d.cmds.push(Cmd::Glass { index, probe });
                } else {
                    let at = d.shapes.len() as u32;
                    d.shapes.push(l.shapes[idx as usize]);
                    if let Some(Cmd::Shapes { end, image: im, .. }) = d.cmds.last_mut()
                        && *end == at
                        && (*im == image || image.0 == u32::MAX || im.0 == u32::MAX)
                    {
                        *end += 1;
                        if im.0 == u32::MAX {
                            *im = image;
                        }
                    } else {
                        d.cmds.push(Cmd::Shapes { start: at, end: at + 1, image });
                    }
                }
            }
        }
        for c in &mut d.cmds {
            if let Cmd::Shapes { image, .. } = c
                && image.0 == u32::MAX
            {
                *image = ImageId(0);
            }
        }
    }
}

/// Where the paint of one layer stood at a moment, for
/// [`Paint::transform_since`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaintMark {
    layer: usize,
    order: usize,
    masks: usize,
}

impl Paint {
    /// Marks how far `layer` is painted now.
    pub(crate) fn mark(&mut self, layer: usize) -> PaintMark {
        self.ensure_layer(layer);
        PaintMark { layer, order: self.layers[layer].order.len(), masks: self.data.masks.len() }
    }

    /// Scales everything painted into the layer of `mark` since then by
    /// `scale` around `from`, and moves `from` to `to`, all in pixels:
    /// shapes, text, images and glass, with their clips and the masks made
    /// for them. Glass that a container has not filled in yet is left as it
    /// is.
    pub(crate) fn transform_since(&mut self, mark: PaintMark, from: Vec2, to: Vec2, scale: f32) {
        let s = scale;
        let at = |x: f32, y: f32| [to.x + (x - from.x) * s, to.y + (y - from.y) * s];
        let rect = |r: [f32; 4]| {
            let (a, b) = (at(r[0], r[1]), at(r[2], r[3]));
            [a[0], a[1], b[0], b[1]]
        };
        let first_mask = mark.masks as u32;
        let mut masks: Vec<u32> = Vec::new();
        let keep = |masks: &mut Vec<u32>, m: u32| {
            if m > first_mask && !masks.contains(&m) {
                masks.push(m);
            }
        };
        let Paint { layers, data, .. } = self;
        let l = &mut layers[mark.layer];
        for &(is_glass, idx, _) in &l.order[mark.order.min(l.order.len())..] {
            if is_glass {
                let (g, _) = &mut l.glasses[idx as usize];
                if g.shape_count == 0 {
                    continue;
                }
                g.bounds = rect(g.bounds);
                g.clip = rect(g.clip);
                let o = at(g.origin[0], g.origin[1]);
                g.origin = o;
                let p = at(g.glow_pos[0], g.glow_pos[1]);
                g.glow_pos = p;
                for v in [
                    &mut g.fuse,
                    &mut g.inner_amount,
                    &mut g.inner_height,
                    &mut g.outer_amount,
                    &mut g.outer_height,
                    &mut g.blur,
                    &mut g.haze_radius,
                    &mut g.rim_width,
                    &mut g.pinch,
                    &mut g.pinch_width,
                    &mut g.shadow_radius,
                    &mut g.shadow_y,
                    &mut g.glow_radius,
                ] {
                    *v *= s;
                }
                let shapes = g.shape_start as usize..(g.shape_start + g.shape_count) as usize;
                for sh in &mut data.gshapes[shapes] {
                    sh.center = at(sh.center[0], sh.center[1]);
                    sh.half = [sh.half[0] * s, sh.half[1] * s];
                    sh.radius = [sh.radius[0] * s, sh.radius[1] * s];
                    sh.glow_pos = at(sh.glow_pos[0], sh.glow_pos[1]);
                }
                keep(&mut masks, g.mask);
            } else {
                let sh = &mut l.shapes[idx as usize];
                sh.rect = rect(sh.rect);
                sh.clip = rect(sh.clip);
                // The radius of an arc holds its angles.
                if sh.kind != ARC {
                    sh.radius = [sh.radius[0] * s, sh.radius[1] * s];
                }
                sh.stroke *= s;
                sh.soft *= s;
                keep(&mut masks, sh.mask);
            }
        }
        // Masks made for the content, and the masks they are combined with
        // that were made for it too.
        let mut i = 0;
        while i < masks.len() {
            let parent = data.masks[masks[i] as usize - 1].parent;
            keep(&mut masks, parent);
            i += 1;
        }
        for m in masks {
            let k = &mut data.masks[m as usize - 1];
            k.rect = rect(k.rect);
            k.radius = [k.radius[0] * s, k.radius[1] * s];
            k.feather = k.feather.map(|f| f * s);
        }
    }
}

/// How far the lists that all layers point into were filled at a moment:
/// the masks and the shapes of glass.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ListMark {
    masks: usize,
    gshapes: usize,
}

/// What everything painted by a nested window is held to in the window
/// around it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inset {
    pub layer: usize,
    pub clip: Rect,
    /// A mask of the outer window, 0 for none.
    pub mask: u32,
    pub opacity: f32,
}

impl Paint {
    pub(crate) fn mark_all(&self) -> ListMark {
        ListMark { masks: self.data.masks.len(), gshapes: self.data.gshapes.len() }
    }

    /// Starts a nested window over: empties its layers and drops what it
    /// added to the shared lists since `mark`.
    pub(crate) fn restart(&mut self, ppp: f32, mark: ListMark) {
        self.ppp = ppp;
        self.collect.clear();
        self.layers.iter_mut().for_each(LayerList::clear);
        self.data.masks.truncate(mark.masks);
        self.data.gshapes.truncate(mark.gshapes);
    }

    /// Moves everything a nested window painted into its layers, from the
    /// bottom up in `order`, into one layer of this window. `offset` is where
    /// the nested window starts, in pixels.
    pub(crate) fn absorb(
        &mut self,
        from: &mut Paint,
        order: &[usize],
        mark: ListMark,
        inset: Inset,
        offset: Vec2,
    ) {
        let Inset { layer, clip, mask, opacity } = inset;
        let ppp = self.ppp;
        let outer = [clip.min.x * ppp, clip.min.y * ppp, clip.max.x * ppp, clip.max.y * ppp];
        let by = |r: [f32; 4]| [r[0] + offset.x, r[1] + offset.y, r[2] + offset.x, r[3] + offset.y];
        let cut = |r: [f32; 4]| {
            let r = by(r);
            [r[0].max(outer[0]), r[1].max(outer[1]), r[2].min(outer[2]), r[3].min(outer[3])]
        };
        for m in &mut self.data.masks[mark.masks..] {
            m.rect = by(m.rect);
            if m.parent == 0 {
                m.parent = mask;
            }
        }
        for s in &mut self.data.gshapes[mark.gshapes..] {
            s.center = [s.center[0] + offset.x, s.center[1] + offset.y];
        }
        self.ensure_layer(layer);
        let into = &mut self.layers[layer];
        for &i in order {
            let l = &from.layers[i];
            for &(is_glass, index, image) in &l.order {
                if is_glass {
                    let mut g = l.glasses[index as usize].0;
                    if g.shape_count == 0 {
                        continue;
                    }
                    g.bounds = by(g.bounds);
                    g.clip = cut(g.clip);
                    g.origin = [g.origin[0] + offset.x, g.origin[1] + offset.y];
                    g.glow_pos = [g.glow_pos[0] + offset.x, g.glow_pos[1] + offset.y];
                    g.opacity *= opacity;
                    if g.mask == 0 {
                        g.mask = mask;
                    }
                    into.order.push((true, into.glasses.len() as u32, image));
                    // Not measured: the key belongs to the widget at full size.
                    into.glasses.push((g, None));
                } else {
                    let mut s = l.shapes[index as usize];
                    s.rect = by(s.rect);
                    s.clip = cut(s.clip);
                    s.color[3] *= opacity;
                    s.color2[3] *= opacity;
                    if s.mask == 0 {
                        s.mask = mask;
                    }
                    into.order.push((false, into.shapes.len() as u32, image));
                    into.shapes.push(s);
                }
            }
        }
    }
}

/// Marks a shape that does not care which image is bound.
const ANY_IMAGE: ImageId = ImageId(u32::MAX);

/// Draws shapes, text, images and glass into one layer. Get one from
/// [`Ui::painter`](crate::Ui::painter) or
/// [`Context::painter`](crate::Context::painter). All positions are in points.
pub struct Painter<'a> {
    pub(crate) paint: &'a mut Paint,
    pub(crate) text: &'a mut TextEngine,
    /// The layer painted into.
    pub layer: usize,
    /// Nothing is painted outside this rectangle.
    pub clip: Rect,
    /// Mask applied to everything painted. 0 is none.
    pub mask: u32,
    /// Opacity of everything painted, from 0 to 1.
    pub opacity: f32,
    /// Inside [`Context::hidden`](crate::Context::hidden): nothing is painted.
    pub(crate) hidden: bool,
    /// Blur of the glyphs being drawn, in pixels. Set by `text_blurred`.
    pub(crate) text_soft: f32,
    /// Height of text around the origin it is scaled about, 1 at rest.
    pub(crate) text_squash: f32,
}

/// How far the edges of a mask fade out, in points. 0 is a hard edge.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feather {
    /// Fade at the left edge.
    pub left: f32,
    /// Fade at the top edge.
    pub top: f32,
    /// Fade at the right edge.
    pub right: f32,
    /// Fade at the bottom edge.
    pub bottom: f32,
}

impl Painter<'_> {
    fn px(&self, r: Rect) -> [f32; 4] {
        let s = self.paint.ppp;
        [r.min.x * s, r.min.y * s, r.max.x * s, r.max.y * s]
    }

    fn base(&self, r: Rect, color: Color) -> ShapeInst {
        ShapeInst {
            rect: self.px(r),
            uv: [0.0; 4],
            color: color.fade(self.opacity).to_array(),
            color2: color.fade(self.opacity).to_array(),
            radius: [0.0; 2],
            stroke: 0.0,
            soft: 0.0,
            clip: self.px(self.clip),
            kind: RRECT,
            mask: self.mask,
            power: 2.0,
            corners: 0,
        }
    }

    pub(crate) fn push(&mut self, s: ShapeInst, image: ImageId) {
        if self.hidden || (s.color[3] <= 0.0 && s.color2[3] <= 0.0) {
            return;
        }
        let e = if s.kind == RRECT || s.kind == GLYPH { s.soft * 2.5 } else { 0.0 } + s.stroke;
        let c = s.clip;
        let (x0, x1) = (s.rect[0].min(s.rect[2]) - e, s.rect[0].max(s.rect[2]) + e);
        let (y0, y1) = (s.rect[1].min(s.rect[3]) - e, s.rect[1].max(s.rect[3]) + e);
        if x1 < c[0] || y1 < c[1] || x0 > c[2] || y0 > c[3] {
            return;
        }
        let l = &mut self.paint.layers[self.layer];
        l.order.push((false, l.shapes.len() as u32, image));
        l.shapes.push(s);
    }

    fn round(&self, s: &mut ShapeInst, r: Rect, corner: Corner) {
        let (rad, n) = corner.resolve(r.size());
        s.radius = [rad.x * self.paint.ppp, rad.y * self.paint.ppp];
        s.power = n;
        s.corners = corner.packed();
    }

    /// Adds a mask and returns its number, for [`Painter::with_mask`]. Paint
    /// shows inside `rect`, or outside with `invert`. `feather` fades the
    /// edges of the rectangle.
    ///
    /// The new mask is combined with the painter's current mask, so content a
    /// widget masks for itself still fades at the edge of a scroll area.
    pub fn add_mask(&mut self, rect: Rect, corner: impl Into<Corner>, invert: bool, feather: Feather) -> u32 {
        let corner = corner.into();
        let (rad, n) = corner.resolve(rect.size());
        let s = self.paint.ppp;
        let f = feather;
        let m = MaskInst {
            rect: self.px(rect),
            radius: [rad.x * s, rad.y * s],
            power: n,
            invert: invert as u32 as f32,
            feather: [f.left * s, f.top * s, f.right * s, f.bottom * s],
            parent: self.mask,
            corners: corner.packed(),
            pad: [0; 2],
        };
        self.paint.data.masks.push(m);
        self.paint.data.masks.len() as u32
    }

    /// Runs `f` with `mask` applied to everything it paints.
    pub fn with_mask(&mut self, mask: u32, f: impl FnOnce(&mut Painter)) {
        let old = std::mem::replace(&mut self.mask, mask);
        f(self);
        self.mask = old;
    }

    /// Fills a rectangle.
    pub fn fill(&mut self, rect: Rect, corner: impl Into<Corner>, color: Color) {
        let mut s = self.base(rect, color);
        self.round(&mut s, rect, corner.into());
        self.push(s, ANY_IMAGE);
    }

    /// Fills a rectangle with a linear gradient from `start` to `end`.
    /// `direction` is in coordinates where the rectangle runs from 0 to 1, so
    /// `vec2(0.0, 1.0)` goes from top to bottom.
    pub fn gradient(
        &mut self,
        rect: Rect,
        corner: impl Into<Corner>,
        start: Color,
        end: Color,
        direction: Vec2,
    ) {
        let mut s = self.base(rect, start);
        self.round(&mut s, rect, corner.into());
        s.color2 = end.fade(self.opacity).to_array();
        s.uv = [direction.x, direction.y, 0.0, 0.0];
        self.push(s, ANY_IMAGE);
    }

    /// Draws the outline of a rectangle, centered on its edge.
    pub fn stroke(&mut self, rect: Rect, corner: impl Into<Corner>, width: f32, color: Color) {
        let mut s = self.base(rect, color);
        self.round(&mut s, rect, corner.into());
        s.stroke = (width * self.paint.ppp).max(0.75);
        self.push(s, ANY_IMAGE);
    }

    /// Draws a soft shadow of a rectangle, blurred by `softness` points.
    pub fn shadow(&mut self, rect: Rect, corner: impl Into<Corner>, softness: f32, color: Color) {
        let mut s = self.base(rect, color);
        self.round(&mut s, rect, corner.into());
        s.soft = softness * self.paint.ppp;
        self.push(s, ANY_IMAGE);
    }

    /// Draws a line from `from` to `to` with round ends.
    pub fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        let mut s = self.base(Rect { min: from, max: to }, color);
        s.stroke = (width * 0.5 * self.paint.ppp).max(0.35);
        s.kind = LINE;
        self.push(s, ANY_IMAGE);
    }

    /// Draws an arc with round ends around `center`. Angles are in radians,
    /// clockwise from the right. The color runs from `start_color` to
    /// `end_color` along the arc.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        &mut self,
        center: Vec2,
        radius: f32,
        width: f32,
        start: f32,
        sweep: f32,
        start_color: Color,
        end_color: Color,
    ) {
        let mut s = self.base(Rect::from_center_size(center, Vec2::splat(radius * 2.0)), start_color);
        s.color2 = end_color.fade(self.opacity).to_array();
        s.radius = [start, sweep.clamp(0.0, std::f32::consts::TAU)];
        s.stroke = width * 0.5 * self.paint.ppp;
        s.kind = ARC;
        self.push(s, ANY_IMAGE);
    }

    /// Draws the part `uv` (0 to 1 on both axes) of an image into `rect`,
    /// multiplied by `tint`.
    pub fn image(&mut self, rect: Rect, corner: impl Into<Corner>, image: ImageId, uv: Rect, tint: Color) {
        let mut s = self.base(rect, tint);
        self.round(&mut s, rect, corner.into());
        s.uv = [uv.min.x, uv.min.y, uv.max.x, uv.max.y];
        s.kind = IMAGE;
        self.push(s, image);
    }

    /// Draws laid out text with its top left corner at `position`.
    pub fn text(&mut self, position: Vec2, layout: &Rc<TextLayout>, color: Color) {
        self.text_scaled(position, layout, color, 1.0, position);
    }

    /// Draws text blurred by `radius` points, for text that comes into focus
    /// or leaves it. Only the text is blurred, not what is behind it, so it
    /// leaves no blurred box over busy content. A radius below a twentieth of
    /// a point draws it sharp.
    pub fn text_blurred(&mut self, position: Vec2, layout: &Rc<TextLayout>, color: Color, radius: f32) {
        self.text_soft = (radius * self.paint.ppp).max(0.0);
        self.text_scaled(position, layout, color, 1.0, position);
        self.text_soft = 0.0;
    }

    /// Draws text scaled around `origin`. It is rasterized close to its final
    /// size, so it stays sharp while a control grows or shrinks.
    pub fn text_scaled(
        &mut self,
        position: Vec2,
        layout: &Rc<TextLayout>,
        color: Color,
        scale: f32,
        origin: Vec2,
    ) {
        let (pos, l, c, about) = (position, layout, color, origin);
        if self.hidden || c.a * self.opacity <= 0.002 {
            return;
        }
        let ppp = self.paint.ppp;
        let squash = self.text_squash;
        let moving = (scale - 1.0).abs() > 1e-3 || squash != 1.0;
        let want = l.font_size * ppp * scale;
        if !want.is_finite() {
            return;
        }
        let px = if moving { (want * 2.0).round().max(2.0) * 0.5 } else { l.font_size * ppp };
        let px = px.min(MAX_RASTER_PX);
        // Glyphs that are not rasterized at their final size are scaled to it.
        let resized = moving || px == MAX_RASTER_PX;
        let residual = if resized { want / px } else { 1.0 };
        let about_px = about * ppp;
        // Text wholly outside the clip is not rasterized at all, and glyphs
        // outside it are skipped before they reach the atlas.
        let clip = self.clip;
        let margin = l.font_size * scale.max(1.0) * 1.5;
        let corners = [pos, pos + l.size].map(|p| about + (p - about) * scale);
        let bounds = Rect { min: corners[0].min(corners[1]), max: corners[0].max(corners[1]) };
        if !bounds.expand(margin).intersects(&clip) {
            return;
        }
        let near = clip.expand(margin);
        for g in &l.glyphs {
            let at_pt = about + (pos + g.pos - about) * scale;
            if !near.contains(at_pt) {
                continue;
            }
            // Baselines sit on whole pixels at rest. While scaled, the glyph
            // moves away from that same snapped place, so the text lands
            // exactly where it rests and never hops by a fraction of a pixel
            // when the scale reaches 1.
            let mut rest = (pos + g.pos) * ppp;
            if squash == 1.0 {
                rest.y = rest.y.round();
            }
            let at = if moving { about_px + (rest - about_px) * scale } else { rest };
            // Past any window, or not a number.
            if !(at.x.abs() < 1e8 && at.y.abs() < 1e8) {
                continue;
            }
            let Some((e, o)) = self.text.glyph(g, px, at) else { continue };
            let min = if resized { at + (o - at + e.offset) * residual } else { o + e.offset };
            let max = min + e.size * residual;
            let mut s = self.base(Rect::default(), c);
            let flat = |y: f32| if squash == 1.0 { y } else { about_px.y + (y - about_px.y) * squash };
            s.rect = [min.x, flat(min.y), max.x, flat(max.y)];
            s.uv = e.uv;
            s.kind = if e.color { SPRITE } else { GLYPH };
            if !e.color && self.text_soft > 0.05 * self.paint.ppp {
                s.soft = self.text_soft;
            }
            self.push(s, ANY_IMAGE);
        }
    }

    /// Draws text centered in `rect`, scaled around the center.
    pub fn text_centered(&mut self, rect: Rect, layout: &Rc<TextLayout>, color: Color, scale: f32) {
        let pos = rect.center() - layout.size * 0.5;
        self.text_scaled(pos, layout, color, scale, rect.center());
    }

    /// Draws an icon `size` points wide, centered on `center`.
    pub fn icon(&mut self, center: Vec2, size: f32, icon: Icon, color: Color) {
        self.icon_with_stroke(center, size, icon, color, Icon::STROKE);
    }

    /// Draws an icon with lines `stroke` units wide on its 24 unit grid,
    /// for bolder or lighter icons. [`Icon::STROKE`] is the regular weight;
    /// filled parts grow with it.
    pub fn icon_with_stroke(&mut self, center: Vec2, size: f32, icon: Icon, color: Color, stroke: f32) {
        if self.hidden || !Rect::from_center_size(center, Vec2::splat(size)).intersects(&self.clip) {
            return;
        }
        let c = color;
        let want = size * self.paint.ppp;
        // Even pixel sizes; small residual scale while animating.
        // `max` turns NaN into the lower limit, where `clamp` would keep it.
        #[allow(clippy::manual_clamp)]
        let px = ((want / 2.0).round() * 2.0).max(4.0).min(MAX_RASTER_PX);
        let Some(e) = self.text.icon(icon, px as u32, stroke) else { return };
        let at = center * self.paint.ppp;
        let mut min = at - Vec2::splat(want * 0.5);
        if (want - px).abs() < 0.51 {
            min = vec2(min.x.round(), min.y.round());
        }
        let mut s = self.base(Rect::default(), c);
        // Cortex: half a pixel less on each side. Where an icon is not drawn
        // in its own size, its edge would show the neighbor in the atlas.
        let (near, edge) = (want * 0.5 / px, (e.uv[2] - e.uv[0]) * 0.5 / px);
        s.rect = [min.x + near, min.y + near, min.x + want - near, min.y + want - near];
        s.uv = [e.uv[0] + edge, e.uv[1] + edge, e.uv[2] - edge, e.uv[3] - edge];
        s.kind = GLYPH;
        self.push(s, ANY_IMAGE);
    }

    /// Blurs what is already painted under `rect` by `radius` points, on
    /// this layer and below. Use it to soften content while it appears or
    /// disappears. A radius below half a point does nothing.
    ///
    /// ```
    /// # use rust_glass::prelude::*;
    /// # fn f(ui: &mut Ui, appear: f32) {
    /// let rect = ui.allocate(vec2(200.0, 80.0));
    /// ui.label("Fading in");
    /// // Sharp once `appear` reaches 1.
    /// ui.painter().blur(rect, 12.0, 10.0 * (1.0 - appear));
    /// # }
    /// ```
    pub fn blur(&mut self, rect: Rect, corner: impl Into<Corner>, radius: f32) {
        if radius < 0.5 {
            return;
        }
        let opacity = std::mem::replace(&mut self.opacity, 1.0);
        self.glass(&Glass::new(rect, corner, Material::blur(radius)));
        self.opacity = opacity;
    }

    /// Paints a glass element. It bends and blurs everything painted before
    /// it, on this layer and below.
    ///
    /// Inside a [`GlassContainer`](crate::widgets::container::GlassContainer)
    /// the element is painted when the container ends, merged with the glass
    /// near it.
    pub fn glass(&mut self, g: &Glass) {
        if self.hidden || g.presence <= 0.001 || g.shapes.is_empty() || self.opacity <= 0.001 {
            return;
        }
        if let Some(c) = self.paint.collect.last_mut() {
            let l = &mut self.paint.layers[self.layer];
            let slot = l.reserve_glass();
            c.items.push(Collected {
                glass: g.clone(),
                layer: self.layer,
                slot,
                clip: self.clip,
                mask: self.mask,
                opacity: self.opacity,
                union: c.union,
                content: l.shapes.len() as u32,
            });
            return;
        }
        if let Some(inst) = self.glass_inst(g) {
            let l = &mut self.paint.layers[self.layer];
            l.order.push((true, l.glasses.len() as u32, ImageId(0)));
            l.glasses.push((inst, g.stat_key));
        }
    }

    /// Paints `g` into a slot that [`Painter::glass`] kept free inside a
    /// container.
    pub(crate) fn glass_into(&mut self, slot: u32, g: &Glass) {
        if self.hidden || g.presence <= 0.001 || g.shapes.is_empty() || self.opacity <= 0.001 {
            return;
        }
        if let Some(inst) = self.glass_inst(g) {
            self.paint.layers[self.layer].glasses[slot as usize] = (inst, g.stat_key);
        }
    }

    /// Adds the shapes of `g` and returns its draw.
    fn glass_inst(&mut self, g: &Glass) -> Option<GlassInst> {
        let s = self.paint.ppp;
        let m: &Material = &g.material;
        // The setting runs from clear over the preset to fully tinted.
        let setting = self.paint.glass_tint.clamp(0.0, 1.0);
        let preset = crate::theme::Theme::DEFAULT_GLASS_TINT;
        let frost = crate::theme::tint_amount(setting) * m.glass_tint_response;
        let more_blur = ((setting - preset) / (1.0 - preset)).max(0.0) * m.glass_tint_response;
        let clear = ((preset - setting) / preset).max(0.0) * m.glass_tint_response;
        let solid_ui = if self.paint.reduce_transparency { m.glass_tint_response } else { 0.0 };
        let presence = g.presence * self.opacity;
        let start = self.paint.data.gshapes.len() as u32;
        let mut min_half = f32::MAX;
        let bounds = g.bounds();
        // The light of a press covers small controls and is a fainter spot on
        // wide ones, measured on iOS 27 from 48 to 340 points.
        let glow = |glow: Option<(Vec2, f32)>, on: Rect| {
            let (at, k) = glow.unwrap_or((on.center(), 0.0));
            (at, k * 1.7 * (115.0 / on.width().max(on.height()).max(1.0)).min(1.0) * presence)
        };
        let (mut glow_at, mut glow_most) = glow(g.glow, bounds);
        for (i, sh) in g.shapes.iter().enumerate() {
            let part = g.parts.get(i);
            let (at, k) = match part {
                Some(p) => glow(p.glow, sh.rect),
                None => (glow_at, glow_most),
            };
            if k > glow_most {
                (glow_at, glow_most) = (at, k);
            }
            let size = sh.rect.size().max(Vec2::splat(0.5));
            let (rad, n) = sh.corner.resolve(size);
            let c = sh.rect.center();
            min_half = min_half.min(size.x.min(size.y) * 0.5);
            let tint = sh.tint.or(m.tint).unwrap_or(Color::TRANSPARENT);
            // Do not let a missing tint drag neighbours towards black.
            let tint = if tint.a <= 0.0 { m.tint.unwrap_or(Color::WHITE).alpha(0.0) } else { tint };
            self.paint.data.gshapes.push(GShapeInst {
                center: [c.x * s, c.y * s],
                half: [size.x * 0.5 * s, size.y * 0.5 * s],
                radius: [rad.x * s, rad.y * s],
                power: n,
                corners: sh.corner.packed(),
                tint: tint.to_array(),
                fuse: part.map_or(1.0, |p| p.fuse),
                refraction: part.map_or(1.0, |p| p.refraction),
                shadow: part.map_or(1.0, |p| p.shadow),
                brightness: part.map_or(g.brightness, |p| p.brightness),
                glow_pos: [at.x * s, at.y * s],
                glow: k,
                pad: 0.0,
            });
        }
        // The curved part cannot be wider than the element, and the bend scales
        // with it so small controls keep the same look.
        let max_depth = min_half * 0.98;
        let k = (max_depth / m.depth.max(0.1)).min(1.0);
        let depth = m.depth * k;
        let refraction = m.refraction * k.max(0.35) * presence;

        let d = g.darkness.unwrap_or(self.paint.dark as u32 as f32);
        let mut lo = lerp(m.light_range.0, m.dark_range.0, d);
        let mut hi = lerp(m.light_range.1, m.dark_range.1, d);
        let mut slope = lerp(m.range_slope.0, m.range_slope.1, d);
        // How close a gentle slope is to an even rise.
        let (asked, gentle, close) = (slope, slope > 0.0 && slope < hi - lo, slope / (hi - lo).max(0.001));
        let mut even = 0.0;
        // The setting moves towards fully tinted, reduced transparency almost
        // to a solid surface.
        let follows = if m.tint.is_none() { 1.0 } else { smoothstep(0.4, 0.6, m.tint_follow) };
        if follows > 0.0 {
            let frost = frost * follows;
            lo = lerp(lo, lerp(TINTED_LIGHT.0, TINTED_DARK.0, d), frost);
            hi = lerp(hi, lerp(TINTED_LIGHT.1, TINTED_DARK.1, d), frost);
            slope *= 1.0 - frost;
            let solid = solid_ui * 0.9 * follows;
            lo = lerp(lo, lerp(0.97, 0.13, d), solid);
            hi = lerp(hi, lerp(1.0, 0.18, d), solid);
            slope *= 1.0 - solid;
            // A slope below the range evens out with the range.
            even = frost.max(solid);
        }
        // 0 stands for an even rise. A steeper slope never falls below that.
        let range = hi - lo;
        let slope = match gentle {
            true => lerp(lerp(asked, range, even), range, smoothstep(0.7, 1.0, close)),
            false => slope.max(range),
        };
        // Glass with the haze of the bars gets more or less of it, glass
        // without one more or less blur. Glass between the two, as a button
        // that turns into a menu, gets a share of both.
        let hazy = (m.haze / Material::REGULAR.haze).clamp(0.0, 1.0);
        let haze = m.haze + HAZE_RANGE * (setting - preset) * m.glass_tint_response * hazy;
        let haze = haze.min(m.haze.max(HAZE_MOST)).max(solid_ui * hazy).clamp(0.0, 1.0);
        let set = (1.0 + more_blur * 1.5) * (1.0 - 0.62 * clear);
        let blur = m.blur * lerp(set, 1.0, hazy) + 12.0 * solid_ui * (1.0 - hazy);
        let shadow = (m.shadow * (1.0 + g.shadow_boost)).min(0.6);
        // The element covers its shadow as far as it can be seen, and the line
        // and fade around its outline.
        let far = shadow_reach(m, shadow * presence);
        let line = if m.edge_sides < 1.0 { 6.5 } else { 3.0 };
        let grow = g.fuse * 0.3;
        let covered = bounds.expand(grow + line);
        let covered = match far > 0.0 {
            true => covered.union(bounds.expand(grow + far).translate(vec2(0.0, m.shadow_y))),
            false => covered,
        };
        // Stronger edges, except on glass that has no edge at all.
        let hc = if self.paint.increase_contrast && m.rim > 0.0 { 0.5 } else { 0.0 };
        let c = bounds.center();
        let inst = GlassInst {
            bounds: self.px(covered),
            clip: self.px(self.clip),
            tint: [m.sideways, m.corner_dispersion, d, m.tint_follow],
            shape_start: start,
            shape_count: g.shapes.len() as u32,
            mask: self.mask,
            fuse: g.fuse * s,
            inner_amount: refraction * s,
            inner_height: depth * s,
            outer_amount: m.outer_refraction * k * presence * s,
            outer_height: m.outer_depth * k * s,
            dispersion: m.dispersion,
            blur: blur * s * presence.sqrt(),
            magnify: lerp(1.0, m.magnify, presence),
            opacity: presence,
            face_lo: lo,
            face_hi: hi,
            saturation: m.saturation * lerp(1.0, lerp(TINTED_COLOR.0, TINTED_COLOR.1, d), frost),
            light_bend: g.light_bend,
            rim: (m.rim * lerp(1.0, 0.72, d)).min(1.0),
            rim_width: m.rim_width * s.max(1.0),
            dark_edge: (m.dark_edge + hc).min(0.9),
            light_spill: m.light_spill * presence,
            inner_glow: m.inner_glow * lerp(1.0, 0.6, d),
            inner_shadow: m.inner_shadow,
            brightness: g.brightness,
            rim_base: m.rim_base,
            pinch: m.pinch * k * presence * s,
            pinch_width: m.pinch_width * k * s,
            origin: [c.x * s, c.y * s],
            shadow: shadow * presence,
            shadow_radius: m.shadow_radius * s,
            shadow_y: m.shadow_y * s,
            shadow_tint: m.shadow_tint,
            glow_pos: [glow_at.x * s, glow_at.y * s],
            glow: glow_most,
            glow_radius: 73.0 * s,
            edge_sides: m.edge_sides,
            face_slope: slope,
            across: m.across_dispersion,
            shadow_hollow: m.shadow_hollow,
            interior: [0.0; 4],
            haze: haze * presence,
            haze_radius: m.haze_radius * s,
            pad: [0.0; 2],
        };
        Some(inst)
    }
}

/// How far the shadow of glass reaches out of its shape before it is too faint
/// to change a pixel, in points. The falloff is the one of glass.wgsl.
fn shadow_reach(m: &Material, shadow: f32) -> f32 {
    /// Half a step of the 10 bits a color of the scene has.
    const UNSEEN: f32 = 0.5 / 1023.0;
    let r = m.shadow_radius;
    let soft = 0.38 * r * (shadow * (1.0 - m.shadow_hollow) / UNSEEN).max(1.0).ln();
    let ring = (shadow * m.shadow_hollow * 1.6 / UNSEEN).max(1.0).ln();
    let ring = if ring > 0.0 { r * (0.44 * (2.0 * ring).sqrt() - 0.2) } else { 0.0 };
    soft.max(ring).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::TextEngine;

    #[test]
    fn glass_covers_its_shadow_as_far_as_it_shows() {
        for (m, shadow) in [(Material::REGULAR, 0.013), (Material::CLEAR, 0.3), (Material::LENS, 0.1)] {
            let far = shadow_reach(&m, shadow);
            // As in glass.wgsl, straight out from a side.
            let x = (far + 0.2 * m.shadow_radius) / (0.44 * m.shadow_radius);
            let ring = (-0.5 * x * x).exp() * 1.6 * m.shadow_hollow;
            let soft = (1.0 - m.shadow_hollow) / (1.0 + (far / (0.38 * m.shadow_radius)).exp());
            assert!(far > 0.0 && far < 3.0 * m.shadow_radius);
            assert!(shadow * (ring + soft) < 1.0 / 1023.0, "a shadow cut off where it shows");
        }
        assert_eq!(shadow_reach(&Material::REGULAR, 0.0), 0.0);
    }

    #[test]
    fn content_painted_after_a_mark_is_scaled_with_its_clip_and_masks() {
        let mut paint = Paint::default();
        paint.begin(2.0);
        paint.ensure_layer(0);
        let mut text = TextEngine::new();
        let before = Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 10.0));
        let after = Rect::from_min_size(vec2(100.0, 100.0), vec2(40.0, 20.0));
        fn painter<'a>(paint: &'a mut Paint, text: &'a mut TextEngine) -> Painter<'a> {
            Painter {
                paint,
                text,
                layer: 0,
                clip: Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 400.0)),
                mask: 0,
                opacity: 1.0,
                hidden: false,
                text_soft: 0.0,
                text_squash: 1.0,
            }
        }
        painter(&mut paint, &mut text).fill(before, 2.0, Color::WHITE);
        let mark = paint.mark(0);
        let mut p = painter(&mut paint, &mut text);
        let mask = p.add_mask(after, 4.0, false, Feather::default());
        p.mask = mask;
        p.fill(after, 4.0, Color::WHITE);
        let radius = paint.layers[0].shapes[1].radius;
        let mask_radius = paint.data.masks[mask as usize - 1].radius;
        // Half the size around (100, 100) points, which lands on (20, 30).
        paint.transform_since(mark, vec2(200.0, 200.0), vec2(40.0, 60.0), 0.5);
        let shapes = &paint.layers[0].shapes;
        assert_eq!(shapes[0].rect, [0.0, 0.0, 20.0, 20.0], "paint before the mark stays");
        assert_eq!(shapes[1].rect, [40.0, 60.0, 80.0, 80.0]);
        assert_eq!(shapes[1].radius, radius.map(|r| r * 0.5));
        assert_eq!(shapes[1].clip, [-60.0, -40.0, 340.0, 360.0]);
        let m = &paint.data.masks[mask as usize - 1];
        assert_eq!(m.rect, [40.0, 60.0, 80.0, 80.0]);
        assert_eq!(m.radius, mask_radius.map(|r| r * 0.5));
    }

    /// A control that opens hands its glass over to a menu or a sheet.
    #[test]
    fn glass_turns_into_other_glass_without_a_jump_at_any_transparency() {
        let mut well = Material::REGULAR;
        (well.tint, well.tint_follow) = (Some(Color::RED), 0.4);
        let mut text = TextEngine::new();
        let mut looks = |m: Material, setting: f32, solid: bool, darkness: f32| {
            let mut paint = Paint::default();
            paint.begin(1.0);
            (paint.glass_tint, paint.reduce_transparency) = (setting, solid);
            let mut p = Painter {
                paint: &mut paint,
                text: &mut text,
                layer: 0,
                clip: Rect::EVERYTHING,
                mask: 0,
                opacity: 1.0,
                hidden: false,
                text_soft: 0.0,
                text_squash: 1.0,
            };
            let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 200.0));
            let mut g = Glass::new(r, Corner::Radius(22.0), m);
            g.darkness = Some(darkness);
            let g = p.glass_inst(&g).unwrap();
            // Each on a scale where 1 is a clear difference.
            [g.blur / 10.0, g.haze, g.face_lo, g.face_hi, g.face_slope, g.saturation]
        };
        for from in [Material::REGULAR, Material::CLEAR, well] {
            for (setting, solid) in
                [(0.0, false), (0.2, false), (0.35, false), (0.7, false), (1.0, false), (0.0, true)]
            {
                for darkness in [0.0, 1.0] {
                    let steps: Vec<_> = (0..=100)
                        .map(|i| {
                            looks(from.lerp(&Material::THICK, i as f32 / 100.0), setting, solid, darkness)
                        })
                        .collect();
                    for (i, w) in steps.windows(2).enumerate() {
                        for (what, (a, b)) in w[0].iter().zip(&w[1]).enumerate() {
                            assert!(
                                (a - b).abs() < 0.06,
                                "value {what} jumps from {a} to {b} after step {i}, setting {setting}, solid {solid}"
                            );
                        }
                    }
                    let most = steps[0][0].max(steps[100][0]);
                    let blur = steps.iter().map(|s| s[0]).fold(0.0, f32::max);
                    assert!(
                        blur <= most * 1.1,
                        "blur {blur} on the way, {most} at the ends, setting {setting}"
                    );
                }
            }
        }
    }
}
