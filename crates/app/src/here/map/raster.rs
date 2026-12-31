//! Draws the map into a picture. The kit's own shapes are too slow for the
//! tens of thousands of points of a brain, so this computer's processor does
//! it, and only when something changed.

use super::world::{Spot, add, scale, shell, sub};

/// Where one looks from.
#[derive(Clone, Copy, PartialEq)]
pub struct Camera {
    /// Around the upright axis, and up or down.
    pub turn: f32,
    pub tilt: f32,
    pub distance: f32,
    pub target: Spot,
}

/// Half of the angle that is seen from top to bottom.
const HALF_VIEW: f32 = 0.349_066;
/// The distance at which a point has the size that it was given.
const USUAL: f32 = 4.2;
const NEAREST: f32 = 0.05;
pub const NIGHT: [u8; 3] = [6, 8, 18];

/// A camera with its axes worked out for one picture.
#[derive(Clone, Copy)]
pub struct View {
    eye: Spot,
    right: Spot,
    up: Spot,
    back: Spot,
    middle: [f32; 2],
    zoom: f32,
}

fn dot(a: Spot, b: Spot) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl View {
    /// `width` and `height` in whatever unit the answers shall have.
    pub fn new(camera: &Camera, width: f32, height: f32) -> Self {
        let (sin, cos) = camera.turn.sin_cos();
        let (rise, flat) = camera.tilt.sin_cos();
        let back = [flat * sin, rise, flat * cos];
        Self {
            eye: add(camera.target, scale(back, camera.distance)),
            right: [cos, 0.0, -sin],
            up: [-rise * sin, flat, -rise * cos],
            back,
            middle: [width / 2.0, height / 2.0],
            zoom: height / 2.0 / HALF_VIEW.tan(),
        }
    }

    /// Place on the picture and distance; None for what is behind the eye.
    pub fn place(&self, spot: Spot) -> Option<[f32; 3]> {
        let from = sub(spot, self.eye);
        let far = -dot(from, self.back);
        if far < NEAREST {
            return None;
        }
        let by = self.zoom / far;
        let x = self.middle[0] + dot(from, self.right) * by;
        let y = self.middle[1] - dot(from, self.up) * by;
        Some([x, y, far])
    }
}

/// A camera distance from which a ball around the target is seen whole.
pub fn distance_for(radius: f32, width: f32, height: f32) -> f32 {
    let narrow = (HALF_VIEW.tan() * (width / height).min(1.0)).atan();
    radius / narrow.sin()
}

#[derive(Clone, Copy)]
pub struct Point {
    pub spot: Spot,
    /// Width in points at the usual distance.
    pub size: f32,
    pub color: [u8; 3],
    pub alpha: f32,
    /// What stays of it behind the shell: 0 to 1.
    pub behind: f32,
}

#[derive(Clone, Copy)]
pub struct Line {
    pub from: Spot,
    pub to: Spot,
    pub color: [u8; 3],
    pub alpha: f32,
    pub width: f32,
    pub behind: f32,
}

#[derive(Default)]
pub struct Drawing {
    /// Below the lines, and above them.
    pub under: Vec<Point>,
    pub lines: Vec<Line>,
    pub over: Vec<Point>,
}

struct Dot {
    at: [f32; 2],
    radius: f32,
    color: [i32; 3],
    /// 0 to 256.
    alpha: i32,
}

struct Stroke {
    from: [f32; 3],
    to: [f32; 3],
    color: [i32; 3],
    alpha: f32,
    width: f32,
    behind: f32,
}

/// How far the shell is, for blocks of pixels.
struct Hidden {
    width: usize,
    height: usize,
    far: Vec<f32>,
}

impl Hidden {
    const BLOCK: f32 = 4.0;

    fn new(view: &View, width: usize, height: usize) -> Self {
        let blocks = |n: usize| (n as f32 / Self::BLOCK).ceil() as usize + 1;
        let (width, height) = (blocks(width), blocks(height));
        let mut hidden = Self {
            width,
            height,
            far: vec![f32::INFINITY; width * height],
        };
        let shell = shell();
        let corners: Vec<Option<[f32; 3]>> = shell.spots.iter().map(|s| view.place(*s)).collect();
        for face in &shell.faces {
            let [a, b, c] = face.map(|i| corners[usize::from(i)]);
            if let (Some(a), Some(b), Some(c)) = (a, b, c) {
                hidden.face([a, b, c].map(|p| [p[0] / Self::BLOCK, p[1] / Self::BLOCK, p[2]]));
            }
        }
        hidden
    }

    fn face(&mut self, [a, b, c]: [[f32; 3]; 3]) {
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area.abs() < 1e-6 {
            return;
        }
        let low = |k: usize| a[k].min(b[k]).min(c[k]).floor().max(0.0) as usize;
        let high = |k: usize, most: usize| {
            let end = a[k].max(b[k]).max(c[k]).ceil().max(0.0) as usize;
            (end + 1).min(most)
        };
        for y in low(1)..high(1, self.height) {
            for x in low(0)..high(0, self.width) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let share = |p: [f32; 3], q: [f32; 3]| {
                    ((p[0] - px) * (q[1] - py) - (q[0] - px) * (p[1] - py)) / area
                };
                let (u, v, w) = (share(b, c), share(c, a), share(a, b));
                if u >= -0.01 && v >= -0.01 && w >= -0.01 {
                    let far = u * a[2] + v * b[2] + w * c[2];
                    let known = &mut self.far[y * self.width + x];
                    *known = known.min(far);
                }
            }
        }
    }

    fn hides(&self, x: f32, y: f32, far: f32) -> bool {
        if x < 0.0 || y < 0.0 {
            return false;
        }
        let (x, y) = ((x / Self::BLOCK) as usize, (y / Self::BLOCK) as usize);
        x < self.width && y < self.height && far > self.far[y * self.width + x]
    }
}

/// How much of a dot is seen, and how bright it is, from its middle to its
/// edge; by the square of the distance.
struct Falloff([(i32, i32); 256]);

impl Falloff {
    fn new() -> Self {
        let smooth = |from: f32, to: f32, v: f32| {
            let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let mut table = [(0, 0); 256];
        for (i, entry) in table.iter_mut().enumerate() {
            let from_middle = (i as f32 / 256.0).sqrt() * 0.5;
            let seen = 1.0 - smooth(0.12, 0.5, from_middle);
            *entry = ((seen * 256.0) as i32, ((0.82 + seen * 0.5) * 256.0) as i32);
        }
        Self(table)
    }
}

fn parts() -> usize {
    const MOST: usize = 8;
    std::thread::available_parallelism().map_or(1, |n| n.get().min(MOST))
}

/// The picture as RGBA. `scale` is how many pixels one point has; with `xray`
/// nothing hides behind the shell.
pub fn draw(
    drawing: &Drawing,
    camera: &Camera,
    (width, height): (usize, usize),
    scale: f32,
    xray: bool,
) -> Vec<u8> {
    let view = View::new(camera, width as f32, height as f32);
    let hidden = (!xray).then(|| Hidden::new(&view, width, height));
    let hidden = hidden.as_ref();
    let under = dots(&drawing.under, &view, hidden, scale);
    let over = dots(&drawing.over, &view, hidden, scale);
    let strokes = strokes(&drawing.lines, &view, scale);
    let falloff = Falloff::new();

    let mut pixels = vec![255; width * height * 4];
    let rows = height.div_ceil(parts()).max(1);
    std::thread::scope(|scope| {
        for (i, strip) in pixels.chunks_mut(rows * width * 4).enumerate() {
            let (under, over, strokes, falloff) = (&under, &over, &strokes, &falloff);
            let work = move || {
                let mut strip = Strip {
                    width,
                    top: i * rows,
                    rows: strip.len() / width / 4,
                    pixels: strip,
                };
                strip.fill(NIGHT);
                strip.dots(under, falloff);
                for stroke in strokes {
                    strip.stroke(stroke, hidden);
                }
                strip.dots(over, falloff);
            };
            scope.spawn(work);
        }
    });
    pixels
}

fn dots(points: &[Point], view: &View, hidden: Option<&Hidden>, scale: f32) -> Vec<Dot> {
    let dot = |point: &Point| {
        let [x, y, far] = view.place(point.spot)?;
        let is_hidden = point.behind < 1.0 && hidden.is_some_and(|h| h.hides(x, y, far));
        let alpha = point.alpha * if is_hidden { point.behind } else { 1.0 };
        (alpha > 0.004).then(|| Dot {
            at: [x, y],
            radius: (point.size * scale * USUAL / far.max(0.6) / 2.0).max(0.6),
            color: point.color.map(i32::from),
            alpha: (alpha * 256.0) as i32,
        })
    };
    points.iter().filter_map(dot).collect()
}

fn strokes(lines: &[Line], view: &View, scale: f32) -> Vec<Stroke> {
    let stroke = |line: &Line| {
        Some(Stroke {
            from: view.place(line.from)?,
            to: view.place(line.to)?,
            color: line.color.map(i32::from),
            alpha: line.alpha,
            width: (line.width * scale).max(0.8),
            behind: line.behind,
        })
    };
    lines.iter().filter_map(stroke).collect()
}

/// Some rows of the picture, for one thread.
struct Strip<'a> {
    width: usize,
    top: usize,
    rows: usize,
    pixels: &'a mut [u8],
}

impl Strip<'_> {
    fn fill(&mut self, color: [u8; 3]) {
        for pixel in self.pixels.as_chunks_mut::<4>().0 {
            pixel[..3].copy_from_slice(&color);
        }
    }

    fn mix(pixel: &mut [u8], color: [i32; 3], alpha: i32) {
        for (old, new) in pixel.iter_mut().zip(color) {
            let was = i32::from(*old);
            *old = (was + (((new - was) * alpha) >> 8)) as u8;
        }
    }

    /// First and last pixel between two places, within `most`.
    fn span(from: f32, to: f32, start: usize, most: usize) -> std::ops::Range<usize> {
        let first = (from.floor() - start as f32).max(0.0) as usize;
        let end = (to.ceil() - start as f32 + 1.0).max(0.0) as usize;
        first.min(most)..end.min(most)
    }

    fn dots(&mut self, dots: &[Dot], falloff: &Falloff) {
        for dot in dots {
            let [x, y] = dot.at;
            let r = dot.radius;
            let rows = Self::span(y - r, y + r, self.top, self.rows);
            let columns = Self::span(x - r, x + r, 0, self.width);
            if rows.is_empty() || columns.is_empty() {
                continue;
            }
            let to_table = 256.0 / (r * r);
            for row in rows {
                let dy = (self.top + row) as f32 + 0.5 - y;
                let start = row * self.width;
                let line = &mut self.pixels[(start + columns.start) * 4..(start + columns.end) * 4];
                for (pixel, column) in line.as_chunks_mut::<4>().0.iter_mut().zip(columns.clone()) {
                    let dx = column as f32 + 0.5 - x;
                    let at = ((dx * dx + dy * dy) * to_table) as usize;
                    let Some((seen, light)) = falloff.0.get(at) else {
                        continue;
                    };
                    let color = dot.color.map(|c| ((c * light) >> 8).min(255));
                    Self::mix(&mut pixel[..3], color, (seen * dot.alpha) >> 8);
                }
            }
        }
    }

    /// A line that is brighter at its end, which shows its direction.
    fn stroke(&mut self, stroke: &Stroke, hidden: Option<&Hidden>) {
        let (a, b) = (stroke.from, stroke.to);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let is_flat = dx.abs() >= dy.abs();
        let long = if is_flat { dx } else { dy };
        if long.abs() < 0.5 {
            return;
        }
        let (along, across) = if is_flat { (0, 1) } else { (1, 0) };
        let (start, most) = if is_flat {
            (0, self.width)
        } else {
            (self.top, self.rows)
        };
        let slope = (b[across] - a[across]) / long;
        // Seen from the side, a slanted line is wider than it is thick.
        let half = stroke.width / 2.0 * (1.0 + slope * slope).sqrt();
        let (low, high) = (a[along].min(b[along]), a[along].max(b[along]));
        for i in Self::span(low, high, start, most) {
            let place = (start + i) as f32 + 0.5;
            let share = ((place - a[along]) / long).clamp(0.0, 1.0);
            let middle = a[across] + share * long * slope;
            let (x, y) = if is_flat {
                (place, middle)
            } else {
                (middle, place)
            };
            let far = 1.0 / ((1.0 - share) / a[2] + share / b[2]);
            let is_hidden = hidden.is_some_and(|h| h.hides(x, y, far));
            let seen = if is_hidden { stroke.behind } else { 1.0 };
            let alpha = stroke.alpha * seen * (0.55 + 0.45 * share);
            let (start, most) = if is_flat {
                (self.top, self.rows)
            } else {
                (0, self.width)
            };
            for j in Self::span(middle - half - 1.0, middle + half + 1.0, start, most) {
                let aside = ((start + j) as f32 + 0.5 - middle).abs();
                let cover = (half + 0.5 - aside).clamp(0.0, 1.0);
                let index = if is_flat {
                    j * self.width + i
                } else {
                    i * self.width + j
                };
                let pixel = &mut self.pixels[index * 4..index * 4 + 3];
                Self::mix(pixel, stroke.color, (alpha * cover * 256.0) as i32);
            }
        }
    }
}
