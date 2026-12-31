//! The one space that everything on the map stands in: the outline of a real
//! brain. Every item has its place from its own id, so nothing moves when
//! something else is hidden.

use std::sync::OnceLock;

pub type Spot = [f32; 3];

/// Middle and half size of the brain.
pub const CENTER: Spot = [0.0, -0.04, 0.0];
pub const RADII: Spot = [0.72, 0.68, 0.86];
/// How near to the surface a memory, a folder and a group of files may stand,
/// so that what is drawn around them stays inside too.
const MEMORY_SHARE: f32 = 0.88;
pub const FOLDER_SHARE: f32 = 0.82;

/// The box that `cortex_core` places memories in.
const CORE_HALF: Spot = [1.05, 0.94, 1.08];
const CORE_MIDDLE: f32 = 0.02;

/// Points on the surface of a brain, sorted by region. See `brain/README.md`.
pub struct Atlas {
    pub spots: Vec<Spot>,
    pub regions: Vec<u8>,
    /// First point and number of points of each region.
    pub parts: Vec<(usize, usize)>,
    body: Body,
}

pub fn atlas() -> &'static Atlas {
    static ATLAS: OnceLock<Atlas> = OnceLock::new();
    ATLAS.get_or_init(|| read_atlas(include_bytes!("../../../brain/atlas.bin")))
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn spots(bytes: &[u8], scale: f32) -> Vec<Spot> {
    let read = |at| f32::from(half(bytes, at).cast_signed()) / scale;
    let starts = (0..bytes.len() / 6).map(|i| i * 6);
    starts
        .map(|at| [read(at), read(at + 2), read(at + 4)])
        .collect()
}

fn read_atlas(bytes: &[u8]) -> Atlas {
    let regions = usize::from(bytes[5]);
    let count = usize::from(half(bytes, 6));
    let scale = f32::from(half(bytes, 8));
    let table = &bytes[10..10 + regions * 5];
    let mut parts = vec![(0, 0); regions];
    for row in table.chunks(5) {
        parts[usize::from(row[0])] = (usize::from(half(row, 1)), usize::from(half(row, 3)));
    }
    let (places, regions) = bytes[10 + regions * 5..].split_at(count * 6);
    let spots = spots(places, scale);
    let body = Body::new(&spots);
    Atlas {
        spots,
        regions: regions.to_vec(),
        parts,
        body,
    }
}

/// A coarse shell inside the brain; what lies behind it is not seen.
pub struct Shell {
    pub spots: Vec<Spot>,
    pub faces: Vec<[u16; 3]>,
}

pub fn shell() -> &'static Shell {
    static SHELL: OnceLock<Shell> = OnceLock::new();
    SHELL.get_or_init(|| {
        let bytes = include_bytes!("../../../brain/occluder.bin");
        let corners = usize::from(half(bytes, 6));
        let scale = f32::from(half(bytes, 10));
        let (places, faces) = bytes[12..].split_at(corners * 6);
        let face = |f: &[u8; 6]| [half(f, 0), half(f, 2), half(f, 4)];
        Shell {
            spots: spots(places, scale),
            faces: faces.as_chunks::<6>().0.iter().map(face).collect(),
        }
    })
}

/// Which small cubes belong to the brain. A brain has folds, so a place can be
/// inside its outer form and still lie in the open.
struct Body {
    start: Spot,
    size: [usize; 3],
    outside: Vec<bool>,
}

impl Body {
    const CELL: f32 = 0.025;
    /// Thick enough to close the gaps between the points of the surface.
    const WALL: f32 = 0.045;

    fn new(spots: &[Spot]) -> Self {
        let pad = Self::WALL + 2.0 * Self::CELL;
        let edge = |k: usize, pick: fn(f32, f32) -> f32| {
            spots.iter().map(|s| s[k]).reduce(pick).unwrap_or(0.0)
        };
        let start = [0, 1, 2].map(|k| edge(k, f32::min) - pad);
        let size =
            [0, 1, 2].map(|k| ((edge(k, f32::max) + pad - start[k]) / Self::CELL).ceil() as usize);
        let mut body = Self {
            start,
            size,
            outside: vec![false; size[0] * size[1] * size[2]],
        };
        let wall = body.wall(spots);
        body.flood(&wall);
        body
    }

    fn index(&self, at: [usize; 3]) -> usize {
        (at[0] * self.size[1] + at[1]) * self.size[2] + at[2]
    }

    fn wall(&self, spots: &[Spot]) -> Vec<bool> {
        let mut wall = vec![false; self.outside.len()];
        let reach = (Self::WALL / Self::CELL).ceil() as i32;
        for spot in spots {
            let cell = [0, 1, 2].map(|k| ((spot[k] - self.start[k]) / Self::CELL) as i32);
            for x in -reach..=reach {
                for y in -reach..=reach {
                    for z in -reach..=reach {
                        // The border around all points is wider than the reach.
                        let at = [cell[0] + x, cell[1] + y, cell[2] + z].map(|v| v as usize);
                        let middle =
                            |k: usize| self.start[k] + (at[k] as f32 + 0.5) * Self::CELL - spot[k];
                        if length([middle(0), middle(1), middle(2)]) <= Self::WALL {
                            let index = self.index(at);
                            wall[index] = true;
                        }
                    }
                }
            }
        }
        wall
    }

    /// What can be reached from the border without crossing the wall.
    fn flood(&mut self, wall: &[bool]) {
        let mut next = vec![[0_usize; 3]];
        self.outside[0] = true;
        while let Some(at) = next.pop() {
            for k in 0..3 {
                for step in [-1, 1] {
                    let mut there = at;
                    let Some(moved) = at[k].checked_add_signed(step) else {
                        continue;
                    };
                    if moved >= self.size[k] {
                        continue;
                    }
                    there[k] = moved;
                    let index = self.index(there);
                    if !wall[index] && !self.outside[index] {
                        self.outside[index] = true;
                        next.push(there);
                    }
                }
            }
        }
    }

    fn holds(&self, spot: Spot) -> bool {
        let cell = [0, 1, 2].map(|k| ((spot[k] - self.start[k]) / Self::CELL).floor());
        let fits = (0..3).all(|k| cell[k] >= 0.0 && cell[k] < self.size[k] as f32);
        fits && !self.outside[self.index(cell.map(|v| v as usize))]
    }
}

pub fn length(v: Spot) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

pub fn add(a: Spot, b: Spot) -> Spot {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: Spot, b: Spot) -> Spot {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: Spot, by: f32) -> Spot {
    a.map(|v| v * by)
}

/// 1 on the outer form of the brain, less inside it.
pub fn depth(spot: Spot) -> f32 {
    let from = sub(spot, CENTER);
    length([from[0] / RADII[0], from[1] / RADII[1], from[2] / RADII[2]])
}

/// The nearest place inside, in the same direction from the middle.
pub fn inside(spot: Spot, share: f32) -> Spot {
    let depth = depth(spot);
    if depth <= share {
        return spot;
    }
    add(CENTER, scale(sub(spot, CENTER), share / depth))
}

/// Out of a fold and into the brain, towards its middle.
fn out_of_fold(spot: Spot) -> Spot {
    const STEP: f32 = 0.01;
    let body = &atlas().body;
    let way = sub(CENTER, spot);
    let far = length(way);
    let steps = (far / STEP) as usize;
    let place = |i: usize| add(spot, scale(way, i as f32 * STEP / far));
    (0..=steps)
        .map(|i| if i == 0 { spot } else { place(i) })
        .find(|s| body.holds(*s))
        .unwrap_or(spot)
}

/// A place next to something, held inside the brain.
pub fn beside(spot: Spot) -> Spot {
    out_of_fold(inside(spot, 1.0))
}

/// The place of a memory, from the place that the core gave it.
pub fn of_memory(spot: Spot) -> Spot {
    let mapped = [
        spot[0] * RADII[0] / CORE_HALF[0],
        CENTER[1] + (spot[1] - CORE_MIDDLE) * RADII[1] / CORE_HALF[1],
        spot[2] * RADII[2] / CORE_HALF[2],
    ];
    out_of_fold(inside(mapped, MEMORY_SHARE))
}

/// The same number for the same text, on every computer and in every version.
pub fn hash(text: &str) -> u32 {
    text.encode_utf16().fold(0x811c_9dc5, |h, c| {
        (h ^ u32::from(c)).wrapping_mul(0x0100_0193)
    })
}

/// The place of a folder: below one point of the surface.
pub fn of_folder(key: &str) -> Spot {
    const NEAREST: f32 = 0.5;
    let seed = hash(&format!("hra-anchor|module:{key}"));
    let atlas = atlas();
    let (start, count) = atlas.parts[seed as usize % atlas.parts.len()];
    let point = atlas.spots[start + (seed >> 8) as usize % count.max(1)];
    let jitter = ((seed >> 16) % 1024) as f32 / 1024.0;
    let share = NEAREST + jitter * (FOLDER_SHARE - NEAREST);
    inside(add(CENTER, scale(sub(point, CENTER), share)), FOLDER_SHARE)
}

/// Number of the surface point that is nearest to a place.
pub fn nearest_point(spot: Spot) -> usize {
    let far = |s: &Spot| length(sub(*s, spot));
    let points = atlas().spots.iter().enumerate();
    let nearest = points.min_by(|a, b| far(a.1).total_cmp(&far(b.1)));
    nearest.map_or(0, |(at, _)| at)
}
