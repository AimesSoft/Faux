//! Export only a small public interface, not arbitrary resources or save files.
//! The renderer and the language host never share a live reference with a worker.
use super::*;
use faux::code::Value as V;
use faux_vm::save::{EncodedValue as E, SavedResource};
use std::collections::BTreeMap;

#[derive(Default, Clone)]
pub struct Piece {
    pub id: usize,
    pub title: String,
    pub source: String,
    pub state: String,
    pub focus: i32,
    pub footing: Option<Foundation>,
    pub area: Option<[i32; 4]>,
    pub gift: Option<Gift>,
    pub active: bool,
    pub tick: i32,
    pub notes: String,
    pub ledger: String,
    pub interval: i32,
}
#[derive(Default, Clone)]
pub struct Project {
    pub board: Board,
    pub pieces: Vec<Piece>,
    pub palette: Vec<(i32, i32, i32)>,
    pub actors: Vec<(i32, i32, i32)>,
    pub tapped: i32,
    pub conversation: Vec<String>,
    pub(super) unfinished: Option<agent::Rework>,
    pub latest: usize,
    pub focus: i32,
    pub mark: i32,
    pub target: i32,
    pub region: Option<[i32; 4]>,
    pub selection: Vec<i32>,
    pub hand_log: Vec<[i32; 6]>,
    pub brush: Vec<[i32; 5]>,
    pub brush_slot: i32,
    pub offsets: Vec<usize>,
}
#[derive(Clone, Copy)]
enum Scalar<'a> {
    Local(&'a V),
    Frozen(&'a E),
    Void,
}
impl<'a> Scalar<'a> {
    fn number(self) -> i64 {
        match self {
            Self::Local(V::Int(x)) => *x as i64,
            Self::Frozen(E::Int(s)) => s.parse().unwrap_or(0),
            Self::Local(V::Bool(b)) | Self::Frozen(E::Bool(b)) => i64::from(*b),
            _ => 0,
        }
    }
    fn text(self) -> &'a str {
        match self {
            Self::Local(V::Text(x)) | Self::Frozen(E::Text(x)) => x.as_str(),
            _ => "",
        }
    }
    fn len(self) -> usize {
        match self {
            Self::Local(V::Array(_, items)) => items.len(),
            Self::Frozen(E::Array { items, .. }) => items.len(),
            _ => 0,
        }
    }
    fn at(self, n: usize) -> Self {
        match self {
            Self::Local(V::Array(_, a)) => a.get(n).map(|e| Self::Local(&e.1)),
            Self::Frozen(E::Array { items: a, .. }) => a.get(n).map(|e| Self::Frozen(&e.1)),
            _ => None,
        }
        .unwrap_or(Self::Void)
    }
}
type Fields<'a> = BTreeMap<(&'a str, &'a str), Scalar<'a>>;
fn api(s: &str) -> bool {
    matches!(
        s,
        "vox"
            | "weather"
            | "atelier"
            | "streams"
            | "section"
            | "parcel"
            | "gifts"
            | "makers"
            | "fixtures"
            | "signs"
            | "squall"
            | "editions"
            | "masonry"
            | "inspection"
            | "relay"
    )
}
fn key(s: &str) -> &str {
    s.rsplit('.').next().unwrap_or(s)
}

impl Piece {
    pub fn anchor(&self, board: &mut Board) {
        if !(0..AREA as i32).contains(&self.focus) {
            return;
        }
        board.focus = [self.focus / 48 - 24, self.focus % 48 - 24];
        board.footing = self.footing.unwrap_or_else(|| Foundation {
            y: board.top(self.focus as usize),
            ..Foundation::default()
        });
        board.assign_plot(self.area);
    }
}
impl Project {
    pub fn players(&self, slot: i32) -> BTreeMap<i32, (i32, i32)> {
        self.actors
            .iter()
            .filter(|(key, _, _)| *key / 32 == slot)
            .map(|&(key, pos, dress)| (key % 32, (pos, dress)))
            .collect()
    }
    pub fn surround(&mut self, slot: i32) {
        self.board.neighbours = self
            .actors
            .iter()
            .filter(|(id, _, _)| *id / 32 != slot)
            .map(|&(_, pos, dress)| {
                let (x, y, z) = coords(pos as usize);
                [x, y, z, dress % 1024]
            })
            .collect();
    }
    pub fn bindings(&self, slot: i32) -> BTreeMap<i32, i32> {
        self.palette
            .iter()
            .filter(|(n, _, _)| *n == slot)
            .map(|&(_, key, id)| (key, id))
            .collect()
    }
    pub fn from_session(s: &Session) -> Result<Self, String> {
        let mut data = Fields::new();
        for (_, name, _) in &s.code().resources {
            let resource = key(name);
            if api(resource)
                && let Some(V::Record(id, items)) = s.resource(name)
                && let Some(desc) = s.code().records.get(id)
            {
                for (field, item) in desc.fields.iter().zip(items) {
                    data.insert((resource, field), Scalar::Local(item));
                }
            }
        }
        Self::from_fields(data)
    }
    pub fn from_vm(snapshot: &[SavedResource]) -> Result<Self, String> {
        let mut data = Fields::new();
        for entry in snapshot {
            let resource = key(&entry.name);
            if api(resource)
                && let E::Record { fields, .. } = &entry.value
            {
                for (field, item) in fields {
                    data.insert((resource, field), Scalar::Frozen(item));
                }
            }
        }
        Self::from_fields(data)
    }
    fn from_fields(data: Fields<'_>) -> Result<Self, String> {
        let field = |key: &str, name: &str| data.get(&(key, name)).copied().unwrap_or(Scalar::Void);
        let blocks = field("vox", "layers");
        let depth = field("vox", "depth");
        let items = field("vox", "props");
        let lamps = field("vox", "glows");
        if blocks.len() != AREA * 4
            || depth.len() != AREA
            || items.len() != AREA
            || lamps.len() != AREA
        {
            return Err("当前场景没有完整的岛屿数据".into());
        }
        let mut p = Self::default();
        let b = &mut p.board;
        let count = field("masonry", "count").number();
        if !(0..=64).contains(&count) {
            return Err("自制材料表已满或损坏。".into());
        }
        for i in 0..count as usize {
            let part = |key: &str| field("masonry", key).at(i);
            b.masonry.insert(
                64 + i as i32,
                Material {
                    name: part("names").text().into(),
                    top: part("fronts").number() as i32,
                    side: part("sides").number() as i32,
                    maker: part("makers").number() as i32,
                },
            );
        }
        let names = field("atelier", "notes");
        let zoom = field("atelier", "zoom");
        for k in 0..AREA {
            let name = names.at(k).text();
            if !name.is_empty() {
                b.labels.insert(k, name.chars().take(90).collect());
            }
            let size = zoom.at(k).number() as i32;
            if size > 0 {
                b.scales.insert(k, size.clamp(20, 600));
            }
            for group in 0..4 {
                let row = blocks.at(k * 4 + group).number() as u64;
                for i in 0..8 {
                    b.matter[k * 32 + group * 8 + i] =
                        (((row >> (6 * i)) & 63) + 64 * ((row >> (48 + i)) & 1)) as u8
                }
            }
            b.wet[k] = u8::from(depth.at(k).number() > 0);
            b.items[k] = items.at(k).number() as i32;
            b.lamps[k] = lamps.at(k).number() as i32;
            if b.items[k] != 0 {
                let m = field("atelier", "owner").at(k).number() as i32;
                if (1..=128).contains(&m) {
                    b.owners.insert(k, m);
                }
            }
            if b.lamps[k] % 16 > 0 {
                let m = field("makers", "lamps").at(k).number() as i32;
                if (1..=128).contains(&m) {
                    b.lighting.insert(k, m);
                }
            } else {
                b.lamps[k] = 0;
            }
        }
        let sign = |key: &str| field("signs", key).number() as i32;
        let footprint = sign("print");
        let (fx, fy, fz) = if (1..=SIZE as i32).contains(&footprint) {
            coords((footprint - 1) as usize)
        } else {
            (88, 88, 88)
        };
        let here = sign("here");
        let (ax, az) = if (1..=AREA as i32).contains(&here) {
            ((here - 1) / 48 - 24, (here - 1) % 48 - 24)
        } else {
            (1, 5)
        };
        b.signs = [
            sign("snow").clamp(0, 100),
            field("squall", "strike").number() as i32,
            sign("echo"),
            sign("steps"),
            fx,
            fy,
            fz,
            ax,
            az,
            sign("air"),
        ];
        let positions = field("fixtures", "pos");
        let entries =
            ["ids", "power", "maker", "keeper", "scale"].map(|key| field("fixtures", key));
        if positions.len() > SIZE || entries.iter().any(|row| row.len() != positions.len()) {
            return Err("地下摆件表不完整".into());
        }
        for i in 0..positions.len() {
            let pos = positions.at(i).number() as usize;
            if pos >= SIZE {
                continue;
            }
            let label = field("fixtures", "labels").at(i).text();
            if !label.is_empty() {
                b.labels
                    .insert(AREA + pos, label.chars().take(90).collect());
            }
            let record = entries.map(|a| a.at(i).number() as i32);
            if record[0] != 0 || record[1] != 0 {
                b.fixtures.insert(pos, record);
            }
        }
        if field("streams", "volume").number() > 0 {
            let pressure = field("streams", "weights");
            for k in 0..AREA {
                for group in 0..3 {
                    let digits = pressure.at(k * 3 + group).number() as u64;
                    if digits == 0 {
                        continue;
                    }
                    for offset in 0..12 {
                        let y = group * 12 + offset;
                        let flow = ((digits >> (4 * offset)) & 15) as u8;
                        if y < 32 && flow > 0 {
                            b.runoff.insert(k * 32 + y, flow);
                        }
                    }
                }
            }
        }
        let sky = field("weather", "rule");
        for (i, v) in b.sky.iter_mut().enumerate() {
            *v = sky.at(i).number() as i32
        }
        b.sky[2] = field("vox", "sea").number() as i32;
        let exchange = |name: &str| field("atelier", name);
        let get = |name: &str| exchange(name).number() as i32;
        let arr = |name: &str, i: usize| exchange(name).at(i);
        let coord = |k: i32| [k / 48 - 24, k % 48 - 24];
        b.minute = get("minute").clamp(0, 59);
        b.day = field("weather", "day").number().max(1) as i32;
        let hand = get("hand");
        if (1..=147456).contains(&hand) {
            let p = hand - 1;
            let [x, z] = coord(p / 64);
            b.hand = Some([x, p % 64 - 9, z]);
        }
        let batch = field("gifts", "batch");
        p.brush_slot = field("gifts", "sent").number() as i32 - 1;
        for i in 0..batch.len().min(128) {
            let n = batch.at(i).number();
            if (0..(SIZE as i64) * 8).contains(&n) {
                let (x, y, z) = coords(n as usize / 8);
                p.brush.push([x, y, z, (n % 4) as i32, (n % 8 / 4) as i32]);
            }
        }
        let total = get("edit_serial").max(0) as usize;
        let base = total.saturating_sub(256);
        for n in base..total {
            let spot = arr("edit_pos", n % 256).number() as i32;
            let data = arr("edit_value", n % 256).number() as i32;
            let [x, z] = coord(spot / 64);
            p.hand_log.push([
                x,
                spot % 64 - 9,
                z,
                data / 1048576,
                data / 1024 % 1024,
                data % 1024,
            ]);
        }
        p.offsets = (0..128)
            .map(|i| (arr("seen", i).number().max(0) as usize).clamp(base, total) - base)
            .collect();
        p.focus = get("focus");
        if !(0..2304).contains(&p.focus) {
            p.focus = 1176;
        }
        p.mark = get("mark");
        p.target = get("target");
        b.focus = coord(p.focus);
        let cap = if field("section", "enabled").number() > 0 {
            (field("section", "cap").number() as i32).clamp(-8, 23)
        } else {
            23
        };
        let pin = |s: &str| field("parcel", s).number() as i32;
        let exact = p.mark == p.focus && pin("cell_id") == p.focus + 1 && pin("cut") == cap;
        let mut footing = Foundation {
            cap,
            y: b.surface_at(p.focus as usize, cap),
            face: 0,
        };
        if exact {
            footing.y = pin("height").clamp(-9, cap);
            footing.face = pin("side").clamp(0, 3);
        }
        b.footing = footing;
        if p.mark == p.focus {
            let [x, z] = b.focus;
            let role = pin("role");
            let actor = if exact && (1..=4096).contains(&role) {
                Some(role - 1)
            } else {
                None
            };
            let picture = if exact {
                pin("picture").clamp(0, 511)
            } else {
                0
            };
            b.pin = Some(Pin {
                point: [x, footing.y, z],
                face: footing.face,
                picture,
                actor,
            });
        }
        b.seed = (get("seed") as u32).max(1);
        b.tick = get("turn");
        let rect = get("corner");
        if (0..2304).contains(&rect) && get("area") != 0 {
            let [x, z] = coord(rect);
            let [x2, z2] = b.focus;
            p.region = Some([x.min(x2), z.min(z2), x.max(x2), z.max(z2)]);
        }
        let marked = exchange("selection");
        for j in 0..marked.len().min(512) {
            p.selection.push(marked.at(j).number() as i32);
        }
        if p.selection.is_empty()
            && let Some([x0, z0, x1, z1]) = p.region
        {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    p.selection.push((x + 24) * 48 + z + 24);
                }
            }
        }
        b.area = p.region;
        b.selection = p.selection.clone();
        for i in 0..256 {
            let uri = arr("art", i).text();
            if !uri.is_empty() && uri.len() < 60000 {
                b.stamps.insert(256 + i as i32, uri.to_owned());
                let owner = arr("art_owner", i).number() as i32;
                let local = arr("art_local", i).number() as i32;
                if owner > 0 && (256..512).contains(&local) {
                    p.palette.push((owner - 1, local, 256 + i as i32));
                }
            }
        }
        for i in 0..512 {
            let v = arr("values", i).number() as i32;
            if v != 0 {
                b.values.insert(i as i32, v);
            }
        }
        p.latest = get("latest").max(0) as usize;
        for i in 0..exchange("sources").len().min(128) {
            let source = arr("sources", i).text();
            if source.is_empty() {
                continue;
            }
            p.pieces.push(Piece {
                id: i,
                title: arr("titles", i).text().to_owned(),
                source: source.to_owned(),
                state: arr("states", i).text().to_owned(),
                ledger: field("editions", "ledgers").at(i).text().to_owned(),
                interval: (arr("periods", i).number() as i32).clamp(0, 960),
                active: arr("enabled", i).number() > 0,
                gift: {
                    let name = field("gifts", "labels").at(i).text();
                    (!name.is_empty()).then(|| Gift {
                        name: name.chars().take(9).collect(),
                        picture: field("gifts", "icons").at(i).number() as i32,
                        radius: field("inspection", "frames").at(i).number().clamp(0, 8) as i32,
                    })
                },
                footing: Foundation::decode(field("parcel", "levels").at(i).number() as i32),
                area: plot_rect(field("parcel", "plots").at(i).number() as i32),
                tick: arr("ages", i).number() as i32,
                focus: arr("anchors", i).number() as i32,
                notes: arr("briefs", i).text().to_owned(),
            });
        }
        let contact = get("contact_role");
        p.tapped = contact.max(0) - 1;
        if (-33..=-1).contains(&contact) {
            b.touch_y = Some(-contact - 10);
        }
        let keys = exchange("roles");
        for n in 0..keys.len().min(4096) {
            let id = keys.at(n).number() as usize;
            if id >= 4096 {
                continue;
            }
            let pos = arr("role_pos", id).number() as i32;
            let dress = arr("role_pic", id).number() as i32;
            if (0..SIZE as i32).contains(&pos) && dress > 0 {
                p.actors.push((id as i32, pos, dress));
            }
        }
        let letters = exchange("logbook");
        for i in letters.len().saturating_sub(10)..letters.len() {
            p.conversation
                .push(letters.at(i).text().chars().take(240).collect());
        }
        let source = exchange("unfinished").text();
        let paper = field("relay", "failure").text();
        p.unfinished = agent::Rework::recover(source, get("pending_slot"), paper, &p.pieces);
        if !source.is_empty() && paper.is_empty() {
            // 旧版只有源码和往来记录。已归档或不存在的槽位一律作为新作品。
            let old = get("pending_slot");
            let slot = if p.pieces.iter().any(|part| part.id as i32 == old) {
                old
            } else {
                -1
            };
            for pair in p.conversation.windows(2).rev() {
                if let Some(reason) = pair[1].strip_prefix("艾莉丝：试做没通过，岛还是原样。")
                    && let Some(ask) = pair[0].strip_prefix("你：")
                {
                    let legacy =
                        agent::draft_note("未交付的试稿", ask, reason, &serde_json::Value::Null);
                    p.unfinished = agent::Rework::recover(source, slot, &legacy, &p.pieces);
                    break;
                }
            }
        }
        Ok(p)
    }
}
