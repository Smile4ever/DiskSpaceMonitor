//! Draws where the room goes: a map of rectangles, a sunburst or a flame graph, with every file in the
//! colour of its extension. The shading is that of "Cushion Treemaps" by Van Wijk and Van de Wetering,
//! as WinDirStat made it known.
use crate::scan::{extension, Folder, Item, Sum};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Colour = [u8; 3];
/// For the extensions that take the most room, in this order. Equally bright, as far as they can be.
const COLOURS: [Colour; 14] = [
    [90, 110, 255],
    [255, 70, 70],
    [40, 200, 60],
    [225, 200, 30],
    [30, 200, 210],
    [235, 80, 225],
    [255, 145, 40],
    [140, 200, 40],
    [160, 100, 255],
    [40, 165, 255],
    [255, 90, 150],
    [30, 190, 140],
    [190, 145, 90],
    [130, 140, 190],
];
/// Everything after those.
const REST: Colour = [150, 150, 150];
const FREE: Colour = [95, 95, 95];
const UNKNOWN: Colour = [120, 110, 70];

/// The colour of each extension that has one of its own.
pub type Colours = HashMap<String, Colour>;

/// Extensions by size, the largest first.
pub fn ranking(types: &HashMap<String, Sum>) -> Vec<(&String, &Sum)> {
    let mut list: Vec<_> = types.iter().collect();
    list.sort_by(|a, b| (b.1.size, b.1.logical, a.0).cmp(&(a.1.size, a.1.logical, b.0)));
    list
}

pub fn colours(types: &HashMap<String, Sum>) -> Colours {
    ranking(types).into_iter().map(|(e, _)| e.clone()).zip(COLOURS).collect()
}

pub fn hex(colours: &Colours, extension: &str, tone: Tone, own: Option<&Own>) -> String {
    let [r, g, b] = dye(colours.get(extension).copied().unwrap_or(REST), tone, own);
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    /// Rectangles that are as square as possible.
    Squares,
    /// Rectangles in rows, in order of size.
    Rows,
    Sunburst,
    Flame,
    /// A line through everything, that fills the surface. What is close on the line is close on the map.
    Hilbert,
    /// The same, but the end of the line is next to its start.
    Moore,
}

impl View {
    fn line(self) -> bool {
        matches!(self, Self::Hilbert | Self::Moore)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Classic,
    Calm,
    Pastel,
    Contrast,
}

impl Tone {
    fn on(self, colour: Colour) -> Colour {
        match self {
            Self::Classic => colour,
            Self::Calm => mix(colour, [125, 130, 140], 0.5),
            Self::Pastel => mix(colour, [255; 3], 0.45),
            Self::Contrast => {
                let mean = colour.iter().map(|c| f32::from(*c)).sum::<f32>() / 3.0;
                colour.map(|c| (mean + (f32::from(c) - mean) * 1.6).clamp(0.0, 255.0) as u8)
            }
        }
    }
    /// How round the cushions are.
    fn height(self) -> f32 {
        HEIGHT
            * match self {
                Self::Classic => 1.0,
                Self::Calm | Self::Pastel => 0.7,
                Self::Contrast => 1.5,
            }
    }
}

/// How the map looks when the user chose for themself, on top of the usual colours.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Own {
    /// 1 is as usual, just like for the height.
    pub brightness: f32,
    pub height: f32,
    /// How much flatter each deeper folder is.
    pub flatter: f32,
    /// Where the light comes from: -1 is the left or the top.
    pub x: f32,
    pub y: f32,
    /// The lines between files, if there are any.
    pub grid: Option<Colour>,
    /// For the extensions that take the most room, and then the one for all others.
    pub colours: Vec<Colour>,
}

/// The colour that an extension has with these wishes.
fn dye(colour: Colour, tone: Tone, own: Option<&Own>) -> Colour {
    let Some(own) = own else { return tone.on(colour) };
    let place = COLOURS.iter().position(|c| *c == colour).unwrap_or(COLOURS.len());
    shine(own.colours.get(place).copied().unwrap_or(colour), own.brightness.clamp(0.1, 3.0))
}

#[derive(Clone, Debug, Deserialize)]
pub struct Options {
    pub view: View,
    /// In pixels of the screen.
    pub width: u32,
    pub height: u32,
    /// How many of those are one pixel of the window.
    pub scale: f32,
    pub logical: bool,
    pub cushions: bool,
    /// Whether folders have a frame with their name.
    pub frames: bool,
    pub free: bool,
    pub unknown: bool,
    #[serde(default)]
    pub tone: Tone,
    #[serde(default)]
    pub own: Option<Own>,
    /// Files with this extension stand out.
    pub highlight: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Debug)]
struct Node {
    /// Where the things inside this one end; they come right after it.
    end: u32,
    above: u32,
    depth: u32,
    name: Box<str>,
    /// For the views that are no rectangles: x and w are parts of the whole, y is the depth.
    area: Area,
    folder: bool,
    /// Free or unknown space: nothing to open.
    extra: bool,
    sum: Sum,
}

/// A place on the map.
#[derive(Debug, Serialize)]
pub struct Spot {
    /// From the folder that is shown.
    pub path: Vec<String>,
    pub item: Item,
    /// "free" or "unknown" when it is neither a file nor a folder.
    pub extra: bool,
    pub area: Area,
    /// The edge of something on the line, in pixels of the window.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub outline: String,
}

#[derive(Debug, Serialize)]
pub struct Label {
    text: String,
    area: Area,
    colour: String,
}

pub struct Map {
    pub view: View,
    nodes: Vec<Node>,
    pub labels: Vec<Label>,
    width: f32,
    height: f32,
    /// How deep the sunburst and the flame graph go.
    pub levels: u32,
    scale: f32,
}

enum Thing<'a> {
    Folder(&'a Folder),
    File(&'a str, Sum),
    Extra(&'static str, u64),
}

/// What gives a cushion its shape: x², y², x and y.
type Surface = [f32; 4];

fn ridge(s: &mut Surface, a: Area, height: f32) {
    let (w, h) = (4.0 * height / a.w, 4.0 * height / a.h);
    s[0] -= w;
    s[1] -= h;
    s[2] += w * (2.0 * a.x + a.w);
    s[3] += h * (2.0 * a.y + a.h);
}

/// Light on a colour. What a channel cannot take goes to the others.
fn shine(colour: Colour, light: f32) -> Colour {
    let mut c = colour.map(|c| f32::from(c) * light);
    for _ in 0..2 {
        let over: f32 = c.iter().map(|c| (c - 255.0).max(0.0)).sum();
        if over <= 0.0 {
            break;
        }
        let room = c.iter().filter(|c| **c < 255.0).count().max(1) as f32;
        c = c.map(|c| if c >= 255.0 { 255.0 } else { c + over / room });
    }
    c.map(|c| c.clamp(0.0, 255.0) as u8)
}

fn mix(a: Colour, b: Colour, part: f32) -> Colour {
    std::array::from_fn(|i| (f32::from(a[i]) * (1.0 - part) + f32::from(b[i]) * part) as u8)
}

struct Work<'a> {
    options: &'a Options,
    colours: &'a Colours,
    nodes: Vec<Node>,
    labels: Vec<Label>,
    /// The leaves: where, colour and surface.
    leaves: Vec<(Area, Colour, Surface, bool)>,
    /// Of every node, for the sunburst and the flame graph.
    fills: Vec<Colour>,
}

const HEIGHT: f32 = 0.38;
const FLATTER: f32 = 0.78;

impl<'a> Work<'a> {
    fn colour(&self, name: &str) -> Colour {
        let colour = self.colours.get(&*extension(name)).copied().unwrap_or(REST);
        dye(colour, self.options.tone, self.options.own.as_ref())
    }

    /// The colour of the largest file, for something too small to divide.
    fn main(&self, folder: &Folder) -> Colour {
        let measure = |s: Sum| s.measure(self.options.logical);
        let file = folder.files().max_by_key(|f| measure(f.1));
        let below = folder.folders.iter().max_by_key(|f| measure(f.sum()));
        match (file, below) {
            (Some((name, f)), Some(b)) if measure(f) >= measure(b.sum()) => self.colour(name),
            (_, Some(b)) => self.main(b),
            (Some((name, _)), None) => self.colour(name),
            (None, None) => REST,
        }
    }

    /// What is in a folder, with its size, the largest first.
    fn things(&self, folder: &'a Folder, extra: &[(&'static str, u64)]) -> Vec<(u64, Thing<'a>)> {
        let logical = self.options.logical;
        let mut things: Vec<(u64, Thing)> = folder.folders.iter().map(|f| (f.sum().measure(logical), Thing::Folder(f))).collect();
        things.extend(folder.files().map(|(name, sum)| (sum.measure(logical), Thing::File(name, sum))));
        things.extend(extra.iter().map(|(name, size)| (*size, Thing::Extra(name, *size))));
        things.retain(|t| t.0 > 0);
        things.sort_by_key(|t| std::cmp::Reverse(t.0));
        things
    }

    /// Adds a node; what is inside must follow, and then its `end` is set.
    fn node(&mut self, thing: &Thing, above: u32, depth: u32, area: Area) -> (u32, Colour) {
        let (name, folder, extra, sum, colour): (&str, _, _, _, _) = match thing {
            Thing::Folder(f) => (&f.name, true, false, f.sum(), REST),
            Thing::File(name, sum) => (name, false, false, *sum, self.colour(name)),
            Thing::Extra(name, size) => {
                let sum = Sum { size: *size, logical: *size, ..Sum::default() };
                (name, false, true, sum, if *name == "free" { FREE } else { UNKNOWN })
            }
        };
        let at = self.nodes.len() as u32;
        self.nodes.push(Node { end: at + 1, above, depth, name: name.into(), area, folder, extra, sum });
        (at, colour)
    }

    fn highlighted(&self, thing: &Thing) -> bool {
        matches!((thing, &self.options.highlight), (Thing::File(name, _), Some(e)) if *extension(name) == **e)
    }

    /// Divides the area of a folder over what is in it.
    fn divide(
        &mut self,
        folder: &'a Folder,
        extra: &[(&'static str, u64)],
        above: u32,
        depth: u32,
        area: Area,
        surface: Surface,
    ) {
        let things = self.things(folder, extra);
        let sizes: Vec<u64> = things.iter().map(|t| t.0).collect();
        let areas = if self.options.view == View::Rows { rows(&sizes, area) } else { squares(&sizes, area) };
        let scale = self.options.scale;
        // What is too small to draw shows as the folder itself.
        if areas.last().is_some_and(|a| a.w * a.h < 0.5) {
            self.leaves.push((area, self.main(folder), surface, false));
        }
        for ((_, thing), area) in things.iter().zip(areas) {
            if area.w * area.h < 0.05 {
                continue;
            }
            let (at, colour) = self.node(thing, above, depth, area);
            let mut surface = surface;
            if self.options.cushions {
                let (height, flatter) = match &self.options.own {
                    Some(own) => (HEIGHT * own.height.clamp(0.0, 4.0), own.flatter.clamp(0.1, 1.0)),
                    None => (self.options.tone.height(), FLATTER),
                };
                ridge(&mut surface, area, height * flatter.powi(depth as i32));
            }
            match thing {
                Thing::Folder(f) if area.w >= 1.5 && area.h >= 1.5 => {
                    let mut inner = area;
                    let bar = 16.0 * scale;
                    if self.options.frames && area.w > 60.0 * scale && area.h > 40.0 * scale {
                        let edge = 2.0 * scale;
                        let bar_area = Area { h: bar, ..area };
                        self.labels.push(Label { text: f.name.to_string(), area: bar_area, colour: "frame".into() });
                        self.leaves.push((area, [60, 64, 72], [0.0; 4], false));
                        inner = Area { x: area.x + edge, y: area.y + bar, w: area.w - 2.0 * edge, h: area.h - bar - edge };
                    }
                    self.divide(f, &[], at, depth + 1, inner, surface);
                }
                Thing::Folder(f) => {
                    let colour = self.main(f);
                    self.leaves.push((area, colour, surface, false));
                }
                _ => self.leaves.push((area, colour, surface, self.highlighted(thing))),
            }
            self.nodes[at as usize].end = self.nodes.len() as u32;
        }
    }

    /// For the line: every file has a part of it. Adds where each part starts, and which node that is.
    fn follow(
        &mut self,
        folder: &'a Folder,
        extra: &[(&'static str, u64)],
        above: u32,
        depth: u32,
        (from, to): (f64, f64),
        parts: &mut Vec<(f64, u32)>,
    ) {
        let things = self.things(folder, extra);
        let whole: u64 = things.iter().map(|t| t.0).sum();
        let pixels = f64::from(self.options.width) * f64::from(self.options.height);
        let mut at = from;
        for (size, thing) in &things {
            let long = (to - from) * (*size as f64 / whole as f64);
            if long * pixels < 1.0 {
                break;
            }
            let area = Area { x: at as f32, y: depth as f32, w: long as f32, h: 1.0 };
            let (node, mut colour) = self.node(thing, above, depth, area);
            if let Thing::Folder(f) = thing {
                colour = self.main(f);
            }
            if self.options.highlight.is_some() && !self.highlighted(thing) {
                colour = mix(colour, [40, 40, 40], 0.6);
            }
            self.fills.push(colour);
            match thing {
                Thing::Folder(f) => self.follow(f, &[], node, depth + 1, (at, at + long), parts),
                _ => parts.push((at, node)),
            }
            self.nodes[node as usize].end = self.nodes.len() as u32;
            at += long;
        }
        // What is too small shows as the folder.
        if (to - at) * pixels >= 1.0 {
            parts.push((at, above));
        }
    }

    /// For the sunburst and the flame graph: next to each other, with what is inside one level further.
    fn stack(&mut self, folder: &'a Folder, extra: &[(&'static str, u64)], above: u32, depth: u32, area: Area, levels: u32) {
        let things = self.things(folder, extra);
        let whole: u64 = things.iter().map(|t| t.0).sum();
        // How wide one part of the whole is at this depth, in pixels.
        let (w, h) = (self.options.width as f32, self.options.height as f32);
        let pixels = if self.options.view == View::Flame {
            w
        } else {
            std::f32::consts::TAU * w.min(h) / 2.0 * (depth as f32 + 1.0) / (levels as f32 + 1.0)
        };
        let mut x = area.x;
        for (size, thing) in &things {
            let w = area.w * (*size as f64 / whole as f64) as f32;
            if w * pixels < 1.0 {
                break;
            }
            let area = Area { x, y: depth as f32, w, h: 1.0 };
            x += w;
            let (at, mut colour) = self.node(thing, above, depth, area);
            if let Thing::Folder(f) = thing {
                colour = mix(self.main(f), [120, 124, 132], 0.55);
            }
            if self.options.highlight.is_some() {
                colour = if self.highlighted(thing) { [255, 255, 255] } else { mix(colour, [40, 40, 40], 0.5) };
            }
            self.fills.push(colour);
            if let Thing::Folder(f) = thing {
                if depth + 1 < levels {
                    self.stack(f, &[], at, depth + 1, area, levels);
                }
            }
            self.nodes[at as usize].end = self.nodes.len() as u32;
        }
    }
}

/// The largest first, in rows that keep the areas as square as possible.
fn squares(sizes: &[u64], area: Area) -> Vec<Area> {
    let mut found = Vec::with_capacity(sizes.len());
    let mut left: f64 = sizes.iter().map(|s| *s as f64).sum();
    let (mut x, mut y, mut w, mut h) = (area.x as f64, area.y as f64, area.w as f64, area.h as f64);
    let mut from = 0;
    while from < sizes.len() {
        if w <= 0.0 || h <= 0.0 || left <= 0.0 {
            found.resize(sizes.len(), Area::default());
            break;
        }
        let short = w.min(h);
        let scale = w * h / left;
        let (mut sum, mut worst, mut to) = (0.0, f64::INFINITY, from);
        while to < sizes.len() {
            let more = sum + sizes[to] as f64;
            let thick = more * scale / short;
            let long = |size: u64| size as f64 * scale / thick;
            let ratio = (thick / long(sizes[to])).max(long(sizes[from]) / thick);
            if ratio > worst {
                break;
            }
            (sum, worst) = (more, ratio);
            to += 1;
        }
        let thick = sum * scale / short;
        let mut at = 0.0;
        for size in &sizes[from..to] {
            let long = *size as f64 / sum * short;
            let (x, y, w, h) = if w >= h { (x, y + at, thick, long) } else { (x + at, y, long, thick) };
            found.push(Area { x: x as f32, y: y as f32, w: w as f32, h: h as f32 });
            at += long;
        }
        if w >= h {
            (x, w) = (x + thick, w - thick);
        } else {
            (y, h) = (y + thick, h - thick);
        }
        left -= sum;
        from = to;
    }
    found
}

/// The largest first, in rows along the longest side; a row ends when its last area would get too narrow.
fn rows(sizes: &[u64], area: Area) -> Vec<Area> {
    const NARROWEST: f64 = 0.4;
    let wide = area.w >= area.h;
    let (long, short) = if wide { (area.w as f64, area.h as f64) } else { (area.h as f64, area.w as f64) };
    let whole: f64 = sizes.iter().map(|s| *s as f64).sum();
    let mut found = Vec::with_capacity(sizes.len());
    let (mut from, mut at) = (0, 0.0);
    while from < sizes.len() && whole > 0.0 {
        let (mut sum, mut to) = (0.0, from);
        while to < sizes.len() {
            let more = sum + sizes[to] as f64;
            let thick = more / whole * short;
            let last = sizes[to] as f64 / more * long;
            if to > from && last < NARROWEST * thick {
                break;
            }
            (sum, to) = (more, to + 1);
        }
        let thick = sum / whole * short;
        let mut along = 0.0;
        for size in &sizes[from..to] {
            let part = *size as f64 / sum * long;
            let (x, y, w, h) = if wide { (along, at, part, thick) } else { (at, along, thick, part) };
            found.push(Area { x: area.x + x as f32, y: area.y + y as f32, w: w as f32, h: h as f32 });
            along += part;
        }
        at += thick;
        from = to;
    }
    found.resize(sizes.len(), Area::default());
    found
}

/// How far along the line of Hilbert a cell is, in a square of `side` cells, a power of two.
fn hilbert(side: u32, mut x: u32, mut y: u32) -> u64 {
    let (mut far, mut half) = (0, side / 2);
    while half > 0 {
        let (right, down) = (u32::from(x & half > 0), u32::from(y & half > 0));
        far += u64::from(half) * u64::from(half) * u64::from((3 * right) ^ down);
        if down == 0 {
            if right == 1 {
                (x, y) = (side - 1 - x, side - 1 - y);
            }
            (x, y) = (y, x);
        }
        half /= 2;
    }
    far
}

/// Four of those, so that the line comes back to where it starts.
fn moore(side: u32, x: u32, y: u32) -> u64 {
    if side < 2 {
        return 0;
    }
    let half = side / 2;
    let part = u64::from(half) * u64::from(half);
    let (px, py) = (x % half, y % half);
    // Up on the left side, and down on the right.
    let (turn, a, b) = match (x < half, y < half) {
        (true, true) => (0, py, half - 1 - px),
        (true, false) => (1, py, half - 1 - px),
        (false, false) => (2, half - 1 - py, px),
        (false, true) => (3, half - 1 - py, px),
    };
    turn * part + hilbert(half, a, b)
}

/// Works out the map and draws it: four bytes for each pixel.
pub fn draw(folder: &Folder, extra: &[(&'static str, u64)], colours: &Colours, options: &Options) -> (Map, Vec<u8>) {
    let (w, h) = (options.width.clamp(1, 8000), options.height.clamp(1, 8000));
    let area = Area { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    let mut work =
        Work { options, colours, nodes: Vec::new(), labels: Vec::new(), leaves: Vec::new(), fills: vec![[70, 74, 82]] };
    let flat = matches!(options.view, View::Squares | View::Rows);
    let levels = if options.view == View::Flame { (h as f32 / (22.0 * options.scale)).max(1.0) as u32 } else { 9 };
    let root = if flat { area } else { Area { x: 0.0, y: 0.0, w: 1.0, h: 1.0 } };
    let top =
        Node { end: 1, above: 0, depth: 0, name: folder.name.clone(), area: root, folder: true, extra: false, sum: folder.sum() };
    work.nodes.push(top);
    let mut pixels = vec![0; (w * h * 4) as usize];
    let mut parts = Vec::new();
    if flat {
        work.divide(folder, extra, 0, 1, area, [0.0; 4]);
        paint(&work.leaves, options, w as usize, &mut pixels);
    } else if options.view.line() {
        work.follow(folder, extra, 0, 1, (0.0, 1.0), &mut parts);
    } else {
        work.stack(folder, extra, 0, 1, root, levels);
    }
    work.nodes[0].end = work.nodes.len() as u32;
    let (width, height) = (w as f32, h as f32);
    let mut map = Map { view: options.view, nodes: work.nodes, labels: work.labels, width, height, levels, scale: options.scale };
    if options.view.line() {
        map.draw_line(&parts, &work.fills, options, &mut pixels);
    } else if !flat {
        map.paint(&work.fills, options.scale, &mut pixels);
        if options.view == View::Flame {
            map.name(&work.fills, options.scale);
        }
    }
    (map, pixels)
}

fn paint(leaves: &[(Area, Colour, Surface, bool)], options: &Options, width: usize, pixels: &mut [u8]) {
    const AMBIENT: f32 = 0.18;
    let own = options.own.as_ref();
    let grid = own.and_then(|o| o.grid);
    let light = {
        // From the top left.
        let (x, y) = own.map_or((-1.0, -1.0), |o| (o.x.clamp(-10.0, 10.0), o.y.clamp(-10.0, 10.0)));
        let z = 10.0_f32;
        let long = (x * x + y * y + z * z).sqrt();
        (x / long, y / long, z / long)
    };
    let height = pixels.len() / 4 / width;
    let threads = rayon::current_num_threads().max(1);
    let band = height.div_ceil(threads).max(1);
    pixels.par_chunks_mut(band * width * 4).enumerate().for_each(|(i, pixels)| {
        let (first, last) = (i * band, i * band + pixels.len() / 4 / width);
        for (a, colour, s, marked) in leaves {
            let (x0, x1) = (a.x.round() as usize, ((a.x + a.w).round() as usize).min(width));
            let (y0, y1) = (a.y.round() as usize, (a.y + a.h).round() as usize);
            for y in y0.max(first)..y1.min(last) {
                for x in x0..x1 {
                    let edge = options.scale.round().max(1.0) as usize;
                    let small = x1 - x0 < 4 * edge || y1 - y0 < 4 * edge;
                    let border = x < x0 + edge || y < y0 + edge || x + edge >= x1 || y + edge >= y1;
                    let c = if *marked && small {
                        mix(*colour, [255; 3], 0.6)
                    } else if *marked && border {
                        [255; 3]
                    } else if grid.is_some() && (x + 1 == x1 || y + 1 == y1) && x1 - x0 > 2 && y1 - y0 > 2 {
                        grid.unwrap_or_default()
                    } else if options.cushions {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let (nx, ny) = (-(2.0 * s[0] * px + s[2]), -(2.0 * s[1] * py + s[3]));
                        let cos = (nx * light.0 + ny * light.1 + light.2) / (nx * nx + ny * ny + 1.0).sqrt();
                        shine(*colour, 1.3 * (AMBIENT + (1.0 - AMBIENT) * cos.max(0.0)))
                    } else if (x + 1 == x1 || y + 1 == y1) && x1 - x0 > 2 && y1 - y0 > 2 {
                        mix(*colour, [0; 3], 0.45)
                    } else {
                        *colour
                    };
                    let at = ((y - first) * width + x) * 4;
                    pixels[at..at + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
    });
}

impl Map {
    fn far(&self, side: u32, x: u32, y: u32) -> f64 {
        let far = if self.view == View::Moore { moore(side, x, y) } else { hilbert(side, x, y) };
        (far as f64 + 0.5) / (f64::from(side) * f64::from(side))
    }

    /// How many cells the line goes through in each direction: at least one for every pixel.
    fn side(&self) -> u32 {
        (self.width.max(self.height) as u32).next_power_of_two()
    }

    /// Which part of the line a pixel is on.
    fn on_line(&self, x: u32, y: u32) -> f64 {
        let side = self.side();
        let cell =
            |at: u32, long: f32| ((u64::from(at) * 2 + 1) * u64::from(side) / (2 * long as u64)).min(u64::from(side) - 1) as u32;
        self.far(side, cell(x, self.width), cell(y, self.height))
    }

    fn draw_line(&self, parts: &[(f64, u32)], fills: &[Colour], options: &Options, pixels: &mut [u8]) {
        if parts.is_empty() {
            return;
        }
        let (width, height) = (self.width as usize, self.height as usize);
        let mut which = vec![0u32; width * height];
        which.par_chunks_mut(width).enumerate().for_each(|(y, line)| {
            for (x, w) in line.iter_mut().enumerate() {
                let at = self.on_line(x as u32, y as u32);
                *w = parts.partition_point(|p| p.0 <= at).saturating_sub(1) as u32;
            }
        });
        let all = width as f64 * height as f64;
        // Of something small an edge would leave nothing.
        let large: Vec<bool> = (0..parts.len())
            .map(|i| (parts.get(i + 1).map_or(1.0, |p| p.0) - parts[i].0) * all > 60.0 * f64::from(options.scale * options.scale))
            .collect();
        let edge = options.scale.round().max(1.0) as usize;
        pixels.par_chunks_mut(width * 4).enumerate().for_each(|(y, line)| {
            for (x, pixel) in line.chunks_mut(4).enumerate() {
                let own = which[y * width + x];
                let fill = fills[parts[own as usize].1 as usize];
                let other = |x: Option<usize>, y: Option<usize>| match (x, y) {
                    (Some(x), Some(y)) if x < width && y < height => which[y * width + x] != own,
                    _ => false,
                };
                // Light from the top left, as on the other maps.
                let lit = other(x.checked_sub(edge), Some(y)) || other(Some(x), y.checked_sub(edge));
                let dark = other(Some(x + edge), Some(y)) || other(Some(x), Some(y + edge));
                let c = match (large[own as usize], dark, lit) {
                    (true, true, _) => mix(fill, [0; 3], 0.5),
                    (true, _, true) if options.cushions => mix(fill, [255; 3], 0.35),
                    _ => fill,
                };
                pixel.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        });
    }

    /// The edge around a part of the line, as a path. Coarse where that does not show.
    fn edge(&self, area: Area) -> String {
        use std::fmt::Write;
        let (from, to) = (f64::from(area.x), f64::from(area.x + area.w));
        // At least some two hundred cells for the part itself.
        let side = ((200.0 / (to - from).max(1e-9)).sqrt() as u32).next_power_of_two().clamp(16, 512).min(self.side());
        let inside: Vec<bool> =
            (0..side * side).into_par_iter().map(|i| (from..to).contains(&self.far(side, i % side, i / side))).collect();
        let has = |x: i64, y: i64| {
            let within = 0..i64::from(side);
            within.contains(&x) && within.contains(&y) && inside[(y * i64::from(side) + x) as usize]
        };
        let (w, h) = (self.width / self.scale / side as f32, self.height / self.scale / side as f32);
        let mut path = String::new();
        for i in (0..inside.len()).filter(|i| inside[*i]) {
            let (x, y) = (i as i64 % i64::from(side), i as i64 / i64::from(side));
            let (left, top) = (x as f32 * w, y as f32 * h);
            for (outside, start, step) in [
                (!has(x, y - 1), (left, top), (w, 0.0)),
                (!has(x, y + 1), (left, top + h), (w, 0.0)),
                (!has(x - 1, y), (left, top), (0.0, h)),
                (!has(x + 1, y), (left + w, top), (0.0, h)),
            ] {
                if outside {
                    let _ = write!(path, "M{:.1} {:.1}l{:.1} {:.1}", start.0, start.1, step.0, step.1);
                }
            }
        }
        path
    }

    /// Where a pixel is in the sunburst or the flame graph, and how many pixels the whole is wide there.
    fn unroll(&self, x: f32, y: f32) -> (f32, f32, f32) {
        if self.view == View::Flame {
            return (x / self.width, y / self.height * self.levels as f32, self.width);
        }
        let (dx, dy) = (x - self.width / 2.0, y - self.height / 2.0);
        let radius = dx.hypot(dy);
        let ring = self.width.min(self.height) / 2.0 / self.levels as f32;
        // From the top, with the clock.
        let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
        (turn, radius / ring, std::f32::consts::TAU * radius)
    }

    fn paint(&self, fills: &[Colour], scale: f32, pixels: &mut [u8]) {
        // Every level on its own, from left to right.
        let mut levels: Vec<Vec<u32>> = vec![Vec::new(); self.levels as usize];
        for (i, node) in self.nodes.iter().enumerate() {
            levels[node.depth as usize].push(i as u32);
        }
        let width = self.width as usize;
        let thick = if self.view == View::Flame { self.height } else { self.width.min(self.height) / 2.0 } / self.levels as f32;
        pixels.par_chunks_mut(width * 4).enumerate().for_each(|(row, line)| {
            for (column, pixel) in line.chunks_mut(4).enumerate() {
                let (x, level, long) = self.unroll(column as f32 + 0.5, row as f32 + 0.5);
                let Some(nodes) = levels.get(level as usize) else { continue };
                let at = nodes.partition_point(|n| self.nodes[*n as usize].area.x <= x);
                let Some(at) = at.checked_sub(1).map(|i| nodes[i] as usize) else { continue };
                let a = self.nodes[at].area;
                if x >= a.x + a.w {
                    continue;
                }
                let side = ((x - a.x).min(a.x + a.w - x) * long).min(level.fract().min(1.0 - level.fract()) * thick);
                // The middle has no sides.
                let c = if at > 0 && side < 0.6 * scale { mix(fills[at], [0; 3], 0.55) } else { fills[at] };
                pixel.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        });
    }

    /// The names that fit in the flame graph.
    fn name(&mut self, fills: &[Colour], scale: f32) {
        let height = self.height / self.levels as f32;
        for (node, fill) in self.nodes.iter().zip(fills).skip(1) {
            let area = Area { x: node.area.x * self.width, y: node.area.y * height, w: node.area.w * self.width, h: height };
            if area.w > 40.0 * scale {
                let text = if node.extra { format!("<{}>", node.name) } else { node.name.to_string() };
                self.labels.push(Label { text, area, colour: format!("#{:02x}{:02x}{:02x}", fill[0], fill[1], fill[2]) });
            }
        }
    }

    fn spot(&self, at: usize) -> Spot {
        let node = &self.nodes[at];
        let (mut path, mut i) = (Vec::new(), at);
        while i > 0 {
            path.push(self.nodes[i].name.to_string());
            i = self.nodes[i].above as usize;
        }
        path.reverse();
        let outline = if self.view.line() { self.edge(node.area) } else { String::new() };
        Spot { path, item: Item::new(&[], &node.name, node.folder, &node.sum), extra: node.extra, area: node.area, outline }
    }

    fn inside(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.nodes[at].end as usize;
        let within = move |i: usize| Some(i).filter(|i| *i < end);
        std::iter::successors(within(at + 1), move |i| within(self.nodes[*i].end as usize))
    }

    /// The smallest thing at a pixel.
    pub fn point(&self, x: f32, y: f32) -> Option<Spot> {
        let mut at = 0;
        if matches!(self.view, View::Squares | View::Rows) {
            while let Some(i) = self.inside(at).find(|i| self.nodes[*i].area.has(x, y)) {
                at = i;
            }
        } else if self.view.line() {
            let x = self.on_line((x.max(0.0) as u32).min(self.width as u32 - 1), (y.max(0.0) as u32).min(self.height as u32 - 1))
                as f32;
            while let Some(i) = self.inside(at).find(|i| (0.0..self.nodes[*i].area.w).contains(&(x - self.nodes[*i].area.x))) {
                at = i;
            }
        } else {
            let (x, level, _) = self.unroll(x, y);
            for _ in 0..level as u32 {
                at = self.inside(at).find(|i| x >= self.nodes[*i].area.x && x < self.nodes[*i].area.x + self.nodes[*i].area.w)?;
            }
        }
        (at > 0).then(|| self.spot(at))
    }

    /// Where something is; when it is too small, the folder around it.
    pub fn locate(&self, path: &[String]) -> Option<Spot> {
        let mut at = 0;
        for name in path {
            let Some(i) = self.inside(at).find(|i| *self.nodes[*i].name == **name) else { break };
            at = i;
        }
        (at > 0).then(|| self.spot(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Folder {
        let mut tree = Folder::default();
        let mut add = |folders: &[&str], name: &str, size: u64| {
            tree.add(folders, name, &Sum { size, logical: size, ..Sum::default() });
        };
        add(&["a"], "film.mp4", 600);
        add(&["a", "b"], "one.txt", 200);
        add(&["a", "b"], "two.txt", 100);
        add(&[], "three.zip", 100);
        tree.add_up_all();
        tree
    }

    fn options(view: View) -> Options {
        Options {
            view,
            width: 200,
            height: 100,
            scale: 1.0,
            logical: false,
            cushions: true,
            frames: false,
            free: false,
            unknown: false,
            tone: Tone::Classic,
            own: None,
            highlight: None,
        }
    }

    #[test]
    fn has_colours_of_your_own() {
        let tree = tree();
        let known = colours(&tree.types());
        let mut own = Own {
            brightness: 1.0,
            height: 1.0,
            flatter: FLATTER,
            x: -1.0,
            y: -1.0,
            grid: None,
            colours: COLOURS.into_iter().chain([REST]).collect(),
        };
        let drawn = |own: Option<Own>| draw(&tree, &[], &known, &Options { own, ..options(View::Squares) }).1;
        // The usual values are the usual map.
        assert!(drawn(None) == drawn(Some(own.clone())));
        own.colours[0] = [1, 2, 3];
        assert_eq!(hex(&known, "mp4", Tone::Classic, Some(&own)), "#010203");
        own.grid = Some([9, 8, 7]);
        assert!(drawn(Some(own.clone())).chunks(4).any(|p| p[..3] == [9, 8, 7]));
        own.brightness = 0.5;
        assert_eq!(hex(&known, "txt", Tone::Classic, Some(&own)), "#7f2323");
        // Too few colours is no reason to stop.
        own.colours.clear();
        assert_eq!(drawn(Some(own)).len(), 200 * 100 * 4);
    }

    #[test]
    fn gives_everything_its_part() {
        for divide in [squares, rows] {
            let areas = divide(&[600, 300, 100, 50, 50], Area { x: 10.0, y: 5.0, w: 200.0, h: 100.0 });
            let sizes: Vec<f32> = areas.iter().map(|a| (a.w * a.h / 20000.0 * 1100.0).round()).collect();
            assert_eq!(sizes, [600.0, 300.0, 100.0, 50.0, 50.0]);
            assert!(areas.iter().all(|a| a.x >= 9.99 && a.y >= 4.99 && a.x + a.w <= 210.01 && a.y + a.h <= 105.01));
        }
    }

    #[test]
    fn a_line_goes_through_every_cell() {
        for (line, closed) in [(hilbert as fn(u32, u32, u32) -> u64, false), (moore, true)] {
            for side in [2, 4, 16, 64] {
                let mut cells = vec![None; (side * side) as usize];
                for (x, y) in (0..side).flat_map(|x| (0..side).map(move |y| (x, y))) {
                    assert_eq!(cells[line(side, x, y) as usize].replace((x, y)), None);
                }
                let next = |a: Option<(u32, u32)>, b: Option<(u32, u32)>| {
                    let ((ax, ay), (bx, by)) = (a.unwrap(), b.unwrap());
                    ax.abs_diff(bx) + ay.abs_diff(by) == 1
                };
                assert!(cells.windows(2).all(|c| next(c[0], c[1])), "{side} {closed}");
                assert_eq!(next(cells[0], *cells.last().unwrap()), closed || side == 2);
            }
        }
    }

    #[test]
    fn finds_what_is_at_a_place() {
        let tree = tree();
        let colours = colours(&tree.types());
        assert_eq!((colours["mp4"], colours["txt"]), (COLOURS[0], COLOURS[1]));
        for view in [View::Squares, View::Rows, View::Flame, View::Sunburst, View::Hilbert, View::Moore] {
            let (map, pixels) = draw(&tree, &[("free", 200)], &colours, &options(view));
            assert_eq!(pixels.len(), 200 * 100 * 4);
            let path = ["a".to_string(), "b".into(), "one.txt".into()];
            let spot = map.locate(&path).unwrap();
            assert_eq!((&spot.path[..], spot.item.folder), (&path[..], false), "{view:?}");
            let free = map.locate(&["free".to_string()]).unwrap();
            assert!(free.extra);
            if view.line() {
                assert!(pixels.chunks(4).all(|p| p[3] == 255) && spot.outline.starts_with('M'));
                // Every file has as many pixels as its size asks for.
                let mut count: HashMap<Vec<String>, f32> = HashMap::new();
                for i in 0..200 * 100 {
                    *count.entry(map.point((i % 200) as f32, (i / 200) as f32).unwrap().path).or_default() += 1.0 / 20000.0;
                }
                assert!((count[&path[..]] - 200.0 / 1200.0).abs() < 0.02, "{view:?} {count:?}");
            }
            if matches!(view, View::Squares | View::Rows) {
                let (x, y) = (spot.area.x + spot.area.w / 2.0, spot.area.y + spot.area.h / 2.0);
                assert_eq!(map.point(x, y).unwrap().path, path);
                // The whole map is covered.
                assert!(pixels.chunks(4).all(|p| p[3] == 255));
            }
        }
        let (map, _) = draw(&tree, &[], &colours, &options(View::Flame));
        assert_eq!(map.point(1.0, 30.0).unwrap().path, ["a"]);
        assert_eq!(map.point(1.0, 60.0).unwrap().path, ["a", "film.mp4"]);
        assert!(map.locate(&["gone".into()]).is_none());
    }
}
