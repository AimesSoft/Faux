//! Once per execution the game sends a detached working copy. Only these four
//! native functions can see it. All writes are buffered until compilation,
//! execution, bounds checking and preview have succeeded.
use super::*;
use base64::prelude::*;
use faux::code::Value as V;
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

pub const EDGE: usize = 48;
pub const AREA: usize = EDGE * EDGE;
pub const SIZE: usize = AREA * 32;
#[path = "silhouette.rs"]
mod silhouette;
#[path = "volume.rs"]
mod volume;
pub use volume::negative;
pub const MAX_ART: i32 = 511;
pub const ART_MIN: i32 = 256;
/// Entries 1..63 use exactly the old receipt format. The extra bank is one
/// complete map after it, preserving partially completed older projects.
pub const BANK: i32 = SIZE as i32 * 64;
pub fn pack_cell(pos: usize, m: i32) -> i32 {
    pos as i32 * 64 + (m % 64) + (m / 64) * BANK
}
pub fn unpack_cell(v: i32) -> (usize, u8) {
    ((v % BANK) as usize / 64, (v % 64 + v / BANK * 64) as u8)
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Material {
    pub name: String,
    pub top: i32,
    pub side: i32,
    pub maker: i32,
}
pub const MAX_SOURCE: usize = 24 * 1024;
pub const MAX_STATE: usize = 128 * 1024;

pub fn at(x: i32, z: i32) -> Option<usize> {
    if !(-24..24).contains(&x) || !(-24..24).contains(&z) {
        return None;
    }
    Some(((x + 24) * 48 + z + 24) as usize)
}
pub fn index(x: i32, y: i32, z: i32) -> Option<usize> {
    if !(-8..24).contains(&y) {
        return None;
    }
    Some(at(x, z)? * 32 + (y + 8) as usize)
}
pub fn coords(idx: usize) -> (i32, i32, i32) {
    (
        (idx / 32 / 48) as i32 - 24,
        (idx % 32) as i32 - 8,
        (idx / 32 % 48) as i32 - 24,
    )
}
fn col(x: i32, z: i32) -> Result<usize, String> {
    at(x, z).ok_or_else(|| format!("位置 ({x},{z}) 在地图外，x,z 应为 -24..23"))
}

// A pin describes the player's literal click. A foundation survives camera
// changes and stays attached to the work across edits and callback replays.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pin {
    pub point: [i32; 3],
    pub face: i32,
    pub picture: i32,
    pub actor: Option<i32>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Foundation {
    pub y: i32,
    pub cap: i32,
    pub face: i32,
}
impl Default for Foundation {
    fn default() -> Self {
        Self {
            y: 0,
            cap: 23,
            face: 0,
        }
    }
}
impl Foundation {
    pub fn code(self) -> i32 {
        1 + ((self.y + 9) * 32 + self.cap + 8) * 4 + self.face
    }
    pub fn decode(n: i32) -> Option<Self> {
        if !(1..=33 * 32 * 4).contains(&n) {
            return None;
        }
        let p = n - 1;
        Some(Self {
            y: p / 128 - 9,
            cap: p / 4 % 32 - 8,
            face: p % 4,
        })
    }
}
pub fn plot_code(rect: Option<[i32; 4]>) -> i32 {
    let Some([x, z, u, v]) = rect else { return 0 };
    match (at(x, z), at(u, v)) {
        (Some(a), Some(b)) => 1 + (a * 4096 + b) as i32,
        _ => 0,
    }
}
pub fn plot_rect(code: i32) -> Option<[i32; 4]> {
    if code <= 0 {
        return None;
    }
    let a = (code - 1) / 4096;
    let b = (code - 1) % 4096;
    if a >= AREA as i32 || b >= AREA as i32 || a / 48 > b / 48 || a % 48 > b % 48 {
        return None;
    }
    Some([a / 48 - 24, a % 48 - 24, b / 48 - 24, b % 48 - 24])
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Board {
    pub matter: Vec<u8>,
    #[serde(default)]
    pub masonry: BTreeMap<i32, Material>,
    pub items: Vec<i32>,
    pub wet: Vec<u8>,
    #[serde(default)]
    pub runoff: BTreeMap<usize, u8>,
    pub lamps: Vec<i32>,
    // 表层索引 0..AREA，分层铭牌以 AREA 加三维索引编码。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<usize, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scales: BTreeMap<usize, i32>,
    // 0 为自然或会长放置，其他编号对应独立的作品。图像编号不代表归属。
    #[serde(default)]
    pub maker: i32,
    #[serde(default)]
    pub owners: BTreeMap<usize, i32>,
    #[serde(default)]
    pub lighting: BTreeMap<usize, i32>,
    // 每个固定标高一个槽，图号、光、作品、灯主、比例。不会挪动整列的地表物件。
    #[serde(default)]
    pub fixtures: BTreeMap<usize, [i32; 5]>,
    #[serde(default)]
    pub touch_y: Option<i32>,
    // A virtual controller only. No raw text, scan codes or key names.
    #[serde(default)]
    pub pad: i32,
    // Snow, flash and thunder counts, last footprint and the island avatar.
    #[serde(default)]
    pub signs: [i32; 10],
    pub sky: [i32; 16],
    pub tick: i32,
    #[serde(default)]
    pub hand: Option<[i32; 3]>,
    #[serde(default)]
    pub minute: i32,
    #[serde(default)]
    pub day: i32,
    #[serde(default)]
    pub edits: Vec<[i32; 6]>,
    // (x,y,z,positive face index,right button). Only explicit island gestures.
    #[serde(default)]
    pub brush: Vec<[i32; 5]>,
    #[serde(default)]
    pub neighbours: Vec<[i32; 4]>,
    #[serde(default)]
    pub portraits: BTreeMap<i32, [i32; 4]>,
    #[serde(default)]
    pub hats: Vec<i32>,
    #[serde(default)]
    pub wings: Vec<i32>,
    #[serde(default)]
    pub seats: BTreeMap<i32, i32>,
    pub focus: [i32; 2],
    #[serde(default)]
    pub footing: Foundation,
    #[serde(default)]
    pub pin: Option<Pin>,
    pub touch: Option<[i32; 2]>,
    #[serde(default)]
    pub tapped: Option<i32>,
    #[serde(default)]
    pub players: BTreeMap<i32, (i32, i32)>,
    pub seed: u32,
    #[serde(default)]
    pub area: Option<[i32; 4]>,
    #[serde(default)]
    pub selection: Vec<i32>,
    pub values: BTreeMap<i32, i32>,
    pub stamps: BTreeMap<i32, String>,
    #[serde(default)]
    pub bindings: BTreeMap<i32, i32>,
}
impl Default for Board {
    fn default() -> Self {
        Self {
            labels: BTreeMap::new(),
            scales: BTreeMap::new(),
            masonry: BTreeMap::new(),
            signs: [0; 10],
            fixtures: BTreeMap::new(),
            touch_y: None,
            pad: 0,
            maker: 0,
            owners: BTreeMap::new(),
            lighting: BTreeMap::new(),
            matter: vec![0; SIZE],
            items: vec![0; AREA],
            wet: vec![0; AREA],
            runoff: BTreeMap::new(),
            lamps: vec![0; AREA],
            sky: [0; 16],
            area: None,
            selection: vec![],
            tick: 0,
            day: 1,
            minute: 0,
            hand: None,
            edits: vec![],
            brush: vec![],
            neighbours: vec![],
            portraits: BTreeMap::new(),
            hats: vec![],
            wings: vec![],
            seats: BTreeMap::new(),
            focus: [0, 0],
            footing: Foundation::default(),
            pin: None,
            touch: None,
            tapped: None,
            players: BTreeMap::new(),
            seed: 13561,
            values: BTreeMap::new(),
            stamps: BTreeMap::new(),
            bindings: BTreeMap::new(),
        }
    }
}
impl Board {
    // An imported work can use 256 without stealing a previous work's 256.
    // Complete the partial bijection by closing its chains. This lets a work
    // still read and copy every other island picture, even after a collision.
    pub fn physical(&self, local: i32) -> i32 {
        if local < ART_MIN || self.bindings.is_empty() {
            return local;
        }
        if let Some(id) = self.bindings.get(&local) {
            return *id;
        }
        let mut p = local;
        for _ in 0..self.bindings.len() {
            let Some((&other, _)) = self.bindings.iter().find(|&(_, v)| *v == p) else {
                break;
            };
            p = other;
        }
        p
    }
    pub fn local(&self, id: i32) -> i32 {
        if id < ART_MIN || self.bindings.is_empty() {
            return id;
        }
        if let Some((&k, _)) = self.bindings.iter().find(|&(_, v)| *v == id) {
            return k;
        }
        let mut p = id;
        for _ in 0..self.bindings.len() {
            let Some(&other) = self.bindings.get(&p) else {
                break;
            };
            p = other;
        }
        p
    }
    pub fn claim(&mut self, id: i32) -> Result<i32, String> {
        if let Some(&v) = self.bindings.get(&id) {
            return Ok(v);
        }
        let open =
            |k: &i32| !self.stamps.contains_key(k) && !self.bindings.values().any(|v| v == k);
        let dest = if open(&id) {
            id
        } else {
            (ART_MIN..=MAX_ART).find(open).ok_or("岛上画册已经满了。")?
        };
        self.bindings.insert(id, dest);
        Ok(dest)
    }
    pub fn valid(&self) -> bool {
        self.matter.len() == SIZE
            && self.items.len() == AREA
            && self.wet.len() == AREA
            && self.edits.len() <= 256
            && self.brush.len() <= 128
            && self.brush.iter().all(|&[x, y, z, f, r]| {
                index(x, y, z).is_some() && (0..=3).contains(&f) && (0..=1).contains(&r)
            })
            && self.neighbours.len() <= 4096
            && self.fixtures.len() <= SIZE
            && self
                .fixtures
                .iter()
                .all(|(&pos, &[id, lamp, owner, keeper, size])| {
                    pos < SIZE
                        && (0..=MAX_ART).contains(&id)
                        && (0..=255).contains(&lamp)
                        && (0..=128).contains(&owner)
                        && (0..=128).contains(&keeper)
                        && (0..=600).contains(&size)
                })
            && self.lamps.len() == AREA
            && self.scales.len() <= AREA
            && self.labels.len() <= SIZE + AREA
            && self.owners.len() <= AREA
            && self.lighting.len() <= AREA
            && self.runoff.len() <= SIZE
            && self.bindings.len() <= 256
            && self
                .bindings
                .iter()
                .all(|(k, v)| (256..512).contains(k) && (256..512).contains(v))
            && self.stamps.len() <= 638
            && self.values.len() <= 512
            && self.masonry.len() <= 64
            && self.masonry.iter().all(|(&id, b)| {
                (64..128).contains(&id)
                    && (1..512).contains(&b.top)
                    && (1..512).contains(&b.side)
                    && (0..=128).contains(&b.maker)
                    && !b.name.is_empty()
                    && b.name.len() <= 64
            })
    }
    pub fn top(&self, k: usize) -> i32 {
        self.matter[k * 32..k * 32 + 32]
            .iter()
            .rposition(|&m| m > 0)
            .map_or(-9, |i| i as i32 - 8)
    }
    pub fn surface_at(&self, k: usize, cap: i32) -> i32 {
        if k >= AREA || cap < -8 {
            return -9;
        }
        self.matter[k * 32..=k * 32 + (cap.min(23) + 8) as usize]
            .iter()
            .rposition(|&v| v != 0)
            .map_or(-9, |n| n as i32 - 8)
    }
    pub fn assign_plot(&mut self, rect: Option<[i32; 4]>) {
        self.area = rect;
        self.selection.clear();
        if let Some([x, z, u, v]) = rect {
            for a in x..=u {
                for b in z..=v {
                    if let Some(k) = at(a, b) {
                        self.selection.push(k as i32)
                    }
                }
            }
        }
    }
    pub fn stamp_size(&self, id: i32, width: bool) -> i32 {
        let Some(raw) = self
            .stamps
            .get(&id)
            .and_then(|s| s.strip_prefix(crate::thumbnail::PREFIX))
        else {
            return 0;
        };
        let Some(head) = raw.get(..32) else { return 0 };
        let Ok(bytes) = BASE64_STANDARD.decode(head) else {
            return 0;
        };
        if bytes.len() < 24 {
            return 0;
        }
        let p = if width { 16 } else { 20 };
        let size = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap());
        size.min(96) as i32
    }
    pub fn read(&self, op: i32, x: i32, y: i32, z: i32) -> i32 {
        match op {
            0 => index(x, y, z).map_or(0, |i| i32::from(self.matter[i])),
            1 => at(x, z).map_or(-9, |k| self.top(k)),
            2 => at(x, z).map_or(0, |k| self.local(self.items[k] % 1024)),
            70 => at(x, z).map_or(0, |k| i32::from(self.owned(k, false))),
            71 => at(x, z).map_or(0, |k| i32::from(self.owned(k, true))),
            72..=75 | 77 => index(x, y, z)
                .and_then(|key| self.fixtures.get(&key))
                .map_or(0, |p| match op {
                    72 => self.local(p[0]),
                    73 => p[1],
                    74 | 75 => i32::from(self.maker > 0 && self.maker == p[(op - 72) as usize]),
                    _ => p[4],
                }),
            76 => self.touch.map_or(-9, |[a, b]| {
                self.touch_y
                    .or_else(|| {
                        self.tapped
                            .and_then(|j| self.players.get(&j))
                            .map(|&(pos, _)| pos % 32 - 8)
                    })
                    .unwrap_or_else(|| at(a, b).map_or(-9, |k| self.top(k)))
            }),
            89 | 90 => self.masonry.get(&x).map_or(0, |tile| {
                self.local(if op == 89 { tile.top } else { tile.side })
            }),
            78..=87 => self.signs[(op - 78) as usize],
            3 => self.sky[0],
            4 => self.sky[1],
            5 => self.tick,
            6 => self.focus[0],
            7 => self.focus[1],
            8 => self.sky[2],
            9 => at(x, z).map_or(1, |k| {
                let h = self.top(k);
                i32::from(
                    self.wet[k] > 0 || (h >= -8 && self.matter[k * 32 + (h + 8) as usize] == 25),
                )
            }),
            26 => index(x, y, z).map_or(0, |pos| {
                if !matches!(self.matter[pos], 25 | 26) {
                    return 0;
                }
                self.runoff.get(&pos).copied().unwrap_or(8) as i32
            }),
            28 => self.tapped.unwrap_or(-1),
            29..=32 => {
                self.players
                    .get(&x)
                    .map_or(if op == 32 { 0 } else { 88 }, |&(pos, dress)| {
                        let (x, y, z) = coords(pos as usize);
                        match op {
                            29 => x,
                            30 => y,
                            31 => z,
                            _ => self.local(dress % 1024),
                        }
                    })
            }
            52 => self.footing.y,
            53 => self.footing.cap,
            54 => self.footing.face,
            55 => at(x, z).map_or(-9, |k| self.surface_at(k, y)),
            56 => self.pin.map_or(0, |p| self.local(p.picture)),
            57 => self.pin.and_then(|p| p.actor).map_or(-1, |n| n % 32),
            58..=60 => self
                .pin
                .map_or([self.focus[0], self.footing.y, self.focus[1]], |p| p.point)
                [(op - 58) as usize],
            61 => at(x, z).map_or(-9, |k| {
                let obj = self.items[k];
                if obj == 0 {
                    -9
                } else if obj < 1024 {
                    self.top(k)
                } else {
                    obj / 1024 - 9
                }
            }),
            62 => self.pin.and_then(|p| p.actor).map_or(-1, |n| n / 32),
            51 => self.seats.get(&x).copied().unwrap_or(2).clamp(0, 16),
            33 => i32::from(self.hand.is_some()),
            34..=36 => self.hand.map_or(88, |p| p[op as usize - 34]),
            37 => self.minute,
            38 => self.day,
            39 => self.edits.len() as i32,
            40..=45 => self
                .edits
                .get(x as usize)
                .map_or(0, |e| e[op as usize - 40]),
            46 => self.neighbours.len() as i32,
            47..=50 => self.neighbours.get(x as usize).map_or(0, |e| {
                if op == 50 {
                    self.local(e[3])
                } else {
                    e[op as usize - 47]
                }
            }),
            10 => i32::from(self.touch.is_some()),
            11 | 12 => self.touch.map_or(0, |pos| pos[op as usize - 11]),
            13 => self.values.get(&x).copied().unwrap_or_default(),
            14..=17 => self
                .area
                .map(|a| a[op as usize - 14])
                .unwrap_or(self.focus[op as usize % 2]),
            18 => self.selection.len() as i32,
            19 | 20 => self
                .selection
                .get(x as usize)
                .map(|&k| if op == 19 { k / 48 - 24 } else { k % 48 - 24 })
                .unwrap_or(0),
            21 => at(x, z).map_or(0, |k| self.lamps[k]),
            23 | 24 => self.stamp_size(self.physical(x), op == 23),
            22 => self.sky.get(x as usize).copied().unwrap_or(0),
            _ => 0,
        }
    }
    fn owned(&self, k: usize, lamp: bool) -> bool {
        self.maker > 0
            && (if lamp { &self.lighting } else { &self.owners }).get(&k) == Some(&self.maker)
    }
    fn set_label(&mut self, key: usize, label: &str) {
        if label.is_empty() {
            self.labels.remove(&key);
        } else {
            self.labels.insert(key, label.to_owned());
        }
    }
    pub fn apply(&mut self, change: &Effect) {
        let v = change.v as usize;
        match change.k.as_str() {
            "cell" if v < SIZE * 128 => {
                let (pos, m) = unpack_cell(change.v);
                self.matter[pos] = m;
                self.runoff.remove(&pos);
                if (pos % 32) as i32 == self.sky[2] + 8 && m != 0 {
                    self.wet[pos / 32] = 0;
                }
            }
            "masonry" if v < 64 * 512 * 512 => {
                self.masonry.insert(
                    64 + change.v / 262144,
                    Material {
                        name: change.s.clone(),
                        top: change.v / 512 % 512,
                        side: change.v % 512,
                        maker: self.maker,
                    },
                );
            }
            "actor" if v / 32 < SIZE => {
                if let Ok(dress) = change.s.parse() {
                    self.players.insert(change.v % 32, (change.v / 32, dress));
                }
            }
            "retire" => {
                self.players.remove(&change.v);
            }
            "prop" if v / 65536 < AREA => {
                let k = v / 65536;
                self.items[k] = (v % 65536) as i32;
                if self.items[k] == 0 {
                    self.labels.remove(&k);
                    self.scales.remove(&k);
                }
                if self.items[k] != 0 && self.maker > 0 {
                    self.owners.insert(k, self.maker);
                } else {
                    self.owners.remove(&k);
                }
            }
            "note" if v < AREA => {
                self.set_label(v, &change.s);
            }
            "plaque" if v < SIZE => {
                self.set_label(v + AREA, &change.s);
            }
            "scale" if v / 1024 < AREA => {
                if v % 1024 != 0 {
                    self.scales.insert(v / 1024, (v % 1024) as i32);
                } else {
                    self.scales.remove(&(v / 1024));
                }
            }
            "lamp" if v / 256 < AREA => {
                let k = v / 256;
                self.lamps[k] = if v % 16 == 0 { 0 } else { (v % 256) as i32 };
                if self.lamps[k] != 0 && self.maker > 0 {
                    self.lighting.insert(k, self.maker);
                } else {
                    self.lighting.remove(&k);
                }
            }
            "shelf" | "beam" | "fscale" => {
                let width = match change.k.as_str() {
                    "shelf" => 512,
                    "beam" => 256,
                    _ => 1024,
                };
                let pos = v / width;
                if pos >= SIZE {
                    return;
                }
                let val = (v % width) as i32;
                let f = self.fixtures.entry(pos).or_default();
                match change.k.as_str() {
                    "shelf" => {
                        f[0] = val;
                        f[2] = if val == 0 { 0 } else { self.maker };
                        f[4] = 0;
                        self.labels.remove(&(AREA + pos));
                    }
                    "beam" => {
                        f[1] = if val % 16 == 0 { 0 } else { val };
                        f[3] = if f[1] == 0 { 0 } else { self.maker };
                    }
                    _ if f[0] > 0 => f[4] = val.clamp(0, 600),
                    _ => {}
                }
                if f[0] == 0 && f[1] == 0 {
                    self.fixtures.remove(&pos);
                }
            }
            "rule" if v / 1024 < 16 => self.sky[v / 1024] = (v % 1024) as i32 - 128,
            "bind"
                if (ART_MIN..=MAX_ART).contains(&(change.v % 1024))
                    && (ART_MIN..=MAX_ART).contains(&(change.v / 1024)) =>
            {
                self.bindings.insert(change.v / 1024, change.v % 1024);
            }
            "paint" if (ART_MIN..=MAX_ART).contains(&change.v) => {
                self.stamps.insert(change.v, change.s.clone());
            }
            "value" if v < 512 => {
                if let Ok(n) = change.s.parse() {
                    self.values.insert(change.v, n);
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Effect {
    pub k: String,
    pub v: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub s: String,
}
impl Effect {
    pub fn new(k: &str, v: i32, s: String) -> Self {
        Self { k: k.into(), v, s }
    }
    pub(super) fn num(k: &str, v: i32) -> Self {
        Self::new(k, v, String::new())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gift {
    pub name: String,
    pub picture: i32,
    #[serde(default)]
    pub radius: i32,
}
pub struct Feather {
    sheet: i32,
    id: i32,
    original: usize,
    pixels: Vec<(i32, i32)>,
}
#[derive(Default)]
pub struct Scene {
    pub world: Board,
    pub(crate) pattern: Option<volume::Pattern>,
    pub output: Vec<Effect>,
    pub fault: Option<String>,
    pub interval: Option<i32>,
    pub active: i32,
    pub canvases: BTreeMap<i32, RgbaImage>,
    pub faces: Vec<(i32, i32, [i32; 4])>,
    pub feathers: Vec<Feather>,
    pub placed: HashMap<usize, i32>,
    pub seen: HashMap<(&'static str, usize), usize>,
    pub effort: usize,
    pub mode: i32,
    pub gift: Option<Gift>,
    pub stroke: usize,
    pub overwrite: bool,
    pub guided: bool,
    pub newest: i32,
    pub verifying: bool,
    pub measured: Option<[i32; 5]>,
    pub strict: bool,
    pub used: Vec<i32>,
}
thread_local! {pub static FIELD:RefCell<Scene>=RefCell::new(Scene::default());}
fn color(n: i32) -> Rgba<u8> {
    if n < 0 {
        return Rgba([0, 0, 0, 0]);
    }
    Rgba([(n >> 16) as u8, (n >> 8) as u8, n as u8, 255])
}
fn draw(image: &mut RgbaImage, x: i32, y: i32, c: Rgba<u8>) {
    if let Some(dest) = image.get_pixel_mut_checked(x as u32, y as u32) {
        *dest = c;
    }
}
fn tint(ch: char) -> Option<i32> {
    Some(match ch {
        '.' | ' ' => return None,
        '_' => -1,
        'K' | '#' => 0x202133,
        'D' => 0x51324e,
        'B' => 0x914444,
        'M' => 0xb9653e,
        'O' => 0xf6944c,
        'C' => 0xf6c389,
        'Y' => 0xffdf70,
        'A' => 0xffefb6,
        'W' => 0xfffce6,
        'P' => 0xffffff,
        'L' => 0x203f59,
        'V' => 0x507797,
        'I' => 0x75c8d1,
        'F' => 0xb5eee6,
        'J' => 0x174f4c,
        'N' => 0x48a360,
        'E' => 0x91d655,
        'G' => 0xd5ec72,
        'R' => 0xb43251,
        'T' => 0xf3554c,
        'U' => 0xff9983,
        'Q' => 0x7b5395,
        'H' => 0xce7cb4,
        'Z' => 0xffb5cb,
        'S' => 0xffdfd0,
        'X' => 0x829bb6,
        _ => return None,
    })
}
fn encode_icon(img: &RgbaImage) -> Result<String, String> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    let mut data = String::from(crate::thumbnail::PREFIX);
    BASE64_STANDARD.encode_string(&png, &mut data);
    Ok(data)
}
impl Scene {
    // 画笔和方向操作不会隐式接管别人的灯和物件。键控作品若踩到别人的花，
    // 连同它准备安装的新灯也跳过。明确要求破坏的程序仍可使用 overwrite_others。
    fn can_touch(&self, k: usize, lamp: bool) -> bool {
        if lamp
            && self.guided
            && !self.overwrite
            && self.world.items[k] != 0
            && !self.world.owned(k, false)
            && !self.world.owned(k, true)
        {
            return false;
        }
        self.mode != 4 && self.mode != 5 && !self.guided
            || self.overwrite
            || (if lamp {
                self.world.lamps[k] % 16 == 0
            } else {
                self.world.items[k] == 0
            })
            || self.world.owned(k, lamp)
    }
    fn can_alter(&self, pos: usize, lamp: bool) -> bool {
        self.mode != 4 && self.mode != 5 && !self.guided
            || self.overwrite
            || self.world.fixtures.get(&pos).is_none_or(|f| {
                let i = usize::from(lamp);
                f[i] == 0 || (self.world.maker > 0 && f[i + 2] == self.world.maker)
            })
    }
    fn fixed_prop(&mut self, x: i32, y: i32, z: i32, id: i32, size: i32) -> Result<(), String> {
        let pos = index(x, y, z).ok_or("固定摆件坐标越界")?;
        if !self.can_alter(pos, false) {
            return Ok(());
        }
        if !(0..=MAX_ART).contains(&id) {
            return Err("摆件编号超出范围".into());
        }
        let real = self.world.physical(id);
        if id > 0 && !self.world.stamps.contains_key(&real) && !self.canvases.contains_key(&id) {
            return Err(format!("画册里没有 {id}，请先绘制这张图"));
        }
        self.upsert("shelf", pos, pos as i32 * 512 + real);
        if id != 0 && (size > 0 || self.seen.contains_key(&("fscale", pos))) {
            self.upsert(
                "fscale",
                pos,
                pos as i32 * 1024 + if size > 0 { size.clamp(20, 600) } else { 0 },
            );
        }
        Ok(())
    }
    fn emit(&mut self, e: Effect) {
        self.world.apply(&e);
        self.output.push(e)
    }
    // 同一施工步骤内反复修改的格子只送出最后一次写入。
    fn upsert(&mut self, k: &'static str, i: usize, encoded: i32) {
        let e = Effect::num(k, encoded);
        self.world.apply(&e);
        if let Some(&j) = self.seen.get(&(k, i)) {
            self.output[j] = e;
        } else {
            self.seen.insert((k, i), self.output.len());
            self.output.push(e);
        }
    }
    fn effort(&mut self, amount: usize) -> Result<(), String> {
        self.effort = self.effort.saturating_add(amount);
        if self.effort > 320_000 || self.output.len() > 85_000 {
            return Err("单次改动超过试做上限，请拆成小步骤".into());
        }
        Ok(())
    }
    fn cell(&mut self, x: i32, y: i32, z: i32, m: i32) -> Result<(), String> {
        let i = index(x, y, z)
            .ok_or_else(|| format!("坐标 ({x},{y},{z}) 越界，x,z 在 -24 到 23，y 在 -8 到 23"))?;
        if !(0..64).contains(&m) && !self.world.masonry.contains_key(&m) {
            return Err(format!("还没有第 {m} 种材料，请先用 material 登记。"));
        }
        if self.world.matter[i] != m as u8 {
            self.upsert("cell", i, pack_cell(i, m));
        }
        Ok(())
    }
    fn label(&mut self, k: &str, arg: i32, word: &str) -> Result<(), String> {
        let s: String = word.chars().filter(|c| !c.is_control()).take(90).collect();
        if self
            .output
            .iter()
            .rev()
            .filter(|e| e.k == k)
            .take(65)
            .count()
            >= 64
        {
            return Err("说明太多，请合并步骤".into());
        }
        self.emit(Effect::new(k, arg, s));
        Ok(())
    }
    // Indexed rows use only ASCII and carry their own palette so a saved work
    // can be edited, shared and replayed without consulting a path or a URL.
    fn art_line(&mut self, y: i32, word: &str) -> Result<(), String> {
        const BAD: &str = "art_line 需要 1 到 64 个六位 RGB 色值及 1 到 96 格像素。";
        if word.len() > 481 || !word.is_ascii() {
            return Err(BAD.into());
        }
        let (table, line) = word.split_once(':').ok_or(BAD)?;
        if table.is_empty() || table.len() > 384 || table.len() % 6 != 0
            || !table.bytes().all(|b| b.is_ascii_hexdigit())
            || !(1..=96).contains(&line.len())
        {
            return Err(BAD.into());
        }
        self.effort(word.len())?;
        let image = self.brush()?;
        if !(0..image.height() as i32).contains(&y) || line.len() > image.width() as usize {
            return Err("art_line 超出画布边界。".into());
        }
        let mut colors = [None; 128];
        for (&key, rgb) in crate::visual::ALPHABET.iter().zip(table.as_bytes().chunks_exact(6)) {
            let rgb = std::str::from_utf8(rgb).map_err(|_| BAD)?;
            colors[key as usize] = Some(color(i32::from_str_radix(rgb, 16).map_err(|_| BAD)?));
        }
        if line.bytes().any(|b| b != b'.' && colors[b as usize].is_none()) {
            return Err("art_line 的像素编号不在色表中。".into());
        }
        for (x, b) in line.bytes().enumerate() {
            if let Some(px) = colors[b as usize] {
                image.put_pixel(x as u32, y as u32, px);
            }
        }
        Ok(())
    }
    fn brush(&mut self) -> Result<&mut RgbaImage, String> {
        self.canvases
            .get_mut(&self.active)
            .ok_or_else(|| "画画前先用 canvas(id,宽,高) 建立透明画布".into())
    }
    // These rectangles are drawn in the source art and transformed with the
    // same integer sampling as the stamp. Hand-authored scripts remain exact.
    fn check_face(
        &mut self,
        id: i32,
        img: &RgbaImage,
        [x, y, w, h]: [i32; 4],
        flip: bool,
    ) -> Result<(), String> {
        let sw = img.width() as i32;
        let sh = img.height() as i32;
        let samples = |px: i32, py: i32| {
            if px < x || py < y || px >= x + w || py >= y + h {
                return false;
            }
            let sx = (2 * (px - x) + 1) * sw / (w * 2);
            let sy = (2 * (py - y) + 1) * sh / (h * 2);
            img.get_pixel((if flip { sw - 1 - sx } else { sx }) as u32, sy as u32)[3] > 63
        };
        // Keep each feather's surviving pixels separate. A palette adjustment
        // leaves the silhouette intact, an opaque later stamp removes coverage.
        for layer in &mut self.feathers {
            if layer.sheet == self.active && !layer.pixels.is_empty() {
                self.effort += layer.pixels.len();
                layer.pixels.retain(|&(u, v)| !samples(u, v));
            }
        }
        if self.world.wings.contains(&id) && self.feathers.len() < 36 {
            let sheet = self.active;
            let target = self.brush()?;
            let mut pixels = vec![];
            let mut original = 0;
            for py in y..y + h {
                for px in x..x + w {
                    if samples(px, py) {
                        original += 1;
                        if (0..target.width() as i32).contains(&px)
                            && (0..target.height() as i32).contains(&py)
                        {
                            pixels.push((px, py));
                        }
                    }
                }
            }
            self.feathers.push(Feather {
                sheet,
                id,
                original,
                pixels,
            });
        }
        if self.world.hats.contains(&id) {
            for &(sheet, base, [x0, y0, x1, y1]) in &self.faces {
                if self.active != sheet || x >= x1 || x + w <= x0 || y >= y1 || y + h <= y0 {
                    continue;
                }
                let mut covered = 0;
                self.effort += ((x1 - x0) * (y1 - y0)).max(0) as usize;
                for py in y0.max(y)..y1.min(y + h) {
                    for px in x0.max(x)..x1.min(x + w) {
                        if samples(px, py) {
                            covered += 1;
                        }
                    }
                }
                if covered * 2 >= (x1 - x0) * (y1 - y0) {
                    return Err(format!(
                        "头饰 {id} 遮住了原画 {base} 的眼睛。把这张画的 canvas 和两次 stamp 整体替换为 costume({sheet},{base},{id})，如需一对翅膀可用 costume({sheet},{base},{id},0,63)。"
                    ));
                }
            }
        }
        if let Some(&[left, top, right, bottom]) = self.world.portraits.get(&id)
            && self.faces.len() < 256
        {
            let (l, r) = if flip {
                (sw - right, sw - left)
            } else {
                (left, right)
            };
            self.faces.push((
                self.active,
                id,
                [
                    x + l * w / sw,
                    y + top * h / sh,
                    x + (r * w + sw - 1) / sw,
                    y + (bottom * h + sh - 1) / sh,
                ],
            ));
        }
        Ok(())
    }
    fn choose_material(&mut self, name: &str, top: i32, side: i32) -> Result<(), String> {
        if self.mode != 0 {
            return Err("只在 build 或 revise 时登记材料，在其余回调中使用已经保存的编号。".into());
        }
        let name: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(12)
            .collect();
        if name.is_empty() {
            return Err("给新材料起个名字吧。".into());
        }
        let side = if side == 0 { top } else { side };
        for pic in [top, side] {
            let ref_id = self.world.physical(pic);
            if !(256..512).contains(&pic)
                || !self.canvases.contains_key(&pic)
                    && self.world.bindings.get(&pic) != Some(&ref_id)
            {
                return Err(
                    "要用自己的画布做砖，请先调用 tile_art 或 canvas 绘制顶面和侧面。".into(),
                );
            }
            if !self.canvases.contains_key(&pic) {
                let image = crate::thumbnail::decode(
                    self.world.stamps.get(&ref_id).ok_or("原稿缺少砖面图片")?,
                )?;
                check_tile(&image.to_rgba8())?;
            }
        }
        let existing = self
            .world
            .masonry
            .iter()
            .find(|(_, m)| m.maker == self.world.maker && m.name == name)
            .map(|(&i, _)| i);
        let id = existing
            .or_else(|| (64..128).find(|i| !self.world.masonry.contains_key(i)))
            .ok_or("岛上已登记 64 种自制材料。原作同名材料可重绘。")?;
        let upper = self.world.physical(top);
        let wall = self.world.physical(side);
        self.newest = id;
        self.emit(Effect::new(
            "masonry",
            (id - 64) * 262144 + upper * 512 + wall,
            name,
        ));
        Ok(())
    }
    pub fn finish_art(&mut self) -> Result<(), String> {
        let mut result = vec![];
        for f in &self.feathers {
            if f.original >= 24 && f.pixels.len() * 5 < f.original * 2 {
                return Err(format!(
                    "翅膀 {} 拼好后只露出 {} / {} 像素。画布 {} 两边要多留空，向外移到身体的两侧。小动物请用 costume(画布编号,动物编号,帽子编号或0,0,{})。",
                    f.id,
                    f.pixels.len(),
                    f.original,
                    f.sheet,
                    f.id
                ));
            }
        }
        for (&id, img) in &self.canvases {
            if !img.pixels().any(|p| p[3] > 0) {
                return Err(format!("图像 {id} 完全透明"));
            }
            let slot = self.world.physical(id);
            if self
                .world
                .masonry
                .values()
                .any(|m| m.top == slot || m.side == slot)
            {
                check_tile(img)?;
            }
            result.push(Effect::new("paint", slot, encode_icon(img)?));
            result.push(Effect::num("bind", id * 1024 + slot));
        }
        result.append(&mut self.output);
        self.output = result;
        Ok(())
    }
    // 仅在副本验收时记录最后一次地形查询。每条 expect 消费一次，
    // 不跨验收函数，也不把先前成功条件的取值带入另一条诊断。
    fn observation(&mut self) -> String {
        let Some([op, x, y, z, value]) = self.measured.take() else {
            return String::new();
        };
        let query = match op {
            0 => format!("block({x},{y},{z})"),
            1 => format!("top({x},{z})"),
            2 => format!("prop({x},{z})"),
            21 => format!("glow({x},{z})"),
            26 => format!("current_at({x},{y},{z})"),
            72 => format!("fixture({x},{y},{z})"),
            73 => format!("light_at({x},{y},{z})"),
            _ => return String::new(),
        };
        let mut result = format!("。最近实测 {query}={value}");
        if op == 0 {
            if index(x, y, z).is_none() {
                result.push_str("（已在可编辑区外）");
            } else {
                let around = [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)]
                    .into_iter()
                    .filter_map(|(u, v)| {
                        index(u, y, v).map(|i| format!("({u},{y},{v})={}", self.world.matter[i]))
                    })
                    .collect::<Vec<_>>();
                result.push_str(&format!("，同层邻格 {}（0 为空）", around.join("、")));
            }
        }
        result
    }
    pub fn op(&mut self, [op, a, b, c, d, e, f, g]: [i32; 8], word: &str) -> Result<(), String> {
        self.effort(1)?;
        if self.verifying && op != 25 {
            return Err("verify 里只能查询状态和 expect，不能修改岛屿".into());
        }
        match op {
            25 => {
                if a == 0 {
                    return Err(format!(
                        "试做验收没通过「{}」{}",
                        word.chars().take(100).collect::<String>(),
                        self.observation()
                    ));
                }
                self.measured = None;
            }
            1 => self.cell(a, b, c, d)?,
            2 => {
                if index(a, b, c).is_none() || index(d, e, f).is_none() {
                    return Err(format!("区域 ({a},{b},{c}) 至 ({d},{e},{f}) 超出可编辑区"));
                }
                let volume = (a.abs_diff(d) + 1) * (b.abs_diff(e) + 1) * (c.abs_diff(f) + 1);
                self.effort(volume as usize)?;
                for y in b.min(e)..=b.max(e) {
                    for z in c.min(f)..=c.max(f) {
                        for x in a.min(d)..=a.max(d) {
                            self.cell(x, y, z, g)?;
                        }
                    }
                }
            }
            3 => {
                if !(0..=35).contains(&d) || index(a, b, c).is_none() {
                    return Err("球体中心或半径越界".into());
                }
                for y in (b - d).max(-8)..=(b + d).min(23) {
                    for z in (c - d).max(-24)..=(c + d).min(23) {
                        for x in (a - d).max(-24)..=(a + d).min(23) {
                            self.effort(1)?;
                            if (x - a).pow(2) + (y - b).pow(2) + (z - c).pow(2) <= d * d {
                                self.cell(x, y, z, e)?
                            }
                        }
                    }
                }
            }
            4 => {
                let i = col(a, c)?;
                if (-8..=23).contains(&b)
                    && (b < self.world.top(i)
                        || index(a, b, c).is_some_and(|pos| self.world.fixtures.contains_key(&pos)))
                {
                    return self.fixed_prop(a, b, c, d, 0);
                }
                if !self.can_touch(i, false) {
                    return Ok(());
                }
                if !(0..=MAX_ART).contains(&d) || (b != 32 && !(-8..=23).contains(&b)) {
                    return Err(format!("物件 {d} 或高度 {b} 超出范围"));
                }
                let real = self.world.physical(d);
                if d > 0
                    && !self.world.stamps.contains_key(&real)
                    && !self.canvases.contains_key(&d)
                {
                    return Err(format!("画册里没有 {d}，请检查素材编号或先画出来"));
                }
                // 两张新画不能在同一执行中互相抹去。连续改同一张的位置不受限。
                if d == 0 {
                    self.placed.remove(&i);
                } else if let Some(old) = self.placed.insert(i, d)
                    && old != d
                    && (old >= 256 || d >= 256)
                {
                    return Err(format!(
                        "画面检查：({a},{c}) 上的 {old} 会被 {d} 盖掉。请用一张大 canvas，把两者以 fit 或 stamp 先拼好，再只 plant 一次。若真要替换，先 clear。"
                    ));
                }
                let payload = if b == 32 || real == 0 {
                    real
                } else {
                    real + 1024 * (b + 9)
                };
                if self.world.items[i] != payload {
                    self.upsert("prop", i, i as i32 * 65536 + payload);
                }
            }
            5 => {
                let i = col(a, b)?;
                if !self.can_touch(i, true) {
                    return Ok(());
                }
                self.upsert(
                    "lamp",
                    i,
                    i as i32 * 256
                        + if d > 0 {
                            c.clamp(0, 15) * 16 + d.min(15)
                        } else {
                            0
                        },
                );
            }
            6 => {
                let value = match a {
                    0 => b.rem_euclid(24),
                    1 => b.clamp(0, 4),
                    2 => b.clamp(-8, 22),
                    3..=6 => b.clamp(0, 100),
                    7..=15 => b.clamp(-128, 895),
                    _ => return Err("规则编号须为 0 到 15".into()),
                };
                self.upsert("rule", a as usize, a * 1024 + value + 128);
            }
            7 => {
                if let Some(i) = index(a, b, c) {
                    self.emit(Effect::num("burst", i as i32 * 16 + d.clamp(0, 15)));
                }
            }
            8 => self.label("say", 0, word)?,
            9 => {
                self.seen.clear();
                self.label("step", 0, word)?;
            }
            10 => {
                if !(ART_MIN..=MAX_ART).contains(&a)
                    || !(1..=96).contains(&b)
                    || !(1..=96).contains(&c)
                {
                    return Err("画布编号 256 到 511，宽高各 1 到 96".into());
                }
                if !self.canvases.contains_key(&a) && self.canvases.len() >= 16 {
                    return Err("每次最多绘制十六帧".into());
                }
                self.world.claim(a)?;
                self.faces.retain(|entry| entry.0 != a);
                self.feathers.retain(|entry| entry.sheet != a);
                self.canvases.insert(a, RgbaImage::new(b as u32, c as u32));
                self.active = a;
            }
            11 | 12 | 16 => {
                if [a, b, c, d]
                    .iter()
                    .take(if op == 16 { 3 } else { 4 })
                    .any(|i| i.unsigned_abs() > 256)
                {
                    return Err("点阵笔坐标过大".into());
                }
                if self.strict {
                    let img = self.brush()?;
                    let (w, h) = (img.width() as i32, img.height() as i32);
                    let (x1, y1, x2, y2) = if op == 16 {
                        (a - c, b - c, a + c, b + c)
                    } else {
                        (a.min(c), b.min(d), a.max(c), b.max(d))
                    };
                    if x2 < 0 || x1 >= w || y2 < 0 || y1 >= h {
                        return Err(format!(
                            "笔触 ({x1},{y1})..({x2},{y2}) 完全在 {w}×{h} 画布之外，请挪入画内或放大画布。"
                        ));
                    }
                }
                let width = a.abs_diff(c) + 1;
                let height = b.abs_diff(d) + 1;
                if op == 16 {
                    if !(0..=96).contains(&c) {
                        return Err("圆的半径过大".into());
                    }
                    self.effort((2 * c + 1).pow(2) as usize)?;
                    let image = self.brush()?;
                    for y in -c..=c {
                        for x in -c..=c {
                            if x * x + y * y <= c * c {
                                draw(image, a + x, b + y, color(d))
                            }
                        }
                    }
                } else if op == 11 {
                    self.effort((width * height) as usize)?;
                    let image = self.brush()?;
                    for y in b.min(d)..=b.max(d) {
                        for x in a.min(c)..=a.max(c) {
                            draw(image, x, y, color(e))
                        }
                    }
                } else {
                    let n = (width.max(height) as i32 - 1).max(1);
                    self.effort(n as usize)?;
                    let image = self.brush()?;
                    for i in 0..=n {
                        draw(
                            image,
                            a + ((c - a) * i + n / 2).div_euclid(n),
                            b + ((d - b) * i + n / 2).div_euclid(n),
                            color(e),
                        );
                    }
                }
            }
            13 => {
                if !(0..512).contains(&a) {
                    return Err("记忆格只支持 0 到 511".into());
                }
                self.emit(Effect::new("value", a, b.to_string()));
            }
            14 | 19 | 21 | 22 => {
                if [b, c, d, e, f, g].iter().any(|x| x.unsigned_abs() > 256) {
                    return Err("印章位置无效".into());
                }
                let source = if let Some(img) = self.canvases.get(&a) {
                    img.clone()
                } else {
                    let bytes = self
                        .world
                        .stamps
                        .get(&self.world.physical(a))
                        .ok_or_else(|| format!("画册中没有 {a}"))?;
                    crate::thumbnail::decode(bytes)?.to_rgba8()
                };
                if !self.used.contains(&a) {
                    self.used.push(a);
                }
                if self.strict {
                    let (x, y, w, h) = match op {
                        19 => (f, g, d, e),
                        22 => (b, c, d, e),
                        _ => {
                            let n = if op == 21 { d.clamp(1, 6) } else { 1 };
                            (b, c, source.width() as i32 * n, source.height() as i32 * n)
                        }
                    };
                    if op != 19 && w > 0 && h > 0 {
                        self.check_face(a, &source, [x, y, w, h], op == 14 && d > 0)?;
                    }
                    let target = self.brush()?;
                    if x + w <= 0
                        || y + h <= 0
                        || x >= target.width() as i32
                        || y >= target.height() as i32
                    {
                        return Err(format!("编号 {a} 的所有像素都在画布外，没能画上去。"));
                    }
                }
                if op == 22 {
                    if !(1..=96).contains(&d) || !(1..=96).contains(&e) {
                        return Err("fit 的目标宽高应为 1..96".into());
                    }
                    self.effort((d * e) as usize)?;
                    let target = self.brush()?;
                    for y in 0..e {
                        for x in 0..d {
                            let px = ((2 * x + 1) as u32 * source.width()) / (2 * d) as u32;
                            let py = ((2 * y + 1) as u32 * source.height()) / (2 * e) as u32;
                            let pixel = source.get_pixel(px, py);
                            if pixel[3] > 0 {
                                draw(target, b + x, c + y, *pixel);
                            }
                        }
                    }
                    return Ok(());
                }
                let zoom = if op == 21 { d.clamp(1, 6) } else { 1 };
                self.effort((source.width() * source.height()) as usize * (zoom * zoom) as usize)?;
                let target = self.brush()?;
                if op == 19 {
                    for y in 0..e.min(96) {
                        for x in 0..d.min(96) {
                            if let Some(pixel) =
                                source.get_pixel_checked((b + x) as u32, (c + y) as u32)
                                && pixel[3] > 0
                            {
                                draw(target, f + x, g + y, *pixel);
                            }
                        }
                    }
                    return Ok(());
                }
                for (x, y, rgba) in source.enumerate_pixels() {
                    if rgba[3] > 0 {
                        let dx = if op == 14 && d > 0 {
                            source.width() - 1 - x
                        } else {
                            x
                        };
                        for j in 0..zoom {
                            for i in 0..zoom {
                                draw(
                                    target,
                                    b + (dx as i32) * zoom + i,
                                    c + (y as i32) * zoom + j,
                                    *rgba,
                                );
                            }
                        }
                    }
                }
            }
            15 => {
                if a.unsigned_abs() > 256 || b.unsigned_abs() > 256 || word.len() > 384 {
                    return Err("点阵色行太长或越界".into());
                }
                self.effort(word.len())?;
                let strict = self.strict;
                let canvas = self.brush()?;
                for (i, ch) in word.chars().enumerate() {
                    if let Some(k) = tint(ch.to_ascii_uppercase()) {
                        let x = a + i as i32;
                        if strict && (x as u32 >= canvas.width() || b as u32 >= canvas.height()) {
                            return Err(format!(
                                "row(x,y,点阵) 中的 ({x},{b}) 超过 {}×{} 画布，横条须改 y，斜纹可用 hatch。",
                                canvas.width(),
                                canvas.height()
                            ));
                        }
                        draw(canvas, x, b, color(k))
                    }
                }
            }
            20 => {
                let image = self.brush()?;
                let cost = (image.width() * image.height()) as usize;
                let from = color(a);
                let to = color(b);
                let tol = c.clamp(0, 255) as u8;
                for p in image.pixels_mut() {
                    if p[3] != 0 && (0..3).all(|i| from[i].abs_diff(p[i]) <= tol) {
                        *p = to;
                    }
                }
                self.effort(cost)?;
            }
            23 => {
                let k = col(a, b)?;
                // Older scripts use hop(actor_x(i), actor_z(i)) in action().
                // Resolve a tapped actor before the prop directly below it.
                if let Some(key) = self.world.tapped
                    && self.world.players.get(&key).is_some_and(|(p, _)| *p / 32 == k as i32)
                {
                    self.emit(Effect::num("leap", key * 32 + c.clamp(1, 15)));
                } else if self.can_touch(k, false) {
                    self.emit(Effect::num("jump", k as i32 * 32 + c.clamp(1, 15)));
                }
            }
            24 => {
                let k = col(a, b)?;
                if self.can_touch(k, false) {
                    self.upsert("scale", k, k as i32 * 1024 + c.clamp(20, 600));
                }
            }
            31 => {
                if self.mode != 0 || self.gift.is_some() {
                    return Err("每件作品只能在 build 里送出一件工具".into());
                }
                let picture = self.world.physical(a);
                if !(1..=MAX_ART).contains(&a)
                    || !(self.world.stamps.contains_key(&picture) || self.canvases.contains_key(&a))
                {
                    return Err(format!("工具图标 {a} 不在画册里，先画好或用现有原画"));
                }
                let name = word
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(9)
                    .collect::<String>();
                if name.is_empty() {
                    return Err("请给新工具取个名字".into());
                }
                if !(0..=8).contains(&b) {
                    return Err("工具的范围提示半径为 0..8 格。".into());
                }
                self.gift = Some(Gift {
                    name,
                    picture,
                    radius: b,
                });
            }
            30 => {
                if !(0..32).contains(&a) {
                    return Err("每件作品各有 0 到 31 号角色".into());
                }
                let pos =
                    index(b, c, d).ok_or_else(|| format!("角色 {a} 的位置 ({b},{c},{d}) 越界"))?;
                let real = self.world.physical(e);
                if e < 1
                    || e > MAX_ART
                    || (!self.world.stamps.contains_key(&real) && !self.canvases.contains_key(&e))
                {
                    return Err(format!("角色 {a} 的图像 {e} 不在画册里"));
                }
                let outfit = real + f.clamp(20, 600) * 1024 + (g.clamp(0, 9000) / 10) * 1048576;
                self.emit(Effect::new(
                    "actor",
                    pos as i32 * 32 + a,
                    outfit.to_string(),
                ));
            }
            26 => {
                if !(0..32).contains(&a) {
                    return Err("角色编号应为 0 到 31".into());
                }
                self.emit(Effect::num("retire", a));
            }
            27 => self.label("score", a.clamp(0, 9999) * 10000 + b.clamp(0, 9999), word)?,
            28 => {
                let pos = index(a, b, c).ok_or("对白位置越界")?;
                self.label("bubble", pos as i32, word)?;
            }
            29 => {
                if self.output.iter().filter(|e| e.k == "chime").count() < 3 {
                    self.emit(Effect::num("chime", a.clamp(1, 7)));
                }
            }
            17 => {
                let k = col(a, b)?;
                if self.can_touch(k, false) {
                    self.label("note", k as i32, word)?;
                }
            }
            37 => {
                let k = col(a, b)?;
                self.upsert("visit", 0, k as i32 * 256 + c.clamp(1, 60) * 4);
            }
            38 => self.choose_material(word, a, b)?,
            39 => {
                if !(2..=96).contains(&b) || !(1..b).contains(&c) {
                    return Err("斜纹间距需要 2..96，线宽至少为 1 且小于间距".into());
                }
                let image = self.brush()?;
                let cost = (image.width() * image.height()) as usize;
                for (x, y, p) in image.enumerate_pixels_mut() {
                    let v = x as i32 + if d == 0 { y as i32 } else { -(y as i32) };
                    if p[3] > 0 && v.rem_euclid(b) < c {
                        *p = color(a);
                    }
                }
                self.effort(cost)?;
            }
            40..=42 => self.area_tool([op, a, b, c, d, e, f, g])?,
            43 => self.develop(word)?,
            44 => self.art_line(a, word)?,
            45 => self.polygon(a, b, word)?,
            46 => self.oval([a, b, c, d, e, f])?,
            47 => self.outline(a)?,
            48 => {
                if !(0..32).contains(&a) || !self.world.players.contains_key(&a) {
                    return Err("hop_actor 要用这件作品里已经出场的角色编号。".into());
                }
                self.emit(Effect::num("leap", a * 32 + b.clamp(1, 15)));
            }
            34 => self.fixed_prop(a, b, c, d, e)?,
            35 => {
                let pos = index(a, b, c).ok_or("陈列灯坐标越界")?;
                if self.can_alter(pos, true) {
                    self.upsert(
                        "beam",
                        pos,
                        pos as i32 * 256
                            + if e > 0 {
                                d.clamp(0, 15) * 16 + e.min(15)
                            } else {
                                0
                            },
                    );
                }
            }
            36 => {
                let pos = index(a, b, c).ok_or("铭牌坐标越界")?;
                if self.world.fixtures.contains_key(&pos) && self.can_alter(pos, false) {
                    self.label("plaque", pos as i32, word)?;
                }
            }
            32 => {
                self.overwrite = a > 0;
            }
            33 => {
                // 用点阵原件的明度选择新色带，保留墨线、透明度和纸白高光。
                let base = color(a);
                let image = self.brush()?;
                let cost = (image.width() * image.height()) as usize;
                for px in image.pixels_mut() {
                    if px[3] == 0 {
                        continue;
                    }
                    let y = (i32::from(px[0]) * 3 + i32::from(px[1]) * 6 + i32::from(px[2])) / 10;
                    if y < 49 || y > 246 {
                        continue;
                    }
                    for i in 0..3 {
                        let middle = i32::from(base[i]);
                        let dark = [22, 34, 56][i];
                        px[i] = if y < 158 {
                            (dark + (middle - dark) * (y - 36) / 122).clamp(0, 255) as u8
                        } else {
                            (middle + (255 - middle) * (y - 158) / 94).min(255) as u8
                        };
                    }
                }
                self.effort(cost)?;
            }
            18 => self.interval = Some(a.clamp(1, 240)),
            _ => return Err("无此工具".into()),
        }
        Ok(())
    }
}
fn check_tile(img: &RgbaImage) -> Result<(), String> {
    if img.pixels().any(|p| p[3] < 250) {
        Err("砖面有透明孔，请先用 tile_art(id,原材料编号,是否侧面) 铺满底色，再叠加小图案。".into())
    } else {
        Ok(())
    }
}
fn ints<const N: usize>(args: &[V]) -> Option<[i32; N]> {
    if args.len() < N {
        return None;
    }
    let mut out = [0; N];
    for n in 0..N {
        if let V::Int(i) = args[n] {
            out[n] = i32::try_from(i).ok()?;
        } else {
            return None;
        }
    }
    Some(out)
}
pub fn ink(args: &[V]) -> Option<V> {
    let args8 = ints::<8>(args)?;
    let V::Text(word) = args.get(8)? else {
        return None;
    };
    FIELD.with_borrow_mut(|scene| {
        if scene.fault.is_some() {
            return None;
        }
        if let Err(error) = scene.op(args8, word) {
            scene.fault = Some(error);
            None
        } else {
            Some(V::Unit)
        }
    })
}
pub fn read_cell(args: &[V]) -> Option<V> {
    let [op, x, y, z] = ints::<4>(args)?;
    Some(V::Int(FIELD.with_borrow_mut(|scene| {
        if op == 27 {
            return scene.mode;
        }
        if op == 88 {
            return scene.newest;
        }
        if op == 92 {
            return if scene.mode == 5 { scene.world.pad } else { 0 };
        }
        if op == 91 {
            return scene.active;
        }
        if (63..=67).contains(&op) {
            return scene
                .world
                .brush
                .get(scene.stroke)
                .map_or(0, |s| s[(op - 63) as usize]);
        }
        if op == 68 {
            return scene.stroke as i32;
        }
        if op == 69 {
            return scene.world.brush.len() as i32;
        }
        if op == 25 {
            // 整稿重做先依次拿回这件作品自己的画布。其它作品的绑定永远不能被占用。
            // 点击、定时器与画笔运行时则只分配新图号。
            if scene.mode == 0
                && let Some(&key) = scene
                    .world
                    .bindings
                    .keys()
                    .find(|k| !scene.canvases.contains_key(k))
            {
                return key;
            }
            return (256..512)
                .find(|n| {
                    !scene.canvases.contains_key(n)
                        && !scene.world.stamps.contains_key(&scene.world.physical(*n))
                })
                .unwrap_or(-1) as i32;
        }
        if (op == 23 || op == 24)
            && let Some(pic) = scene.canvases.get(&x)
        {
            return (if op == 23 { pic.width() } else { pic.height() }) as i32;
        }
        let value = scene.world.read(op, x, y, z);
        if scene.verifying && matches!(op, 0..=2 | 21 | 26 | 72 | 73) {
            scene.measured = Some([op, x, y, z, value]);
        }
        value
    }) as i128))
}
pub fn roll(args: &[V]) -> Option<V> {
    let [n] = ints::<1>(args)?;
    Some(V::Int(FIELD.with_borrow_mut(|s| {
        s.world.seed = s.world.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((s.world.seed >> 3) % n.max(1) as u32) as i128
    })))
}

#[cfg(test)]
mod face_tests {
    use super::*;
    #[test]
    fn hat_uses_opaque_pixels_and_artist_guides() {
        let mut scene = Scene {
            active: 256,
            ..Default::default()
        };
        scene.world.portraits.insert(133, [9, 10, 19, 13]);
        scene.world.hats.push(131);
        let animal = RgbaImage::new(28, 31);
        let crown = RgbaImage::from_pixel(21, 17, Rgba([253, 229, 104, 255]));
        scene
            .check_face(133, &animal, [1, 2, 28, 31], false)
            .unwrap();
        assert!(
            scene
                .check_face(131, &crown, [5, 0, 21, 17], false)
                .unwrap_err()
                .contains("遮住了")
        );
        assert!(
            scene
                .check_face(131, &crown, [5, -9, 21, 17], false)
                .is_ok()
        );
        assert!(
            scene
                .check_face(131, &RgbaImage::new(21, 17), [5, 0, 21, 17], false)
                .is_ok()
        );
        scene.active = 257;
        assert!(scene.check_face(131, &crown, [5, 0, 21, 17], false).is_ok());
    }
}
