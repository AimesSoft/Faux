//! A rebuild gets its own pre-build terrain. Keep the player's version in the
//! live board, compare it to the last delivery, then emit only the difference.
//! A separate opt-in revise() can work on live ECS and actors instead.
use super::*;
use base64::prelude::*;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::collections::{BTreeMap, BTreeSet};

const HISTORY_LIMIT: usize = 2_000_000;
const CORRUPT: &str = "原稿的施工底图不完整。可以撤销，或把原稿另存为新作品。";
#[derive(Serialize, Deserialize, Default)]
struct Column {
    base: [u8; 32],
    plan: [u8; 32],
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy, PartialOrd, Ord)]
enum Target {
    Object(usize),
    Lamp(usize),
    Shelf(usize),
    Beam(usize),
}
impl Target {
    fn key(e: &Effect) -> Option<Self> {
        let n = usize::try_from(e.v).ok()?;
        Some(match e.k.as_str() {
            "prop" => Self::Object(n / 65536),
            "lamp" => Self::Lamp(n / 256),
            "shelf" => Self::Shelf(n / 512),
            "beam" => Self::Beam(n / 256),
            _ => return None,
        })
    }
    fn related(e: &Effect) -> Option<Self> {
        let n = usize::try_from(e.v).ok()?;
        Some(match e.k.as_str() {
            "note" => Self::Object(n),
            "scale" => Self::Object(n / 1024),
            "plaque" => Self::Shelf(n),
            "fscale" => Self::Shelf(n / 1024),
            _ => return Self::key(e),
        })
    }
    fn valid(self) -> bool {
        match self {
            Self::Object(k) | Self::Lamp(k) => k < AREA,
            Self::Shelf(p) | Self::Beam(p) => p < SIZE,
        }
    }
    fn clear(self) -> Effect {
        match self {
            Self::Object(k) => Effect::num("prop", k as i32 * 65536),
            Self::Lamp(k) => Effect::num("lamp", k as i32 * 256),
            Self::Shelf(p) => Effect::num("shelf", p as i32 * 512),
            Self::Beam(p) => Effect::num("beam", p as i32 * 256),
        }
    }
    fn get(self, b: &Board) -> (i32, i32) {
        match self {
            Self::Object(k) => (b.items[k], *b.owners.get(&k).unwrap_or(&0)),
            Self::Lamp(k) => (b.lamps[k], *b.lighting.get(&k).unwrap_or(&0)),
            Self::Shelf(p) | Self::Beam(p) => {
                let i = usize::from(matches!(self, Self::Beam(_)));
                b.fixtures.get(&p).map_or((0, 0), |a| (a[i], a[i + 2]))
            }
        }
    }
}
// Names and scripts do not belong in the ledger. It contains only material
// numbers and addresses. Decode it as untrusted data on every load.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Ledger {
    columns: BTreeMap<usize, Column>,
    fixtures: Vec<(Target, bool)>,
}
impl Ledger {
    pub fn decode(text: &str) -> Result<Self, String> {
        if text.is_empty() {
            return Ok(Self::default());
        }
        if text.len() > HISTORY_LIMIT {
            return Err(CORRUPT.into());
        }
        let bytes = BASE64_STANDARD
            .decode(text.strip_prefix("1.").ok_or(CORRUPT)?)
            .map_err(|_| CORRUPT)?;
        let mut raw = vec![];
        ZlibDecoder::new(&bytes[..])
            .take(8_000_001)
            .read_to_end(&mut raw)
            .map_err(|_| CORRUPT)?;
        if raw.len() > 8_000_000 {
            return Err(CORRUPT.into());
        }
        let s: Self = serde_json::from_slice(&raw).map_err(|_| CORRUPT)?;
        if s.columns.len() > AREA
            || s.columns
                .iter()
                .any(|(&k, c)| k >= AREA || c.base.iter().chain(&c.plan).any(|&v| v >= 128))
            || s.fixtures.len() > 2 * (SIZE + AREA)
            || s.fixtures.iter().any(|(p, _)| !p.valid())
        {
            return Err(CORRUPT.into());
        }
        Ok(s)
    }
    fn encode(&self) -> Result<String, String> {
        if self.columns.is_empty() && self.fixtures.is_empty() {
            return Ok(String::new());
        }
        let mut encoder = ZlibEncoder::new(vec![], Compression::fast());
        serde_json::to_writer(&mut encoder, self).map_err(|_| "施工底图记录失败")?;
        let mut out = "1.".to_owned();
        BASE64_STANDARD.encode_string(encoder.finish().map_err(|_| "施工底图记录失败")?, &mut out);
        if out.len() > HISTORY_LIMIT {
            return Err("施工底图太大，请把工程拆成两份。".into());
        }
        Ok(out)
    }
    pub fn prepare(&self, b: &mut Board) {
        for (&k, col) in &self.columns {
            b.matter[k * 32..k * 32 + 32].copy_from_slice(&col.base);
        }
        for &(key, _) in &self.fixtures {
            if key.get(b).1 == b.maker {
                b.apply(&key.clear());
            }
        }
    }
    pub fn combine(&self, live: &Board, work: &mut Work) -> Result<(String, usize), String> {
        let mut plan = Self::default();
        let mut keep = BTreeSet::new();
        let mut occupied = BTreeMap::new();
        let mut prior = BTreeSet::new();
        let mut touched = BTreeSet::new();
        for &(key, existed) in &self.fixtures {
            let (v, owner) = key.get(live);
            prior.insert(key);
            if owner != live.maker && (v != 0 || existed) {
                keep.insert(key);
                occupied.insert(key, existed);
            }
        }
        let mut blocked = BTreeSet::new();
        let mut written = vec![false; SIZE];
        let mut real = live.matter.clone();
        for (&k, prev) in &self.columns {
            let start = k * 32;
            for j in 0..32 {
                if real[start + j] != prev.plan[j] {
                    blocked.insert(start + j);
                }
            }
            plan.columns.insert(
                k,
                Column {
                    base: prev.base,
                    plan: prev.base,
                },
            );
        }
        let mut saved = BTreeSet::new();
        work.effects.retain(|e| {
            if e.k == "cell" {
                let (pos, desired) = unpack_cell(e.v);
                let k = pos / 32;
                let c = plan.columns.entry(k).or_insert_with(|| {
                    let base = std::array::from_fn(|j| live.matter[k * 32 + j]);
                    Column { base, plan: base }
                });
                c.plan[pos % 32] = desired;
                written[pos] = true;
                if blocked.contains(&pos) {
                    if real[pos] != desired {
                        saved.insert(pos);
                    }
                    return false;
                }
                if real[pos] == desired {
                    return false;
                }
                real[pos] = desired;
            } else if let Some(key) = Target::related(e) {
                if keep.contains(&key) {
                    return false;
                }
                if Target::key(e).is_some() {
                    touched.insert(key);
                    occupied.insert(key, e.v != key.clear().v);
                }
            }
            true
        });
        // A window or a floor omitted from the replacement goes back to what
        // stood there before. A later hand edit or another work has priority.
        let mut retire = Vec::new();
        for (&k, c) in &plan.columns {
            for j in 0..32 {
                let pos = k * 32 + j;
                if written[pos] || real[pos] == c.plan[j] {
                    continue;
                }
                if blocked.contains(&pos) {
                    saved.insert(pos);
                    continue;
                }
                retire.push(Effect::num("cell", pack_cell(pos, i32::from(c.plan[j]))));
            }
        }
        for key in prior.difference(&touched) {
            if key.get(live).1 == live.maker {
                retire.push(key.clear());
            }
        }
        plan.columns.retain(|&k, c| {
            c.plan != c.base || blocked.range(k * 32..k * 32 + 32).next().is_some()
        });
        plan.fixtures = occupied.into_iter().collect();
        if retire.len() + work.effects.len() > 85000 {
            return Err("新旧工程的差异过大，请拆分修改。".into());
        }
        if !retire.is_empty() {
            retire.append(&mut work.effects);
            work.effects = retire;
        }
        // Respect liquid while merging, but do not count transient runoff in a
        // natural cavity as something the player placed. A source still counts.
        let saved_count = saved
            .into_iter()
            .filter(|&pos| {
                !matches!(live.matter[pos], 25 | 26)
                    || live.runoff.get(&pos).is_none_or(|&flow| flow == 8)
            })
            .count();
        Ok((plan.encode()?, saved_count + keep.len()))
    }
}
#[cfg(test)]
#[test]
fn runoff_does_not_inflate_the_number_of_edits() {
    let mut now = Board::default();
    let mut ledger = Ledger::default();
    ledger.columns.insert(0, Column::default());
    now.matter[..4].copy_from_slice(&[25, 25, 26, 31]);
    now.runoff.insert(0, 5);
    now.runoff.insert(1, 8);
    now.runoff.insert(2, 9);
    let mut work = Work::default();
    assert_eq!(ledger.combine(&now, &mut work).unwrap().1, 2);
    assert!(work.effects.is_empty());
}
pub fn has_revise(code: &str) -> bool {
    faux::lexer::lex(code).is_ok_and(|list|list.windows(2).any(|t|
        matches!((&t[0].tok,&t[1].tok),(Tok::Ident(f),Tok::Ident(name)) if f=="fn" && name=="revise")))
}
