//! What stands on the map for the chosen layer and filters, and how it looks.

use std::collections::{BTreeSet, HashMap, HashSet};

use cortex_core::api::GraphData;

use super::layout::{self, Code, Link};
use super::raster::{Drawing, Line, Point};
use super::world::{self, Spot, add, scale, sub};
use crate::here::REGIONS;
use crate::look;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layer {
    Memory,
    Code,
    #[default]
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Links {
    Off,
    #[default]
    Chosen,
    All,
}

/// By its place in what was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    Memory(usize),
    Folder(usize),
    File(usize),
}

/// The memory and code of the project with the places of everything.
pub struct Known {
    pub graph: GraphData,
    pub code: Code,
    pub memory_spots: Vec<Spot>,
    pub memory_at: HashMap<String, usize>,
    /// The file that a memory is about, and the other way around.
    pub file_of: Vec<Option<usize>>,
    pub about_file: Vec<Vec<usize>>,
    pub about_folder: Vec<usize>,
    /// Languages with their number of files, the most used first.
    pub langs: Vec<(String, usize)>,
}

impl Known {
    pub fn new(graph: GraphData) -> Self {
        let code = Code::new(&graph.code);
        let file_of: Vec<Option<usize>> = graph
            .nodes
            .iter()
            .map(|node| {
                let path = node.file_path.as_deref()?;
                let path = path.strip_prefix("./").unwrap_or(path);
                code.by_path.get(path).copied()
            })
            .collect();
        let mut about_file = vec![Vec::new(); graph.code.files.len()];
        let mut about_folder = vec![0; code.folders.len()];
        for (memory, file) in file_of.iter().enumerate() {
            if let Some(file) = *file {
                about_file[file].push(memory);
                about_folder[code.folder_of[file]] += 1;
            }
        }
        for list in &mut about_file {
            let weight = |m: &usize| graph.nodes[*m].importance;
            list.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
        }
        let mut langs: HashMap<&str, usize> = HashMap::new();
        for file in &graph.code.files {
            *langs.entry(&file.lang).or_default() += 1;
        }
        let mut langs: Vec<_> = langs
            .into_iter()
            .map(|(lang, count)| (lang.to_string(), count))
            .collect();
        langs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let ids = graph.nodes.iter().enumerate();
        Self {
            memory_spots: graph
                .nodes
                .iter()
                .map(|n| world::of_memory(n.pos))
                .collect(),
            memory_at: ids.map(|(i, n)| (n.id.clone(), i)).collect(),
            code,
            file_of,
            about_file,
            about_folder,
            langs,
            graph,
        }
    }

    pub fn region(&self, memory: usize) -> usize {
        let name = &self.graph.nodes[memory].region;
        REGIONS.iter().position(|(r, _)| r == name).unwrap_or(0)
    }

    pub fn main_lang(&self, folder: usize) -> &str {
        let files = &self.code.folders[folder].files;
        let count = |lang: &str| {
            let same = files.iter();
            same.filter(|f| self.graph.code.files[**f].lang == lang)
                .count()
        };
        let known = self.langs.iter().map(|(lang, _)| lang.as_str());
        // The first of the most used, as the languages are sorted already.
        known.rev().max_by_key(|lang| count(lang)).unwrap_or("")
    }

    /// Whether something with this place is still what it was.
    pub fn find(&self, old: &Self, item: Item) -> Option<Item> {
        match item {
            Item::Memory(at) => {
                let at = self.memory_at.get(&old.graph.nodes[at].id)?;
                Some(Item::Memory(*at))
            }
            Item::File(at) => {
                let at = self.code.by_path.get(&old.graph.code.files[at].path)?;
                Some(Item::File(*at))
            }
            Item::Folder(at) => {
                let key = &old.code.folders[at].key;
                let at = self.code.folders.iter().position(|f| f.key == *key)?;
                Some(Item::Folder(at))
            }
        }
    }
}

/// What the user wants to see.
#[derive(Clone)]
pub struct Wanted {
    pub layer: Layer,
    pub links: Links,
    /// Links that were not made by hand but found by likeness.
    pub semantic: bool,
    pub hidden_regions: [bool; 7],
    pub hidden_langs: BTreeSet<String>,
    /// Part of a path.
    pub path: String,
    pub chosen: Option<Item>,
    /// The folder that is opened in the code layer.
    pub folder: Option<usize>,
    /// Only memories that were there at this time.
    pub until: Option<i64>,
    /// Memories that a search found; the others are dimmed.
    pub found: Option<HashSet<usize>>,
}

impl Default for Wanted {
    fn default() -> Self {
        Self {
            layer: Layer::default(),
            links: Links::default(),
            semantic: true,
            hidden_regions: [false; 7],
            hidden_langs: BTreeSet::new(),
            path: String::new(),
            chosen: None,
            folder: None,
            until: None,
            found: None,
        }
    }
}

impl Wanted {
    pub fn shows_file(&self, known: &Known, file: usize) -> bool {
        let file = &known.graph.code.files[file];
        let part = self.path.trim().to_lowercase();
        !self.hidden_langs.contains(&file.lang) && file.path.to_lowercase().contains(&part)
    }

    pub fn shows_memory(&self, known: &Known, memory: usize) -> bool {
        let made = known.graph.nodes[memory].created_at;
        !self.hidden_regions[known.region(memory)] && self.until.is_none_or(|t| made <= t)
    }

    pub fn is_filtered(&self) -> bool {
        self.hidden_regions.contains(&true)
            || !self.hidden_langs.is_empty()
            || !self.path.trim().is_empty()
            || self.until.is_some()
    }
}

pub struct Node {
    pub item: Item,
    pub spot: Spot,
    pub name: String,
    pub color: [u8; 3],
    pub importance: f32,
    size: f32,
    region: usize,
}

#[derive(Clone)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub color: [u8; 3],
    pub weight: f32,
    pub is_code: bool,
}

#[derive(Default)]
pub struct Scene {
    pub nodes: Vec<Node>,
    pub at: HashMap<Item, usize>,
    /// Always drawn, and those of what one points at.
    pub edges: Vec<Edge>,
    pub more: Vec<Edge>,
    /// Neighbors of the chosen file: drawn, and all.
    pub neighbors: (usize, usize),
    around: Vec<Vec<Spot>>,
}

const MOST_ABOUT: usize = 6;
const MOST_FOLDER_LINKS: usize = 24;

pub fn relation_color(relation: &str) -> [u8; 3] {
    match relation {
        // For and against are green and red otherwise.
        "supports" if look::has_safe_colors() => [0x5e, 0xea, 0xd4],
        "contradicts" | "dead_end_for" if look::has_safe_colors() => [0xff, 0x57, 0x22],
        "supports" => [0x34, 0xd3, 0x99],
        "contradicts" => [0xfb, 0x71, 0x85],
        "derived_from" | "imports" => [0xa7, 0x8b, 0xfa],
        "supersedes" => [0xf5, 0x9e, 0x0b],
        "references" => [0x60, 0xa5, 0xfa],
        "part_of" => [0x81, 0x8c, 0xf8],
        "blocks" => [0xfb, 0x92, 0x3c],
        "fixes" => [0x22, 0xd3, 0xee],
        "dead_end_for" => [0xf4, 0x3f, 0x5e],
        "touches" | "calls" => USES,
        "similar_to" => [0x4f, 0x7c, 0xff],
        _ => [0x93, 0xc5, 0xfd],
    }
}

/// Links away from what is chosen, and to it.
pub const USES: [u8; 3] = [0x38, 0xbd, 0xf8];
pub const USED_BY: [u8; 3] = [0xf4, 0x72, 0xb6];

pub fn lang_color(lang: &str) -> [u8; 3] {
    let lang = lang.to_lowercase();
    if look::has_safe_colors() {
        return match lang.as_str() {
            "rust" => [0xff, 0x33, 0x00],
            "typescript" => [0x00, 0x66, 0xff],
            "tsx" => [0x00, 0xff, 0xff],
            "javascript" => [0xff, 0xff, 0x00],
            "python" => [0xcc, 0xff, 0xcc],
            "go" => [0xff, 0xcc, 0x66],
            "markdown" | "css" => [0xff, 0x66, 0x66],
            "json" => [0x99, 0x66, 0x99],
            _ => [0xcc, 0x99, 0xff],
        };
    }
    match lang.as_str() {
        "rust" => [0xfb, 0x92, 0x3c],
        "typescript" => [0x38, 0xbd, 0xf8],
        "tsx" => [0x22, 0xd3, 0xee],
        "javascript" => [0xfa, 0xcc, 0x15],
        "python" => [0x4a, 0xde, 0x80],
        "go" => [0x2d, 0xd4, 0xbf],
        "markdown" | "css" => [0xf4, 0x72, 0xb6],
        "json" => [0x94, 0xa3, 0xb8],
        _ => [0xa7, 0x8b, 0xfa],
    }
}

fn region_bytes(region: usize) -> [u8; 3] {
    let [_, r, g, b] = look::seen(REGIONS[region].1).to_hex().to_be_bytes();
    [r, g, b]
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl Scene {
    pub fn new(known: &Known, wanted: &Wanted) -> Self {
        let mut scene = Self::default();
        let shown: Vec<bool> = (0..known.graph.code.files.len())
            .map(|f| wanted.shows_file(known, f))
            .collect();
        if wanted.layer != Layer::Code {
            for memory in 0..known.graph.nodes.len() {
                if wanted.shows_memory(known, memory) {
                    scene.memory(known, memory, known.memory_spots[memory]);
                }
            }
            scene.memory_links(known, wanted);
        }
        match (wanted.layer, wanted.chosen, wanted.folder) {
            (Layer::Memory, ..) => {}
            (Layer::Code, Some(Item::File(file)), _) if shown[file] => {
                scene.one_file(known, wanted, file, &shown);
            }
            (Layer::Code, _, Some(folder)) => scene.one_folder(known, wanted, folder, &shown),
            _ => scene.all_folders(known, wanted, &shown),
        }
        scene.longer_names(known);
        scene.around = scene.nodes.iter().map(|n| around(known, n)).collect();
        scene
    }

    fn put(&mut self, node: Node) {
        self.at.insert(node.item, self.nodes.len());
        self.nodes.push(node);
    }

    fn memory(&mut self, known: &Known, memory: usize, spot: Spot) {
        let node = &known.graph.nodes[memory];
        let importance = (node.importance as f32).clamp(0.0, 1.0);
        let region = known.region(memory);
        self.put(Node {
            item: Item::Memory(memory),
            spot,
            name: node.title.clone(),
            color: region_bytes(region),
            importance,
            size: 8.0 + importance * 4.5 + node.degree.min(10) as f32 * 0.15,
            region,
        });
    }

    fn file(&mut self, known: &Known, file: usize, spot: Spot) {
        const PARIETAL: usize = 3;
        let data = &known.graph.code.files[file];
        let symbols = data.symbols.max(0) as f32;
        let degree = data.degree.min(20) as f32;
        let importance = (0.14 + (symbols + 1.0).log10() / 2.6 + degree / 80.0).min(1.0);
        self.put(Node {
            item: Item::File(file),
            spot,
            name: file_name(&data.path).to_string(),
            color: lang_color(&data.lang),
            importance,
            size: 7.0 + importance * 5.0,
            region: PARIETAL,
        });
    }

    /// Two `mod.rs` need their folder to be told apart.
    fn longer_names(&mut self, known: &Known) {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for node in &self.nodes {
            if matches!(node.item, Item::File(_)) {
                *seen.entry(node.name.clone()).or_default() += 1;
            }
        }
        for node in &mut self.nodes {
            let Item::File(file) = node.item else {
                continue;
            };
            if seen[&node.name] > 1 {
                let path = &known.graph.code.files[file].path;
                let from = path.rmatch_indices('/').nth(1).map_or(0, |(at, _)| at + 1);
                node.name = path[from..].to_string();
            }
        }
    }

    fn link(&self, from: Item, to: Item, relation: &str, weight: f64) -> Option<Edge> {
        Some(Edge {
            from: *self.at.get(&from)?,
            to: *self.at.get(&to)?,
            color: relation_color(relation),
            weight: weight.clamp(0.0, 1.0) as f32,
            is_code: matches!(relation, "calls" | "imports"),
        })
    }

    fn code_links(&self, links: &[Link], item: fn(usize) -> Item) -> Vec<Edge> {
        let edge = |l: &Link| self.link(item(l.from), item(l.to), l.relation(), l.weight);
        links.iter().filter_map(edge).collect()
    }

    fn memory_links(&mut self, known: &Known, wanted: &Wanted) {
        let edge = |edge: &cortex_core::api::GraphEdge| {
            let from = Item::Memory(*known.memory_at.get(&edge.source)?);
            let to = Item::Memory(*known.memory_at.get(&edge.target)?);
            self.link(from, to, &edge.relation, edge.weight)
        };
        let links = known.graph.edges.iter();
        let links = links.filter(|e| wanted.semantic || !e.semantic);
        self.edges = links.filter_map(edge).collect();
    }

    fn all_folders(&mut self, known: &Known, wanted: &Wanted, shown: &[bool]) {
        const PARIETAL: usize = 3;
        let code = &known.code;
        let count = |f: &layout::Folder| f.files.iter().filter(|f| shown[**f]).count();
        let counts: Vec<usize> = code.folders.iter().map(count).collect();
        let largest = counts.iter().copied().max().unwrap_or(1) as f32;
        for (at, folder) in code.folders.iter().enumerate() {
            let files = counts[at] as f32;
            if files < 1.0 {
                continue;
            }
            self.put(Node {
                item: Item::Folder(at),
                spot: folder.spot,
                name: folder.key.clone(),
                color: lang_color(known.main_lang(at)),
                importance: (0.48 + (files + 1.0).log10() / 4.0).min(1.0),
                size: 10.0 + 7.0 * (files / largest).sqrt(),
                region: PARIETAL,
            });
        }
        let is_both = wanted.layer == Layer::Both;
        if let (true, Some(Item::File(file))) = (is_both, wanted.chosen)
            && shown[file]
        {
            self.file(known, file, file_spot(known, file));
        }
        if wanted.links == Links::Off {
            return;
        }
        let between = layout::folder_links(&code.links, &code.folder_of, |f| shown[f]);
        let mut links = self.code_links(&between, Item::Folder);
        if wanted.links == Links::All {
            links.sort_by(|a, b| b.weight.total_cmp(&a.weight));
            self.edges
                .extend(links.iter().take(MOST_FOLDER_LINKS).cloned());
        }
        self.more = links;
        if is_both {
            let about = known.file_of.iter().enumerate();
            let about: Vec<Edge> = about
                .filter_map(|(memory, file)| {
                    let folder = Item::Folder(code.folder_of[(*file)?]);
                    self.link(Item::Memory(memory), folder, "touches", 0.8)
                })
                .collect();
            self.more.extend(about);
        }
    }

    fn one_folder(&mut self, known: &Known, wanted: &Wanted, folder: usize, shown: &[bool]) {
        let folder = &known.code.folders[folder];
        let spots = layout::file_spots(&folder.files, &known.code.links, folder.spot);
        for (file, spot) in folder.files.iter().zip(spots) {
            if shown[*file] {
                self.file(known, *file, spot);
            }
        }
        if wanted.links != Links::Off {
            self.more = self.code_links(&known.code.links, Item::File);
        }
        if wanted.links == Links::All {
            self.edges = self.more.clone();
        }
    }

    fn one_file(&mut self, known: &Known, wanted: &Wanted, file: usize, shown: &[bool]) {
        let all = layout::neighbors(file, &known.code.links, |f| shown[f]);
        let drawn = if wanted.links == Links::All {
            all.clone()
        } else {
            layout::strongest(&all, layout::MOST_NEIGHBORS)
        };
        let about = &known.about_file[file];
        let about = &about[..about.len().min(MOST_ABOUT)];
        let (spots, above) = layout::around(&drawn, about.len());
        self.neighbors = (drawn.len(), all.len());
        self.file(known, file, layout::MIDDLE);
        for (neighbor, spot) in drawn.iter().zip(spots) {
            self.file(known, neighbor.file, spot);
        }
        for (memory, spot) in about.iter().zip(above) {
            self.memory(known, *memory, spot);
        }
        if wanted.links == Links::Off {
            return;
        }
        self.more = self.code_links(&known.code.links, Item::File);
        let own = self.at[&Item::File(file)];
        let is_own = |e: &&Edge| wanted.links == Links::All || e.from == own || e.to == own;
        let mut edges: Vec<Edge> = self.more.iter().filter(is_own).cloned().collect();
        let touches = about
            .iter()
            .filter_map(|m| self.link(Item::Memory(*m), Item::File(file), "touches", 0.8));
        edges.extend(touches);
        self.edges = edges;
    }

    /// The strongest links that one can still tell apart.
    fn quiet(&self) -> Vec<&Edge> {
        const FEWEST: usize = 120;
        const MOST: usize = 600;
        let wanted = (self.nodes.len() * 3 / 2).clamp(FEWEST, MOST);
        let mut edges: Vec<&Edge> = self.edges.iter().collect();
        edges.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        edges.truncate(wanted);
        edges
    }

    /// Links of code that are drawn now.
    pub fn drawn_code_links(&self) -> usize {
        self.quiet().iter().filter(|e| e.is_code).count()
    }

    fn linked(&self, edges: &[Edge], item: Item) -> Vec<Edge> {
        const MOST: usize = 28;
        let Some(own) = self.at.get(&item).copied() else {
            return Vec::new();
        };
        let mut edges: Vec<Edge> = edges
            .iter()
            .filter(|e| e.from == own || e.to == own)
            .cloned()
            .collect();
        edges.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        edges.truncate(MOST);
        for edge in edges.iter_mut().filter(|e| e.is_code) {
            edge.color = if edge.from == own { USES } else { USED_BY };
        }
        edges
    }

    /// Everything to draw. `pointed` is what the pointer is on.
    pub fn draw(&self, wanted: &Wanted, pointed: Option<Item>) -> Drawing {
        let mut drawing = Drawing {
            under: outline(self.nodes.len()),
            ..Default::default()
        };
        // Deep memories shine through; code is always seen.
        let has_memories = wanted.layer != Layer::Code;
        let behind = if has_memories { 0.38 } else { 1.0 };
        let mut line = |edge: &Edge, alpha: f32, width: f32| {
            drawing.lines.push(Line {
                from: self.nodes[edge.from].spot,
                to: self.nodes[edge.to].spot,
                color: edge.color,
                alpha: alpha * (0.5 + 0.5 * edge.weight),
                width,
                behind,
            });
        };
        let chosen = wanted.chosen.map(|item| self.linked(&self.edges, item));
        let chosen = chosen.unwrap_or_default();
        let lens = pointed.filter(|p| Some(*p) != wanted.chosen);
        let lens = lens.map(|item| self.linked(&self.more, item));
        let lens = lens.unwrap_or_default();
        let is_quieter = !chosen.is_empty() || !lens.is_empty();
        for edge in self.quiet() {
            line(edge, if is_quieter { 0.16 } else { 0.55 }, 1.2);
        }
        for edge in chosen.iter().chain(&lens) {
            line(edge, 0.95, 1.7);
        }
        let near: HashSet<usize> = lens.iter().flat_map(|e| [e.from, e.to]).collect();
        let is_folder = matches!(pointed, Some(Item::Folder(_) | Item::File(_)));
        let lights = Lights {
            chosen: wanted.chosen,
            pointed,
            halo: if self.nodes.len() > 300 { 2.0 } else { 3.0 },
            near: (is_folder && !near.is_empty()).then_some(near),
            found: wanted.found.as_ref(),
        };
        for (at, node) in self.nodes.iter().enumerate() {
            lights.node(&mut drawing.over, at, node, &self.around[at], behind);
        }
        drawing
    }

    /// What is under a place of the picture, given in points.
    pub fn hit(&self, place: impl Fn(Spot) -> Option<[f32; 3]>, at: [f32; 2]) -> Option<Item> {
        const AROUND: f32 = 7.0;
        let nodes = self.nodes.iter().filter_map(|node| {
            let [x, y, far] = place(node.spot)?;
            let from = (x - at[0]).hypot(y - at[1]);
            let reach = node.size * 4.2 / far / 2.0 + AROUND;
            (from < reach).then_some((from / reach + far * 0.05, node.item))
        });
        nodes
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, item)| item)
    }
}

/// Where a file stands in the cloud of its folder.
fn file_spot(known: &Known, file: usize) -> Spot {
    let folder = &known.code.folders[known.code.folder_of[file]];
    let spots = layout::file_spots(&folder.files, &known.code.links, folder.spot);
    let at = folder.files.iter().position(|f| *f == file);
    at.map_or(folder.spot, |at| spots[at])
}

fn dimmed(color: [u8; 3], by: f32) -> [u8; 3] {
    color.map(|c| (f32::from(c) * by).min(255.0) as u8)
}

fn lighter(color: [u8; 3], by: f32) -> [u8; 3] {
    color.map(|c| (f32::from(c) + (255.0 - f32::from(c)) * by) as u8)
}

/// The dim form of a brain behind the data.
fn outline(items: usize) -> Vec<Point> {
    const MANY: usize = 80;
    let alpha = if items >= MANY { 0.30 } else { 0.42 };
    let colors: Vec<[u8; 3]> = (0..7).map(|r| dimmed(region_bytes(r), 0.72)).collect();
    let atlas = world::atlas();
    let points = atlas.spots.iter().zip(&atlas.regions);
    points
        .map(|(spot, region)| Point {
            spot: *spot,
            size: 3.4,
            color: colors[usize::from(*region)],
            alpha,
            behind: 0.0,
        })
        .collect()
}

struct Lights<'a> {
    /// Large ones take the most time, and many of them are only a fog.
    halo: f32,
    chosen: Option<Item>,
    pointed: Option<Item>,
    near: Option<HashSet<usize>>,
    found: Option<&'a HashSet<usize>>,
}

impl Lights<'_> {
    fn is_lit(&self, at: usize, item: Item) -> bool {
        if self.chosen == Some(item) {
            return true;
        }
        if let Some(near) = &self.near {
            return near.contains(&at);
        }
        match (self.found, item) {
            (Some(found), Item::Memory(memory)) => found.contains(&memory),
            _ => true,
        }
    }

    fn node(&self, points: &mut Vec<Point>, at: usize, node: &Node, around: &[Spot], behind: f32) {
        let is_lit = self.is_lit(at, node.item);
        let is_chosen = self.chosen == Some(node.item);
        let is_pointed = self.pointed == Some(node.item);
        let light = if is_lit { 1.0 } else { 0.4 };
        let behind = if is_chosen { 1.0 } else { behind };
        let mut size = node.size * if is_lit { 1.0 } else { 0.66 };
        if is_chosen {
            size *= 1.45;
        } else if is_pointed {
            size *= 1.2;
        }
        let point = |spot: Spot, size: f32, color: [u8; 3], alpha: f32| Point {
            spot,
            size,
            color,
            alpha: alpha * if is_lit { 1.0 } else { 0.35 },
            behind,
        };
        let glow = if is_chosen { 0.35 } else { 0.13 };
        points.push(point(node.spot, size * self.halo, node.color, glow));
        let small = dimmed(node.color, 0.8 * light);
        for (i, spot) in around.iter().enumerate() {
            let size = 2.6 + (i % 4) as f32 * 0.35;
            points.push(point(*spot, size, small, 0.6));
        }
        let color = dimmed(node.color, light * (0.88 + 0.24 * node.importance));
        let color = lighter(color, if is_chosen { 0.45 } else { 0.0 });
        let alpha = if is_chosen || is_pointed {
            1.0
        } else {
            0.72 + 0.28 * node.importance
        };
        points.push(point(node.spot, size, color, alpha));
        if is_lit {
            points.push(point(node.spot, size * 0.4, lighter(color, 0.7), 0.8));
        }
    }
}

/// The same "random" numbers for the same item.
struct Chance(u32);

impl Chance {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        (f64::from(t ^ (t >> 14)) / 4_294_967_296.0) as f32
    }
}

/// Small points around an item that let it look like a cell with its
/// branches. They are not data, and the page says so.
fn around(known: &Known, node: &Node) -> Vec<Spot> {
    const FEWEST: usize = 9;
    let id = match node.item {
        Item::Memory(at) => known.graph.nodes[at].id.clone(),
        Item::File(at) => known.graph.code.files[at].id.clone(),
        Item::Folder(at) => format!("module:{}", known.code.folders[at].key),
    };
    let seed = world::hash(&format!("brain-v2-sat|{id}"));
    let mut chance = Chance(seed);
    let count = FEWEST + (chance.next() * 4.0) as usize;
    let atlas = world::atlas();
    let (start, points) = atlas.parts[node.region];
    let (near, spread) = match node.item {
        Item::Folder(_) => (0.052, 0.055),
        _ => (0.03, 0.028),
    };
    let from = sub(node.spot, world::CENTER);
    let out = [0, 1, 2].map(|k| from[k] / (world::RADII[k] * world::RADII[k]));
    let out = scale(out, 1.0 / world::length(out).max(1e-6));
    (1..=count)
        .map(|i| {
            let pick = (seed ^ i as u32).wrapping_mul(2_654_435_761) as usize % points.max(1);
            let mut way = atlas.spots[start + pick];
            if way[0] * node.spot[0] < 0.0 {
                way[0] = -way[0];
            }
            way = scale(way, 1.0 / world::length(way).max(1e-6));
            // Along the surface, never out of it.
            let outward = way[0] * out[0] + way[1] * out[1] + way[2] * out[2];
            if outward > 0.0 {
                way = sub(way, scale(out, outward));
                let left = world::length(way);
                way = if left < 1e-3 {
                    scale(out, -1.0)
                } else {
                    scale(way, 1.0 / left)
                };
            }
            let far = near + chance.next() * spread + node.importance * 0.012;
            world::beside(add(node.spot, scale(way, far)))
        })
        .collect()
}
