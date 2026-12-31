//! Which folders stand for the files of a project, and where folders and
//! files are drawn. Without chance: the same project looks the same each time.

use std::collections::{BTreeMap, HashMap};

use cortex_core::api::{CodeGraphData, CodeGraphFile};

use super::world::{self, CENTER, FOLDER_SHARE, RADII, Spot, add, scale, sub};

/// Most folders that can be told apart by their names at once.
const MOST_FOLDERS: usize = 24;
/// A folder with more files is opened into the folders in it.
const SPLIT_ABOVE: usize = 12;
/// Smaller folders stay with the one around them.
const FEWEST_FILES: usize = 3;
/// Files around a chosen one until all links are wanted.
pub const MOST_NEIGHBORS: usize = 28;
/// More points than this are not pushed apart, as that takes too long.
const MOST_PUSHED: usize = 160;

/// Files, links and folders of the project, with numbers instead of names.
#[derive(Default)]
pub struct Code {
    pub folders: Vec<Folder>,
    /// The folder of each file.
    pub folder_of: Vec<usize>,
    pub links: Vec<Link>,
    pub by_path: HashMap<String, usize>,
}

pub struct Folder {
    pub key: String,
    pub files: Vec<usize>,
    pub spot: Spot,
}

/// Between two files, or between two folders.
#[derive(Clone, Default)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub calls: u32,
    pub imports: u32,
    pub weight: f64,
    pub names: Vec<String>,
    pub name_count: usize,
}

impl Link {
    pub fn count(&self) -> u32 {
        self.calls + self.imports
    }

    pub fn relation(&self) -> &'static str {
        if self.calls > 0 && self.calls >= self.imports {
            "calls"
        } else {
            "imports"
        }
    }
}

impl Code {
    pub fn new(data: &CodeGraphData) -> Self {
        let numbered = data.files.iter().enumerate();
        let ids: HashMap<&str, usize> = numbered.map(|(i, f)| (f.id.as_str(), i)).collect();
        let link = |edge: &cortex_core::api::CodeGraphEdge| {
            Some(Link {
                from: *ids.get(edge.source.as_str())?,
                to: *ids.get(edge.target.as_str())?,
                calls: edge.calls,
                imports: edge.imports,
                weight: edge.weight,
                names: edge.names.clone(),
                name_count: edge.name_count,
            })
        };
        let links: Vec<Link> = data.edges.iter().filter_map(link).collect();
        let (mut folders, folder_of) = folders(&data.files);
        let between = folder_links(&links, &folder_of, |_| true);
        let spots = folder_spots(&folders, &between);
        for (folder, spot) in folders.iter_mut().zip(spots) {
            folder.spot = spot;
        }
        let paths = data.files.iter().enumerate();
        Self {
            folders,
            folder_of,
            links,
            by_path: paths.map(|(i, f)| (f.path.clone(), i)).collect(),
        }
    }
}

#[derive(Default)]
struct Dir {
    path: String,
    own: Vec<usize>,
    inner: BTreeMap<String, Dir>,
    total: usize,
}

struct Group {
    dir: Dir,
    total: usize,
    open: bool,
}

fn tree(files: &[CodeGraphFile]) -> Dir {
    let mut root = Dir::default();
    for (i, file) in files.iter().enumerate() {
        let mut dir = &mut root;
        dir.total += 1;
        let parts: Vec<&str> = file.path.split('/').filter(|p| !p.is_empty()).collect();
        for name in parts.iter().take(parts.len().saturating_sub(1)) {
            let path = if dir.path.is_empty() {
                (*name).to_string()
            } else {
                format!("{}/{name}", dir.path)
            };
            dir = dir.inner.entry((*name).to_string()).or_default();
            dir.path = path;
            dir.total += 1;
        }
        dir.own.push(i);
    }
    root
}

/// Steps over folders that hold nothing but one other folder.
fn unwrapped(mut dir: Dir) -> Dir {
    while dir.own.is_empty() && dir.inner.len() == 1 {
        if let Some((_, inner)) = dir.inner.pop_first() {
            dir = inner;
        }
    }
    dir
}

/// Opens the largest folders first until all are small enough or there are as
/// many as can be named, so that a tool with ten files and a project with
/// thousands both have a readable number of folders.
fn groups(files: &[CodeGraphFile]) -> Vec<Group> {
    let whole = unwrapped(tree(files));
    let group = |dir: Dir| Group {
        total: dir.total,
        dir,
        open: true,
    };
    let mut groups = vec![group(whole)];
    let mut is_first = true;
    loop {
        let can_open = |g: &Group| g.open && (is_first || g.total > SPLIT_ABOVE);
        let all = groups.iter().enumerate();
        let largest = all
            .filter(|(_, g)| can_open(g) && !g.dir.inner.is_empty())
            .max_by(|a, b| {
                let by_size = a.1.total.cmp(&b.1.total);
                by_size.then_with(|| b.1.dir.path.cmp(&a.1.dir.path))
            });
        let Some((at, _)) = largest else {
            return groups;
        };
        let fewest = if is_first { 1 } else { FEWEST_FILES };
        is_first = false;
        let room = MOST_FOLDERS.saturating_sub(groups.len());
        let next = &mut groups[at];
        next.open = false;
        let inner = next.dir.inner.iter();
        let mut large: Vec<(usize, String)> = inner
            .filter(|(_, d)| d.total >= fewest)
            .map(|(name, d)| (d.total, name.clone()))
            .collect();
        large.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let empties = next.dir.own.is_empty() && large.len() == next.dir.inner.len();
        if !(empties && large.len() <= room + 1) {
            large.truncate(room);
        }
        let mut opened = Vec::new();
        for (total, name) in large {
            next.total -= total;
            opened.extend(next.dir.inner.remove(&name));
        }
        if next.total == 0 {
            groups.remove(at);
        }
        groups.extend(opened.into_iter().map(|dir| group(unwrapped(dir))));
    }
}

fn collect(dir: &Dir, into: &mut Vec<usize>) {
    into.extend(&dir.own);
    for inner in dir.inner.values() {
        collect(inner, into);
    }
}

fn folders(files: &[CodeGraphFile]) -> (Vec<Folder>, Vec<usize>) {
    let named = groups(files).into_iter().map(|group| {
        let mut own = Vec::new();
        collect(&group.dir, &mut own);
        own.sort_by(|a, b| files[*a].path.cmp(&files[*b].path));
        let path = group.dir.path;
        Folder {
            key: if path.is_empty() { "/".into() } else { path },
            files: own,
            spot: CENTER,
        }
    });
    let mut folders: Vec<Folder> = named.filter(|f| !f.files.is_empty()).collect();
    folders.sort_by(|a, b| a.key.cmp(&b.key));
    let mut folder_of = vec![0; files.len()];
    for (at, folder) in folders.iter().enumerate() {
        for file in &folder.files {
            folder_of[*file] = at;
        }
    }
    (folders, folder_of)
}

/// The links between files, added up to links between folders. Only files that
/// `shown` lets through count.
pub fn folder_links(
    links: &[Link],
    folder_of: &[usize],
    shown: impl Fn(usize) -> bool,
) -> Vec<Link> {
    let mut sums: BTreeMap<(usize, usize), Link> = BTreeMap::new();
    for link in links {
        let (from, to) = (folder_of[link.from], folder_of[link.to]);
        if from == to || !shown(link.from) || !shown(link.to) {
            continue;
        }
        let sum = sums.entry((from, to)).or_default();
        (sum.from, sum.to) = (from, to);
        sum.calls += link.calls;
        sum.imports += link.imports;
        // The strongest links come first.
        for name in &link.names {
            if sum.names.len() < 3 && !sum.names.contains(name) {
                sum.names.push(name.clone());
            }
        }
    }
    let strongest = sums.values().map(Link::count).max().unwrap_or(1);
    let mut sums: Vec<Link> = sums.into_values().collect();
    for link in &mut sums {
        link.weight = f64::from(link.count()).ln_1p() / f64::from(strongest).ln_1p();
    }
    sums
}

/// How a group of points may spread.
struct Room<'a> {
    radii: Spot,
    /// Wanted distance on the screen: names are wider than high.
    gap: [f32; 2],
    hold: &'a dyn Fn(Spot) -> Spot,
}

/// Linked points come together, points that would hide each other go apart.
fn relax(points: &mut [Spot], links: &[(usize, usize, f32)], room: &Room) {
    const FASTEST: f32 = 0.08;
    let count = points.len();
    if !(2..=MOST_PUSHED).contains(&count) {
        return;
    }
    let steps = if count <= 40 { 160 } else { 70 };
    for step in 0..steps {
        let cool = 1.0 - step as f32 / steps as f32;
        let mut moves = vec![[0.0; 3]; count];
        for i in 0..count {
            for j in i + 1..count {
                let push = apart(sub(points[i], points[j]), room.gap, cool, i % 2 == 0);
                moves[i] = add(moves[i], push);
                moves[j] = sub(moves[j], push);
            }
        }
        for (a, b, weight) in links {
            let pull = scale(sub(points[*b], points[*a]), 0.035 * weight * cool);
            moves[*a] = add(moves[*a], pull);
            moves[*b] = sub(moves[*b], pull);
        }
        for (point, by) in points.iter_mut().zip(moves) {
            let moved = add(*point, by.map(|v| v.clamp(-FASTEST, FASTEST)));
            let far = [0, 1, 2].map(|k| moved[k] / room.radii[k]);
            let far = world::length(far);
            *point = (room.hold)(scale(moved, 1.0 / far.max(1.0)));
        }
    }
}

fn apart(d: Spot, gap: [f32; 2], cool: f32, is_even: bool) -> Spot {
    const NEAR: f32 = 1e-4;
    let square = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] + 0.004;
    let mut push = scale(d, 0.0016 / square * cool);
    let (x, y) = (d[0] / gap[0], d[1] / gap[1]);
    let s = x.hypot(y);
    if s < 1.0 {
        let force = (1.0 - s) * 0.22;
        let (x, y) = if s > NEAR {
            (x / s, y / s)
        } else {
            (if is_even { 0.6 } else { -0.6 }, 0.8)
        };
        push[0] += x * force * gap[0];
        push[1] += y * force * gap[1];
    }
    push
}

/// Links as pairs of points with a strength of 0 to 1.
fn pairs(links: impl Iterator<Item = (usize, usize, u32)>) -> Vec<(usize, usize, f32)> {
    let mut sums: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    for (a, b, count) in links.filter(|(a, b, _)| a != b) {
        *sums.entry((a.min(b), a.max(b))).or_default() += count;
    }
    let most = sums.values().copied().max().unwrap_or(1).max(1) as f32;
    let strength = |count: u32| (count as f32).ln_1p() / most.ln_1p();
    sums.into_iter()
        .map(|((a, b), count)| (a, b, strength(count)))
        .collect()
}

fn folder_spots(folders: &[Folder], links: &[Link]) -> Vec<Spot> {
    let from_middle = |f: &Folder| sub(world::of_folder(&f.key), CENTER);
    let mut points: Vec<Spot> = folders.iter().map(from_middle).collect();
    let links = pairs(links.iter().map(|l| (l.from, l.to, l.count())));
    let room = Room {
        radii: scale(RADII, FOLDER_SHARE),
        gap: [0.36, 0.2],
        hold: &|p| p,
    };
    relax(&mut points, &links, &room);
    points
        .into_iter()
        .map(|p| world::inside(add(CENTER, p), 1.0))
        .collect()
}

const GOLDEN: f32 = 2.399_963_1;

/// The files of one folder, in a small cloud where the folder stands.
pub fn file_spots(files: &[usize], links: &[Link], folder: Spot) -> Vec<Spot> {
    const DEEPEST: f32 = 0.6;
    const LARGEST: f32 = 0.26;
    let base = world::inside(folder, DEEPEST);
    let count = files.len();
    if count == 1 {
        return vec![base];
    }
    let size = (0.09 + 0.032 * (count as f32).sqrt()).min(LARGEST);
    let radii = [size, size * 0.8, size * 0.9];
    let first = |i: usize| {
        let y = 1.0 - (2.0 * i as f32 + 1.0) / count as f32;
        let ring = (1.0 - y * y).max(0.0).sqrt();
        let (sin, cos) = (i as f32 * GOLDEN).sin_cos();
        let share = 0.68 + 0.32 * (i as f32 * 0.618_034).fract();
        let way = [cos * ring, y, sin * ring];
        [0, 1, 2].map(|k| way[k] * radii[k] * share)
    };
    let mut points: Vec<Spot> = (0..count).map(first).collect();
    let at: HashMap<usize, usize> = files.iter().enumerate().map(|(i, f)| (*f, i)).collect();
    let own = links
        .iter()
        .filter_map(|l| Some((*at.get(&l.from)?, *at.get(&l.to)?, l.count())));
    let room = Room {
        radii,
        gap: if count <= 40 {
            [0.2, 0.13]
        } else {
            [0.1, 0.08]
        },
        hold: &|p| sub(world::inside(add(base, p), 1.0), base),
    };
    relax(&mut points, &pairs(own), &room);
    points.into_iter().map(|p| add(base, p)).collect()
}

/// A file that one file is linked with.
#[derive(Clone, Copy)]
pub struct Neighbor {
    pub file: usize,
    /// Links from the chosen file, and links to it.
    pub uses: u32,
    pub used_by: u32,
}

/// Every file that is linked with one, the strongest first.
pub fn neighbors(file: usize, links: &[Link], shown: impl Fn(usize) -> bool) -> Vec<Neighbor> {
    let mut rows: BTreeMap<usize, Neighbor> = BTreeMap::new();
    for link in links {
        let other = match (link.from == file, link.to == file) {
            (true, false) => link.to,
            (false, true) => link.from,
            _ => continue,
        };
        if !shown(other) {
            continue;
        }
        let row = rows.entry(other).or_insert(Neighbor {
            file: other,
            uses: 0,
            used_by: 0,
        });
        if link.from == file {
            row.uses += link.count();
        } else {
            row.used_by += link.count();
        }
    }
    let mut rows: Vec<Neighbor> = rows.into_values().collect();
    rows.sort_by_key(|n| std::cmp::Reverse(n.uses + n.used_by));
    rows
}

/// The strongest, but of both kinds: a file with eighty users still shows what
/// it needs itself.
pub fn strongest(rows: &[Neighbor], most: usize) -> Vec<Neighbor> {
    let (used_by, uses): (Vec<Neighbor>, Vec<Neighbor>) =
        rows.iter().partition(|n| n.used_by > n.uses);
    let first = uses
        .len()
        .min((most / 2).max(most.saturating_sub(used_by.len())));
    let mut kept = uses[..first].to_vec();
    kept.extend(used_by.iter().take(most - first));
    kept
}

/// Where a chosen file stands.
pub const MIDDLE: Spot = [0.0, 0.13, 0.08];

/// The chosen file in the middle, what uses it at the left, what it uses at the
/// right, and memories about it above.
pub fn around(neighbors: &[Neighbor], memories: usize) -> (Vec<Spot>, Vec<Spot>) {
    let mut spots = vec![MIDDLE; neighbors.len()];
    for side in [-1.0, 1.0] {
        let is_left = side < 0.0;
        let own = |i: &usize| (neighbors[*i].used_by > neighbors[*i].uses) == is_left;
        let rows: Vec<usize> = (0..neighbors.len()).filter(own).collect();
        for (row, spot) in rows.iter().zip(half_circle(rows.len(), side, memories > 0)) {
            spots[*row] = world::inside(add(MIDDLE, spot), 1.0);
        }
    }
    let above = |i: usize| {
        let aside = i as f32 - (memories as f32 - 1.0) / 2.0;
        let up = 0.36 + (i % 2) as f32 * 0.06;
        let at = [aside * 0.22, up, 0.08 - aside.abs() * 0.08];
        world::inside(add(MIDDLE, at), 1.0)
    };
    (spots, (0..memories).map(above).collect())
}

fn half_circle(count: usize, side: f32, is_below: bool) -> Vec<Spot> {
    const RADII: Spot = [0.52, 0.3, 0.44];
    const NEAREST: f32 = 0.17;
    const HIGHEST: f32 = 0.34;
    let first = |i: usize| {
        let share = (i as f32 + 0.5) / count as f32;
        let along = 1.0 - 0.78 * share;
        let ring = (1.0 - along * along).sqrt();
        let turn = i as f32 * GOLDEN + if side > 0.0 { 0.0 } else { 1.047 };
        let depth = 0.66 + 0.34 * share;
        let way = [side * along, turn.sin() * ring, turn.cos() * ring];
        [0, 1, 2].map(|k| way[k] * RADII[k] * depth)
    };
    let mut points: Vec<Spot> = (0..count).map(first).collect();
    let hold = |mut p: Spot| {
        p[0] = (p[0] * side).max(NEAREST) * side;
        if is_below {
            p[1] = p[1].min(HIGHEST);
        }
        p
    };
    let room = Room {
        radii: RADII,
        gap: if count <= 20 {
            [0.24, 0.13]
        } else {
            [0.12, 0.08]
        },
        hold: &hold,
    };
    relax(&mut points, &[], &room);
    points
}
