//! The glass material: corner shapes, material parameters and presets, and
//! glass elements ready to paint.

use crate::color::Color;
use crate::geometry::{Rect, Vec2, lerp, vec2};

/// The shape of a rectangle's corners.
///
/// Rounded corners are continuous: the curvature ramps up instead of jumping
/// where the straight edge ends, as on Apple platforms. A plain number
/// converts to [`Corner::Radius`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Corner {
    /// Continuous corners that look like a circular corner of this radius.
    Radius(f32),
    /// Fully rounded ends, slightly squared off the way iOS draws them.
    Capsule,
    /// A capsule of size `base` stretched to the size of the rectangle, each
    /// axis on its own. `power` above 2 squares the shoulders off.
    Stretched {
        /// Size of the capsule before stretching.
        base: Vec2,
        /// Exponent of the corner curve. 2 is a circle.
        power: f32,
    },
    /// Circular corners of this radius, without the continuous curve.
    Circular(f32),
    /// Corner radii along each axis and the exponent of the corner curve, as
    /// [`Corner::resolve`] returns them. [`Corner::blend`] makes these.
    Exact {
        /// Extent of the corner curve along each axis, in points.
        radius: Vec2,
        /// Exponent of the corner curve. 2 is a circle.
        power: f32,
    },
    /// Continuous corners with a radius of their own each: top left, top
    /// right, bottom right and bottom left. [`Ui::concentric`](crate::Ui::concentric)
    /// makes these when the corners sit at different distances from the
    /// corners of their container.
    Each([f32; 4]),
}

impl From<f32> for Corner {
    fn from(radius: f32) -> Self {
        Corner::Radius(radius)
    }
}

impl Corner {
    /// Returns the corner radii and the exponent of the corner curve for a
    /// rectangle of `size`.
    pub fn resolve(self, size: Vec2) -> (Vec2, f32) {
        let half = Vec2::splat(size.x.min(size.y) * 0.5);
        match self {
            Corner::Capsule => {
                // Extend the curve along the long side for a smooth transition.
                let mut r = half * 1.16;
                r = r.min(size * 0.5);
                // Nearly square shapes stay circles.
                let k = ((size.x.max(size.y) / size.x.min(size.y).max(0.1)) - 1.0).clamp(0.0, 0.3) / 0.3;
                (half.lerp(r, k), lerp(2.0, 2.18, k))
            }
            Corner::Stretched { base, power } => {
                let (r, _) = Corner::Capsule.resolve(base);
                (vec2(r.x * size.x / base.x.max(0.1), r.y * size.y / base.y.max(0.1)), power)
            }
            Corner::Radius(r) => {
                // A superellipse of extent 1.35r and exponent 2.83 touches a
                // circle of radius r on the diagonal.
                let want = r * 1.35;
                let room = (half.x - r).max(0.0) / (want - r).max(0.01);
                let k = room.clamp(0.0, 1.0);
                (Vec2::splat(lerp(r.min(half.x), want, k).max(0.01)), lerp(2.0, 2.83, k))
            }
            Corner::Circular(r) => (Vec2::splat(r.min(half.x)), 2.0),
            Corner::Exact { radius, power } => (radius.min(size * 0.5).max(Vec2::splat(0.0)), power),
            Corner::Each(radii) => Corner::Radius(radii.into_iter().fold(0.0, f32::max)).resolve(size),
        }
    }

    /// The radius of each corner as a share of the radius [`Self::resolve`]
    /// returns, for the shaders: one byte per corner from top left to bottom
    /// left, each holding how much smaller the corner is, so 0 keeps every
    /// corner at the full radius.
    pub(crate) fn packed(self) -> u32 {
        let Corner::Each(radii) = self else { return 0 };
        let largest = radii.into_iter().fold(0.0, f32::max);
        if largest <= 0.0 {
            return 0;
        }
        radii.iter().enumerate().fold(0, |bits, (i, r)| {
            let less = (1.0 - (r / largest).clamp(0.0, 1.0)) * 255.0;
            bits | ((less.round() as u32) << (8 * i))
        })
    }

    /// Returns the corners part of the way, `t`, from `self` to `other` on a
    /// rectangle of `size`, so one shape can turn into another without a
    /// jump. At `t` 0 it draws exactly like `self`.
    pub fn blend(self, other: Corner, t: f32, size: Vec2) -> Corner {
        let (ra, pa) = self.resolve(size);
        let (rb, pb) = other.resolve(size);
        Corner::Exact { radius: ra.lerp(rb, t), power: lerp(pa, pb, t) }
    }
}

/// The optical parameters of glass. Lengths are in points.
///
/// The surface is flat in the middle and curves down near its outline.
/// Light passing through the curved part bends towards the middle, so the
/// edge shows the backdrop from further inside. Start from a preset such as
/// [`Material::REGULAR`] and change what you need.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// How far the curved edge bends the backdrop towards the middle.
    pub refraction: f32,
    /// Width of the curved edge, measured inwards from the outline.
    pub depth: f32,
    /// Bend in the opposite direction, in a thin ring right at the outline.
    pub outer_refraction: f32,
    /// Width of the outer ring.
    pub outer_depth: f32,
    /// Outward bend in a wide zone further in, like the raised shoulder of a
    /// drop of liquid.
    pub pinch: f32,
    /// Width of the pinch zone.
    pub pinch_width: f32,
    /// 0 bends equally in all directions. At 1 the main bend works only
    /// sideways and the pinch only up and down.
    pub sideways: f32,
    /// Separation of colors at the edge, as a fraction of the bend.
    pub dispersion: f32,
    /// 0 separates colors evenly around the outline. At 1 only the corners
    /// do, with the order of the colors alternating from corner to corner.
    pub corner_dispersion: f32,
    /// 0 separates colors along the bend, towards the middle. At 1 they part
    /// along the outline, side by side, as in the tab selection of iOS 27.
    pub across_dispersion: f32,
    /// Blur radius of the backdrop.
    pub blur: f32,
    /// How much of a second, widely blurred picture of the backdrop lies over
    /// the first, from 0 to 1. The first keeps its outlines and its bend, the
    /// haze takes away its contrast, so labels stay readable. Bars and
    /// buttons of iOS 27 look like this. [`Theme::glass_tint`] moves it.
    ///
    /// [`Theme::glass_tint`]: crate::Theme::glass_tint
    pub haze: f32,
    /// Blur radius of the haze.
    pub haze_radius: f32,
    /// Magnification of the backdrop. 1 shows it at its real size.
    pub magnify: f32,
    /// Brightness that black and white behind light glass turn into. Color
    /// keeps its strength, see [`saturation`](Self::saturation).
    pub light_range: (f32, f32),
    /// Brightness that black and white behind dark glass turn into.
    pub dark_range: (f32, f32),
    /// How fast the brightness rises at the dark end of the range, on light
    /// and on dark glass. When this is steeper than the range, dark content
    /// keeps its contrast and bright content flattens out. When it is less
    /// steep, bright content gets the contrast. 0 spreads the range evenly.
    pub range_slope: (f32, f32),
    /// Color saturation of the backdrop. 1 keeps it unchanged.
    pub saturation: f32,
    /// Strength of the bright edge that catches the light.
    pub rim: f32,
    /// Width of the bright edge.
    pub rim_width: f32,
    /// Part of the bright edge that shows all around, whatever the light
    /// direction.
    pub rim_base: f32,
    /// Strength of the thin dark line along the outline: just inside it, or
    /// around it with [`Material::edge_sides`].
    pub dark_edge: f32,
    /// Where the dark line shows. At 0 it fades on the side away from the
    /// light. At 1 it is strongest on the left and right edges, and the bright
    /// edge sits evenly at the top and bottom, as iOS 27 draws buttons and
    /// bars.
    pub edge_sides: f32,
    /// Light from the surroundings that spills onto the edge.
    pub light_spill: f32,
    /// Glow on the side facing away from the light.
    pub inner_glow: f32,
    /// Shade on the side facing the light. With [`Material::edge_sides`] it is
    /// a soft ring inside the outline that lies a little lower than the glass.
    pub inner_shadow: f32,
    /// Opacity of the drop shadow.
    pub shadow: f32,
    /// Blur radius of the drop shadow.
    pub shadow_radius: f32,
    /// Downward offset of the drop shadow.
    pub shadow_y: f32,
    /// How hollow the drop shadow is. At 0 the whole body casts it. At 1 only
    /// the edge does, as with clear glass that lets the light through: the
    /// shadow is a soft ring that also shows inside the glass, below its top
    /// edge.
    pub shadow_hollow: f32,
    /// How much of the color of the light passing through the shadow carries,
    /// from 0 (gray) to 1.
    pub shadow_tint: f32,
    /// Colored glass. The alpha is the strength of the color.
    pub tint: Option<Color>,
    /// How much the tint follows the brightness of the backdrop. 0 is a flat
    /// fill.
    pub tint_follow: f32,
    /// How much [`Theme::glass_tint`](crate::Theme::glass_tint) and reduced
    /// transparency change this material, from 0 to 1. Use 0 for glass that
    /// must stay clear, such as a lens above its own label.
    pub glass_tint_response: f32,
    /// How liquid the glass feels in motion, from 0 (rigid) to 1. Liquid
    /// glass stretches more as it speeds up and slows down, and wobbles
    /// longer before it settles. 0.5 is the default of every preset.
    pub liquidity: f32,
}

impl Material {
    /// Controls and bars. Readable over any content.
    pub const REGULAR: Material = Material {
        refraction: 31.0,
        depth: 14.0,
        outer_refraction: 3.0,
        outer_depth: 4.0,
        pinch: 0.0,
        pinch_width: 20.0,
        sideways: 0.0,
        dispersion: 0.0,
        corner_dispersion: 0.0,
        across_dispersion: 0.0,
        blur: 0.6,
        haze: 0.7,
        haze_radius: 20.0,
        magnify: 1.0,
        light_range: (0.49, 0.992),
        dark_range: (0.114, 0.585),
        range_slope: (0.34, 0.92),
        saturation: 1.12,
        rim: 0.42,
        rim_width: 0.8,
        rim_base: 0.34,
        dark_edge: 0.74,
        edge_sides: 1.0,
        light_spill: 0.0,
        inner_glow: 0.4,
        inner_shadow: 0.024,
        shadow: 0.013,
        shadow_radius: 5.8,
        shadow_y: 6.5,
        shadow_tint: 0.0,
        shadow_hollow: 0.0,
        tint: None,
        tint_follow: 1.0,
        glass_tint_response: 1.0,
        liquidity: 0.5,
    };

    /// Clear glass that stays transparent, for controls over photos and video.
    pub const CLEAR: Material = Material {
        refraction: 24.0,
        depth: 18.0,
        outer_refraction: 4.0,
        outer_depth: 4.0,
        dispersion: 0.20,
        blur: 0.5,
        haze: 0.0,
        light_range: (0.10, 1.0),
        dark_range: (0.04, 0.92),
        range_slope: (0.0, 0.0),
        saturation: 1.12,
        rim: 0.85,
        dark_edge: 0.22,
        edge_sides: 0.0,
        light_spill: 0.18,
        inner_glow: 0.12,
        inner_shadow: 0.07,
        shadow: 0.16,
        shadow_radius: 16.0,
        shadow_y: 6.0,
        shadow_tint: 0.35,
        ..Material::REGULAR
    };

    /// Menus, sheets, windows and panels: thicker glass that bends and blurs
    /// more, with the edge of [`Material::REGULAR`] and a soft shadow.
    pub const THICK: Material = Material {
        refraction: 34.0,
        depth: 26.0,
        outer_refraction: 4.0,
        outer_depth: 5.0,
        dispersion: 0.10,
        blur: 11.0,
        haze: 0.0,
        saturation: 1.2,
        dark_range: (0.114, 0.44),
        shadow: 0.126,
        shadow_radius: 24.0,
        shadow_y: 7.0,
        shadow_tint: 0.35,
        ..Material::REGULAR
    };

    /// The lens a slider, switch or segment thumb turns into while it is held.
    pub const LENS: Material = Material {
        refraction: 17.4,
        depth: 7.4,
        outer_refraction: 6.0,
        outer_depth: 1.6,
        dispersion: 0.0,
        blur: 0.0,
        haze: 0.0,
        light_range: (0.09, 1.0),
        dark_range: (0.083, 1.0),
        range_slope: (0.0, 0.0),
        saturation: 1.0,
        rim: 0.35,
        rim_width: 0.75,
        rim_base: 0.06,
        dark_edge: 0.8,
        edge_sides: 1.0,
        light_spill: 0.0,
        inner_glow: 0.14,
        inner_shadow: 0.0,
        shadow: 0.1,
        shadow_radius: 8.3,
        shadow_y: 7.7,
        shadow_tint: 0.0,
        shadow_hollow: 1.0,
        glass_tint_response: 0.0,
        ..Material::REGULAR
    };

    /// The selection of a tab bar while it is held: a clear blob that stands
    /// out from the bar. A thin rim shows the bar from further inside, and
    /// the wide zone behind it pulls the edge of the bar inwards.
    pub const BLOB: Material = Material {
        refraction: 24.0,
        depth: 8.0,
        sideways: 1.0,
        outer_refraction: 0.0,
        outer_depth: 2.0,
        pinch: 4.2,
        pinch_width: 13.0,
        dispersion: 1.25,
        across_dispersion: 1.0,
        light_range: (0.0, 1.0),
        dark_range: (0.0, 1.0),
        saturation: 1.05,
        rim: 0.55,
        rim_width: 0.6,
        rim_base: 0.12,
        dark_edge: 0.6,
        edge_sides: 1.0,
        inner_glow: 0.05,
        inner_shadow: 0.067,
        shadow: 0.067,
        shadow_radius: 4.0,
        shadow_y: 4.3,
        shadow_tint: 0.0,
        shadow_hollow: 0.0,
        ..Material::LENS
    };

    /// Bends the tab labels under [`Material::BLOB`]: near its outline they
    /// smear inwards.
    pub const BLOB_LABELS: Material = Material {
        refraction: 23.0,
        depth: 16.0,
        outer_refraction: 0.0,
        pinch: 0.0,
        sideways: 0.5,
        dispersion: 0.3,
        across_dispersion: 1.0,
        corner_dispersion: 0.0,
        saturation: 1.0,
        inner_glow: 0.0,
        inner_shadow: 0.0,
        shadow: 0.0,
        ..Material::BLOB
    };

    /// Glass that only blurs: no bend, edge, light, shadow or tint. See
    /// [`Painter::blur`](crate::Painter::blur).
    pub fn blur(radius: f32) -> Material {
        Material {
            refraction: 0.0,
            depth: 0.1,
            outer_refraction: 0.0,
            outer_depth: 0.1,
            pinch: 0.0,
            dispersion: 0.0,
            across_dispersion: 0.0,
            corner_dispersion: 0.0,
            blur: radius,
            haze: 0.0,
            magnify: 1.0,
            light_range: (0.0, 1.0),
            dark_range: (0.0, 1.0),
            range_slope: (0.0, 0.0),
            saturation: 1.0,
            rim: 0.0,
            rim_base: 0.0,
            dark_edge: 0.0,
            edge_sides: 0.0,
            light_spill: 0.0,
            inner_glow: 0.0,
            inner_shadow: 0.0,
            shadow: 0.0,
            shadow_radius: 0.0,
            shadow_y: 0.0,
            shadow_tint: 0.0,
            tint: None,
            glass_tint_response: 0.0,
            ..Material::REGULAR
        }
    }

    /// Returns the material colored with `color`. Its alpha is the strength.
    pub fn tinted(mut self, color: Color) -> Self {
        self.tint = Some(color);
        self
    }

    /// Returns a material that looks the same on an element `k` times as
    /// large.
    pub fn scaled(mut self, k: f32) -> Material {
        self.refraction *= k;
        self.depth *= k;
        self.outer_refraction *= k;
        self.outer_depth *= k;
        self.pinch *= k;
        self.pinch_width *= k;
        self.rim_width *= k.max(1.0).sqrt();
        self.shadow_radius *= k;
        self.shadow_y *= k;
        self
    }

    /// Mixes towards `other`: `t` = 0 gives `self`, 1 gives `other`. Used
    /// when one kind of glass turns into another.
    pub fn lerp(&self, other: &Material, t: f32) -> Material {
        let o = other;
        let l = |a: f32, b: f32| lerp(a, b, t);
        let l2 = |a: (f32, f32), b: (f32, f32)| (l(a.0, b.0), l(a.1, b.1));
        // A slope of 0 stands for an even rise over the range, so that is
        // what it mixes as.
        let slope = |a: f32, a_range: (f32, f32), b: f32, b_range: (f32, f32)| match (a == 0.0, b == 0.0) {
            (true, false) if t > 0.0 => l(a_range.1 - a_range.0, b),
            (false, true) if t < 1.0 => l(a, b_range.1 - b_range.0),
            _ => l(a, b),
        };
        Material {
            refraction: l(self.refraction, o.refraction),
            depth: l(self.depth, o.depth),
            outer_refraction: l(self.outer_refraction, o.outer_refraction),
            outer_depth: l(self.outer_depth, o.outer_depth),
            pinch: l(self.pinch, o.pinch),
            pinch_width: l(self.pinch_width, o.pinch_width),
            sideways: l(self.sideways, o.sideways),
            dispersion: l(self.dispersion, o.dispersion),
            corner_dispersion: l(self.corner_dispersion, o.corner_dispersion),
            across_dispersion: l(self.across_dispersion, o.across_dispersion),
            blur: l(self.blur, o.blur),
            haze: l(self.haze, o.haze),
            haze_radius: l(self.haze_radius, o.haze_radius),
            magnify: l(self.magnify, o.magnify),
            light_range: l2(self.light_range, o.light_range),
            dark_range: l2(self.dark_range, o.dark_range),
            range_slope: (
                slope(self.range_slope.0, self.light_range, o.range_slope.0, o.light_range),
                slope(self.range_slope.1, self.dark_range, o.range_slope.1, o.dark_range),
            ),
            saturation: l(self.saturation, o.saturation),
            rim: l(self.rim, o.rim),
            rim_width: l(self.rim_width, o.rim_width),
            rim_base: l(self.rim_base, o.rim_base),
            dark_edge: l(self.dark_edge, o.dark_edge),
            edge_sides: l(self.edge_sides, o.edge_sides),
            light_spill: l(self.light_spill, o.light_spill),
            inner_glow: l(self.inner_glow, o.inner_glow),
            inner_shadow: l(self.inner_shadow, o.inner_shadow),
            shadow: l(self.shadow, o.shadow),
            shadow_radius: l(self.shadow_radius, o.shadow_radius),
            shadow_y: l(self.shadow_y, o.shadow_y),
            shadow_tint: l(self.shadow_tint, o.shadow_tint),
            shadow_hollow: l(self.shadow_hollow, o.shadow_hollow),
            tint: match (self.tint, o.tint) {
                (None, None) => None,
                (Some(a), Some(b)) => Some(a.lerp(b, t)),
                (Some(a), None) => Some(a.fade(1.0 - t)),
                (None, Some(b)) => Some(b.fade(t)),
            },
            tint_follow: l(self.tint_follow, o.tint_follow),
            glass_tint_response: l(self.glass_tint_response, o.glass_tint_response),
            liquidity: l(self.liquidity, o.liquidity),
        }
    }
}

/// One shape of a glass element. Shapes of one element that come close fuse
/// like drops of liquid.
#[derive(Clone, Copy, Debug)]
pub struct GlassShape {
    /// Where the shape is.
    pub rect: Rect,
    /// Its corners.
    pub corner: Corner,
    /// A color for this shape only, instead of the material tint.
    pub tint: Option<Color>,
}

impl GlassShape {
    /// Creates a shape.
    pub fn new(rect: Rect, corner: impl Into<Corner>) -> Self {
        Self { rect, corner: corner.into(), tint: None }
    }
    /// Colors this shape only.
    pub fn tint(mut self, color: Option<Color>) -> Self {
        self.tint = color;
        self
    }
}

/// The shapes of one glass element. Up to two are kept inline, so most
/// elements paint without a heap allocation. It derefs to a slice.
#[derive(Clone, Debug)]
pub struct GlassShapes {
    len: usize,
    inline: [GlassShape; 2],
    /// Every shape once there are more than two.
    more: Vec<GlassShape>,
}

impl GlassShapes {
    const EMPTY: GlassShape = GlassShape { rect: Rect::NOTHING, corner: Corner::Radius(0.0), tint: None };

    /// Creates an empty list.
    pub const fn new() -> Self {
        Self { len: 0, inline: [Self::EMPTY; 2], more: Vec::new() }
    }
    /// Adds a shape.
    pub fn push(&mut self, shape: GlassShape) {
        if self.len < 2 {
            self.inline[self.len] = shape;
        } else {
            if self.len == 2 {
                self.more.extend_from_slice(&self.inline);
            }
            self.more.push(shape);
        }
        self.len += 1;
    }
    /// Removes every shape and keeps the memory.
    pub fn clear(&mut self) {
        self.len = 0;
        self.more.clear();
    }
}

impl Default for GlassShapes {
    fn default() -> Self {
        Self::new()
    }
}

impl std::ops::Deref for GlassShapes {
    type Target = [GlassShape];
    fn deref(&self) -> &[GlassShape] {
        if self.len > 2 { &self.more } else { &self.inline[..self.len] }
    }
}

impl std::ops::DerefMut for GlassShapes {
    fn deref_mut(&mut self) -> &mut [GlassShape] {
        if self.len > 2 { &mut self.more } else { &mut self.inline[..self.len] }
    }
}

impl FromIterator<GlassShape> for GlassShapes {
    fn from_iter<I: IntoIterator<Item = GlassShape>>(iter: I) -> Self {
        let mut list = Self::new();
        iter.into_iter().for_each(|s| list.push(s));
        list
    }
}

impl Extend<GlassShape> for GlassShapes {
    fn extend<I: IntoIterator<Item = GlassShape>>(&mut self, iter: I) {
        iter.into_iter().for_each(|s| self.push(s));
    }
}

impl From<Vec<GlassShape>> for GlassShapes {
    fn from(shapes: Vec<GlassShape>) -> Self {
        if shapes.len() > 2 {
            Self { len: shapes.len(), inline: [Self::EMPTY; 2], more: shapes }
        } else {
            shapes.into_iter().collect()
        }
    }
}

impl<const N: usize> From<[GlassShape; N]> for GlassShapes {
    fn from(shapes: [GlassShape; N]) -> Self {
        shapes.into_iter().collect()
    }
}

/// A glass element ready to paint with [`Painter::glass`](crate::Painter::glass).
///
/// Call [`Context::prepare_glass`](crate::Context::prepare_glass) before
/// painting, so the element adapts to what is behind it.
#[derive(Clone, Debug)]
pub struct Glass {
    /// The shapes of the element. Usually one.
    pub shapes: GlassShapes,
    /// The material.
    pub material: Material,
    /// Width in points of the blend between shapes. Shapes closer than half of
    /// it are bridged by a liquid neck where their outlines face each other,
    /// and the rest of their outline keeps its shape. Glass blends while it
    /// moves: animate it to 0 as shapes come to rest apart, or put them in a
    /// [`GlassContainer`](crate::widgets::container::GlassContainer), which
    /// does it for you.
    pub fuse: f32,
    /// How formed the element is, from 0 (absent) to 1. It scales the optics,
    /// not just the opacity, so glass appears by thickening.
    pub presence: f32,
    /// 0 is light glass, 1 dark glass. `None` follows
    /// [`Theme::dark`](crate::Theme::dark).
    pub darkness: Option<f32>,
    /// Extra shadow over busy content.
    pub shadow_boost: f32,
    /// Even brightening, used as press feedback.
    pub brightness: f32,
    /// Extra rotation of the highlights, in radians.
    pub light_bend: f32,
    /// Light under a finger or pointer that presses the glass: where it
    /// touches, in points, and how strong the light is, from 0 to 1. Set by
    /// [`PressEffect::apply`](crate::widgets::press::PressEffect::apply).
    pub glow: Option<(Vec2, f32)>,
    /// Who the element is inside a
    /// [`GlassContainer`](crate::widgets::container::GlassContainer), so it
    /// can morph from frame to frame. Without one it is the id given to
    /// [`Context::prepare_glass`](crate::Context::prepare_glass), else its
    /// place among the container's glass.
    pub id: Option<crate::Id>,
    /// Measure the backdrop for this slot.
    pub(crate) stat_key: Option<u64>,
    /// The refraction and shadow of the material before a press raised them.
    pub(crate) unpressed: Option<(f32, f32)>,
    /// What sets each shape apart from the rest of the element. Empty when
    /// they are all alike.
    pub(crate) parts: Vec<GlassPart>,
}

/// How one shape of a glass element differs from the others: pieces of glass
/// drawn as one element keep their own press and blend only with the
/// neighbour they are merging with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlassPart {
    /// Share of [`Glass::fuse`] the shape blends with, from 0 to 1.
    pub fuse: f32,
    /// Share of the refraction and the shadow of the material.
    pub refraction: f32,
    pub shadow: f32,
    pub brightness: f32,
    pub glow: Option<(Vec2, f32)>,
}

impl Glass {
    /// The default of [`Glass::fuse`] and of the spacing of a
    /// [`GlassContainer`](crate::widgets::container::GlassContainer), in
    /// points.
    pub const DEFAULT_FUSE: f32 = 12.0;

    /// Creates an element of one shape.
    pub fn new(rect: Rect, corner: impl Into<Corner>, material: Material) -> Self {
        Self::group([GlassShape::new(rect, corner)], material)
    }
    /// Creates an element of several shapes that fuse where they come close.
    /// Takes a `Vec`, an array or a [`GlassShapes`].
    pub fn group(shapes: impl Into<GlassShapes>, material: Material) -> Self {
        Self {
            shapes: shapes.into(),
            material,
            fuse: Glass::DEFAULT_FUSE,
            presence: 1.0,
            darkness: None,
            shadow_boost: 0.0,
            brightness: 0.0,
            light_bend: 0.0,
            glow: None,
            id: None,
            stat_key: None,
            unpressed: None,
            parts: Vec::new(),
        }
    }
    /// Sets [`Glass::id`].
    pub fn id(mut self, id: impl std::hash::Hash) -> Self {
        self.id = Some(crate::Id::new(id));
        self
    }
    /// Sets [`Glass::presence`].
    pub fn presence(mut self, presence: f32) -> Self {
        self.presence = presence.clamp(0.0, 1.0);
        self
    }
    /// Sets [`Glass::glow`]: light at `position` with `strength` from 0 to 1.
    pub fn glow(mut self, position: Vec2, strength: f32) -> Self {
        self.glow = (strength > 0.001).then_some((position, strength.min(1.0)));
        self
    }
    /// Sets [`Glass::fuse`].
    pub fn fuse(mut self, distance: f32) -> Self {
        self.fuse = distance;
        self
    }
    /// Sets [`Glass::darkness`].
    pub fn darkness(mut self, darkness: f32) -> Self {
        self.darkness = Some(darkness.clamp(0.0, 1.0));
        self
    }
    /// The material as it is without a press.
    pub(crate) fn at_rest(&self) -> Material {
        let mut m = self.material;
        if let Some(rest) = self.unpressed {
            (m.refraction, m.shadow) = rest;
        }
        m
    }
    /// Returns the rectangle around all shapes.
    pub fn bounds(&self) -> Rect {
        self.shapes.iter().fold(Rect::NOTHING, |a, s| a.union(s.rect))
    }
}
