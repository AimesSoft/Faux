//! Bounded, local, integer operations on closed cuboids. A mold is a
//! snapshot, so overlapping paste, cutting and stamping again are well defined.
//! A call can explicitly return its local copy as bounded Text for the author
//! to store in a resource. Only inert cells, props and lights are accepted.
use super::*;
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Region {
    min: [i32; 3],
    span: [i32; 3],
}
impl Region {
    fn new(a: [i32; 3], b: [i32; 3]) -> Result<Self, String> {
        for [x, y, z] in [a, b] {
            index(x, y, z).ok_or_else(|| {
                format!("区域角 ({x},{y},{z}) 越界。x、z 范围 -24..23，y 为 -8..23。")
            })?;
        }
        Ok(Self {
            min: std::array::from_fn(|i| a[i].min(b[i])),
            span: std::array::from_fn(|i| 1 + (a[i] - b[i]).abs()),
        })
    }
    fn volume(self) -> usize {
        self.span.into_iter().product::<i32>() as usize
    }
    fn local(self) -> impl Iterator<Item = [i32; 3]> {
        let [w, h, d] = self.span;
        (0..h).flat_map(move |j| (0..d).flat_map(move |k| (0..w).map(move |i| [i, j, k])))
    }
    fn transform(self, [x, y, z]: [i32; 3], turns: i32, mirror: bool) -> [i32; 3] {
        let [w, _, d] = self.span;
        let x = if mirror { w - 1 - x } else { x };
        match turns.rem_euclid(4) {
            1 => [d - 1 - z, y, x],
            2 => [w - 1 - x, y, d - 1 - z],
            3 => [z, y, w - 1 - x],
            _ => [x, y, z],
        }
    }
    fn corner(self, point: [i32; 3], turns: i32) -> Result<Self, String> {
        let mut size = self.span;
        if turns.rem_euclid(2) != 0 {
            size.swap(0, 2)
        }
        let end = std::array::from_fn(|i| point[i].saturating_add(size[i] - 1));
        Self::new(point, end)
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Detail {
    at: [i32; 3],
    fixed: bool,
    elevated: bool,
    pic: i32,
    light: i32,
    size: i32,
    name: String,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Pattern {
    src: Region,
    contents: bool,
    material: Vec<u8>,
    detail: Vec<Detail>,
}
const FILM_MAX: usize = 64 * 1024;
const RAW_MAX: usize = 384 * 1024;
const PREFIX: &str = "isle1.";
const INVALID: &str = "这张底片不完整，或用了这座岛上已经没有的图案。";
impl Scene {
    fn expose(&mut self) -> Result<String, String> {
        use std::io::Write;
        let Some(p) = self.pattern.as_ref() else {
            return Err("请先用 mold 取一次样。".into());
        };
        let price = p.src.volume() + p.detail.len() * 2;
        self.effort(price)?;
        let raw = serde_json::to_vec(self.pattern.as_ref().unwrap()).map_err(|_| INVALID)?;
        if raw.len() > RAW_MAX {
            return Err("样本太大，请框小一点".into());
        }
        let mut stream = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let bytes = stream
            .write_all(&raw)
            .and_then(|_| stream.finish())
            .map_err(|_| INVALID)?;
        let film = format!("{}{}", PREFIX, BASE64_STANDARD.encode(bytes));
        if film.len() > FILM_MAX {
            return Err("这张底片超过了 64 KiB，请缩小取样范围。".into());
        }
        Ok(film)
    }
    pub(super) fn develop(&mut self, film: &str) -> Result<(), String> {
        use std::io::Read;
        if film.len() > FILM_MAX {
            return Err(INVALID.into());
        }
        let bytes = BASE64_STANDARD
            .decode(film.strip_prefix(PREFIX).ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(bytes.as_slice())
            .take(RAW_MAX as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| INVALID)?;
        if raw.len() > RAW_MAX {
            return Err(INVALID.into());
        }
        self.effort(raw.len() / 8 + 1)?;
        let p: Pattern = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        let size = p.src.span;
        if !((1..=48).contains(&size[0])
            && (1..=32).contains(&size[1])
            && (1..=48).contains(&size[2]))
            || p.src.volume() != p.material.len()
            || p.detail.len() > p.material.len() * 2
            || (!p.contents && !p.detail.is_empty())
        {
            return Err(INVALID.into());
        }
        p.src.corner(p.src.min, 0)?;
        if p.material
            .iter()
            .any(|&m| m >= 64 && !self.world.masonry.contains_key(&(m as i32)))
        {
            return Err(INVALID.into());
        }
        let mut used = std::collections::BTreeSet::new();
        for part in &p.detail {
            let i = part.pic;
            if !used.insert((part.at, part.fixed))
                || (0..3).any(|d| !(0..size[d]).contains(&part.at[d]))
                || !(0..=MAX_ART).contains(&i)
                || !(0..=255).contains(&part.light)
                || !(0..=600).contains(&part.size)
                || part.name.chars().count() > 90
                || part.name.chars().any(char::is_control)
                || (i > 0
                    && !self.world.stamps.contains_key(&i)
                    && !self.canvases.contains_key(&self.world.local(i)))
            {
                return Err(INVALID.into());
            }
        }
        self.pattern = Some(p);
        Ok(())
    }
}
pub fn negative(args: &[V]) -> Option<V> {
    if !args.is_empty() {
        return None;
    }
    FIELD.with_borrow_mut(|s| {
        if s.fault.is_some() {
            return None;
        }
        match s.expose() {
            Ok(film) => Some(V::Text(film)),
            Err(e) => {
                s.fault = Some(e);
                None
            }
        }
    })
}
impl Board {
    fn detail_level(&self, k: usize) -> i32 {
        let raw = self.items[k];
        if raw >= 1024 {
            return raw / 1024 - 9;
        }
        let top = self.top(k);
        if self.wet[k] != 0 {
            top.max(self.sky[2]).clamp(-8, 23)
        } else {
            top.max(-8)
        }
    }
    fn capture(&self, src: Region, contents: bool) -> Pattern {
        let [x, y, z] = src.min;
        let [w, h, d] = src.span;
        let mut material = Vec::with_capacity(src.volume());
        let mut detail = Vec::new();
        for pos @ [dx, dy, dz] in src.local() {
            let p = index(x + dx, y + dy, z + dz).unwrap();
            // Flowing liquid is regenerated by sources, never duplicated as a new spring.
            let m = self.matter[p];
            material.push(
                if matches!(m, 25 | 26) && self.runoff.get(&p).is_some_and(|&n| n != 8) {
                    0
                } else {
                    m
                },
            );
            if contents && let Some(&[pic, light, _, _, size]) = self.fixtures.get(&p) {
                detail.push(Detail {
                    at: pos,
                    fixed: true,
                    pic,
                    light,
                    size,
                    name: self.labels.get(&(p + AREA)).cloned().unwrap_or_default(),
                    ..Default::default()
                });
            }
        }
        if contents {
            for dz in 0..d {
                for dx in 0..w {
                    let k = at(x + dx, z + dz).unwrap();
                    if self.items[k] == 0 && self.lamps[k] == 0 {
                        continue;
                    }
                    let dy = self.detail_level(k) - y;
                    if !(0..h).contains(&dy) {
                        continue;
                    }
                    detail.push(Detail {
                        at: [dx, dy, dz],
                        fixed: false,
                        elevated: self.items[k] >= 1024,
                        pic: self.items[k] % 1024,
                        light: self.lamps[k],
                        size: self.scales.get(&k).copied().unwrap_or(0),
                        name: self.labels.get(&k).cloned().unwrap_or_default(),
                    });
                }
            }
        }
        Pattern {
            src,
            contents,
            material,
            detail,
        }
    }
}
impl Scene {
    fn clear_details(&mut self, r: Region) {
        let [x, y, z] = r.min;
        let [w, h, d] = r.span;
        for dx in 0..w {
            for dz in 0..d {
                let k = at(x + dx, z + dz).unwrap();
                if (self.world.items[k] != 0 || self.world.lamps[k] != 0)
                    && (y..y + h).contains(&self.world.detail_level(k))
                {
                    if self.world.items[k] != 0 && self.can_touch(k, false) {
                        self.placed.remove(&k);
                        self.upsert("prop", k, k as i32 * 65536);
                    }
                    if self.world.lamps[k] != 0 && self.can_touch(k, true) {
                        self.upsert("lamp", k, k as i32 * 256);
                    }
                }
                if !self.world.fixtures.is_empty() {
                    for dy in 0..h {
                        let p = index(x + dx, y + dy, z + dz).unwrap();
                        let Some(&[pic, light, _, _, _]) = self.world.fixtures.get(&p) else {
                            continue;
                        };
                        if pic != 0 && self.can_alter(p, false) {
                            self.upsert("shelf", p, p as i32 * 512);
                        }
                        if light != 0 && self.can_alter(p, true) {
                            self.upsert("beam", p, p as i32 * 256);
                        }
                    }
                }
            }
        }
    }
    fn paste_detail(&mut self, [x, y, z]: [i32; 3], part: &Detail) {
        let p = index(x, y, z).unwrap();
        let k = p / 32;
        // These are already physical IDs. A foreign work can have a different
        // virtual picture using the exact same integer in its own namespace.
        if part.fixed || y < self.world.top(k) {
            if part.pic > 0 && self.can_alter(p, false) {
                self.upsert("shelf", p, p as i32 * 512 + part.pic);
                if part.size > 0 || self.seen.contains_key(&("fscale", p)) {
                    self.upsert("fscale", p, p as i32 * 1024 + part.size);
                }
                if !part.name.is_empty() {
                    self.emit(Effect::new("plaque", p as i32, part.name.clone()));
                }
            }
            if part.light > 0 && self.can_alter(p, true) {
                self.upsert("beam", p, p as i32 * 256 + part.light);
            }
        } else {
            if part.pic > 0 && self.can_touch(k, false) {
                self.placed.remove(&k);
                let raw = part.pic
                    + if part.elevated || y != self.world.detail_level(k) {
                        (y + 9) * 1024
                    } else {
                        0
                    };
                self.upsert("prop", k, k as i32 * 65536 + raw);
                self.upsert("scale", k, k as i32 * 1024 + part.size);
                self.emit(Effect::new("note", k as i32, part.name.clone()));
            }
            if part.light > 0 && self.can_touch(k, true) {
                self.upsert("lamp", k, k as i32 * 256 + part.light);
            }
        }
    }
    pub(super) fn area_tool(&mut self, [op, a, b, c, d, e, f, g]: [i32; 8]) -> Result<(), String> {
        if op == 42 {
            let pattern = self
                .pattern
                .take()
                .ok_or("先在同一个回调里用 mold 取样，再用 imprint 拓印。")?;
            let target = pattern.src.corner([a, b, c], d)?;
            self.effort(target.volume() + pattern.detail.len())?;
            let dest = |point: [i32; 3]| {
                let [x, y, z] = pattern.src.transform(point, d, e != 0);
                [x + a, y + b, z + c]
            };
            if f != 0 && pattern.contents {
                self.clear_details(target);
            }
            for (pos, &m) in pattern.src.local().zip(&pattern.material) {
                if m > 0 || f != 0 {
                    let [x, y, z] = dest(pos);
                    self.cell(x, y, z, i32::from(m))?;
                }
            }
            for part in &pattern.detail {
                self.paste_detail(dest(part.at), part);
            }
            self.pattern = Some(pattern);
        } else {
            let area = Region::new([a, b, c], [d, e, f])?;
            self.effort(area.volume())?;
            if op == 41 {
                self.pattern = Some(self.world.capture(area, g != 0));
            } else {
                if g != 0 {
                    self.clear_details(area);
                }
                for [x, y, z] in area.local() {
                    self.cell(a.min(d) + x, b.min(e) + y, c.min(f) + z, 0)?;
                }
            }
        }
        self.effort(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_coordinates_are_exact_with_negative_turns_and_mirror() {
        let r = Region::new([-4, 3, 1], [1, -2, 3]).unwrap();
        assert_eq!(r.min, [-4, -2, 1]);
        for i in -5..6 {
            for m in [true, false] {
                let a = r.corner([-24, 0, -24], i).unwrap();
                let points = r
                    .local()
                    .map(|v| r.transform(v, i, m))
                    .collect::<std::collections::BTreeSet<_>>();
                assert_eq!(points.len(), r.volume());
                assert!(a.local().all(|v| points.contains(&v)));
            }
        }
        assert!(r.corner([i32::MAX, 0, 0], i32::MIN).is_err());
    }
    #[test]
    fn film_can_be_stored_without_carrying_scripts_or_impersonating_other_art() {
        let mut s = Scene::default();
        let k = at(0, 0).unwrap();
        s.world.maker = 1;
        s.world.bindings.insert(256, 258);
        s.world.stamps.insert(256, "source".into());
        s.world.matter[index(0, 0, 0).unwrap()] = 21;
        s.world.items[k] = 256;
        s.world.scales.insert(k, 177);
        s.world.labels.insert(k, "瓶中信".to_owned());
        s.area_tool([41, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        let text = s.expose().unwrap();
        assert!(!text.contains("source"));
        s.area_tool([40, 0, 0, 0, 0, 0, 0, 1]).unwrap();
        assert_eq!(s.world.items[k], 0);
        s.develop(&text).unwrap();
        s.area_tool([42, 3, 5, 0, 0, 0, 0, 0]).unwrap();
        let dst = at(3, 0).unwrap();
        assert_eq!(s.world.items[dst], 256);
        assert_eq!(s.world.scales[&dst], 177);
        assert_eq!(s.world.labels[&dst], "瓶中信");
        s.world.stamps.clear();
        assert!(s.develop(&text).is_err());
        for bad in ["", "isle1.0", "file://x", "isle1.not.a.picture"] {
            assert!(s.develop(bad).is_err());
        }
    }
    #[test]
    fn overlap_reads_the_original_and_respects_transparent_air() {
        let mut s = Scene::default();
        for (x, m) in [(0, 6), (1, 13), (2, 20)] {
            s.world.matter[index(x, 0, 0).unwrap()] = m;
        }
        s.area_tool([41, -1, 0, 0, 1, 0, 0, 0]).unwrap();
        s.area_tool([42, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        for (x, m) in [(0, 6), (1, 6), (2, 13)] {
            assert_eq!(s.world.matter[index(x, 0, 0).unwrap()], m);
        }
        s.area_tool([42, 0, 0, 0, 0, 0, 1, 0]).unwrap();
        assert_eq!(s.world.matter[index(0, 0, 0).unwrap()], 0);
        s.mode = 4;
        s.world.items[at(1, 0).unwrap()] = 14;
        s.area_tool([40, 0, 0, 0, 2, 0, 0, 1]).unwrap();
        assert_eq!(s.world.items[at(1, 0).unwrap()], 14);
    }
}
