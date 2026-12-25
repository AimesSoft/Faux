//! 世界里嵌套在动态数组元素中的位置，以及组件里的动态数组。
//! 位置记下沿途每层的下标和见证；每个下标位点留一页地址，世界没有结构变化时直接读写，
//! 否则经宿主重取。文本、整个数组和和型仍由宿主按位置读写。

use super::*;

/// 路径里的下标步；字段编号不会用到这个值。
pub(in crate::program) const INDEX: u32 = u32::MAX;

/// 世界里的一个数组，或某个数组元素里的位置。
#[derive(Clone, Debug)]
pub(super) struct Nest {
    /// 路径里的 `INDEX` 依次对应 `marks` 的各组字。
    pub place: WorldPlace,
    /// 每层三个字：下标、数组代数、元素见证。
    pub marks: String,
    pub depth: usize,
    /// 最内层元素所在数组的页缓存与路径号；还没有经过下标时为空。
    home: Option<Home>,
}

#[derive(Clone, Debug)]
struct Home {
    cache: String,
    path: usize,
}

impl Nest {
    /// 宿主操作取沿途见证的操作数。
    pub fn marks(&self) -> String {
        if self.depth == 0 { "0".into() } else { format!("(uint64_t)(uintptr_t){}", self.marks) }
    }

    fn operands(&self) -> String {
        format!("{}, {}, {}, {}", self.place.entity, self.place.install, if self.depth == 0 { "NULL" } else { &self.marks }, self.depth)
    }
}

/// 发射一次访问时的位点与失效出口。
#[derive(Clone, Copy)]
pub(super) struct Site<'s> {
    pub site: usize,
    pub ordinal: u32,
    /// 位置失效时执行的语句。
    pub lost: &'s str,
}

impl Emitter<'_> {
    /// 把世界位置看成嵌套位置；资源里元素平铺的数组另有直接的数组计划，不在此列。
    pub(super) fn nest(&self, slot: &Slot, layout: &str) -> Option<Nest> {
        if !self.handles { return None; }
        match slot {
            Slot::Nest(nest) => Some(nest.clone()),
            Slot::World(place) => {
                let Layout::Array(item) = self.layout(layout) else { return None };
                if matches!(place.kind, Kind::Resource(_)) && self.flat(item) { return None; }
                Some(Nest { place: place.clone(), marks: String::new(), depth: 0, home: None })
            }
            _ => None,
        }
    }

    /// 世界里的任何动态数组，供只经宿主的编辑使用。
    pub(super) fn world_array(&self, slot: &Slot) -> Option<Nest> {
        match slot {
            Slot::Nest(nest) => Some(nest.clone()),
            Slot::World(place) if self.handles => Some(Nest { place: place.clone(), marks: String::new(), depth: 0, home: None }),
            _ => None,
        }
    }

    pub(super) fn nest_clear(&mut self, body: &mut String, nest: &Nest, site: Site) {
        self.image.reads_arrays_only = false;
        let path = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
        self.nest_host(body, 12, path, nest, "0", "NULL", "NULL", site);
    }

    fn cache(&mut self, depth: usize) -> String {
        let cache = self.fresh("page");
        writeln!(self.caches, "    N6Page {cache} = {{0}}; uint64_t {cache}_key[{}];", 2 + 3 * depth).unwrap();
        cache
    }

    /// 取得 `nest` 这个数组的第 `number` 页，失效时走出口。
    fn page(&mut self, body: &mut String, nest: &Nest, cache: &str, path: usize, number: &str, at: Site) {
        let status = self.fresh("status");
        writeln!(body, "const uint32_t {status} = n6_page(ctx, call, entry, &{cache}, {cache}_key, {path}, {}, {number}, 0);", nest.operands()).unwrap();
        self.settle_status(body, &status, at);
    }

    fn settle_status(&mut self, body: &mut String, status: &str, at: Site) {
        writeln!(body, "if ({status} == N3_INVALID_LOCATION) {{ {} }} N6_STATUS({status}, {}, {});", at.lost, at.site, at.ordinal).unwrap();
    }

    /// 投影到第 `at` 个元素；父位置失效走 `lost`，越界走 `outside`。
    pub(super) fn nest_index(&mut self, body: &mut String, declared: &mut String, nest: &Nest, at: &str, outside: &str, site: Site) -> Nest {
        let path = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
        let cache = self.cache(nest.depth);
        let marks = self.fresh("marks");
        writeln!(declared, "uint64_t {marks}[{}];", 3 * (nest.depth + 1)).unwrap();
        writeln!(body, "{{").unwrap();
        self.page(body, nest, &cache, path, &format!("({at} < 0 || {at} > INT32_MAX ? 0 : (size_t){at} / 64)"), site);
        writeln!(body, "if ({at} < 0 || (__int128){at} >= (__int128){cache}.len) {outside}").unwrap();
        if nest.depth != 0 { copy(body, &marks, &nest.marks, 3 * nest.depth); }
        writeln!(body, "n6_mark(&{cache}, {marks} + {}, (uint64_t){at}); }}", 3 * nest.depth).unwrap();
        let mut place = nest.place.clone();
        place.path.push(INDEX);
        Nest { place, marks, depth: nest.depth + 1, home: Some(Home { cache, path }) }
    }

    /// 复验位置仍然有效。数组本身的有效性由后续访问检查。
    pub(super) fn nest_check(&mut self, body: &mut String, nest: &Nest, site: Site) {
        if nest.home.is_none() { return; }
        writeln!(body, "{{").unwrap();
        self.row(body, nest, false, site);
        writeln!(body, "}}").unwrap();
    }

    /// 位置所在元素的首格地址。
    fn row(&mut self, body: &mut String, nest: &Nest, write: bool, site: Site) -> String {
        let home = nest.home.as_ref().unwrap();
        let (row, status) = (self.fresh("row"), self.fresh("status"));
        writeln!(body, "uint64_t *{row}; const uint32_t {status} = n6_element(ctx, call, entry, &{cache}, {cache}_key, {path}, {}, {}, &{row});",
            nest.operands(), u32::from(write), cache = home.cache, path = home.path).unwrap();
        self.settle_status(body, &status, site);
        writeln!(body, "(void){row};").unwrap();
        row
    }

    pub(super) fn nest_field(&mut self, body: &mut String, mut nest: Nest, name: &str, site: Site) -> Lowered<Nest> {
        self.nest_check(body, &nest, site);
        nest.place.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
        Ok(nest)
    }

    /// 把位置上的值按会话布局读进 `dst`。
    pub(super) fn nest_read(&mut self, body: &mut String, nest: &Nest, layout: &str, dst: &str, site: Site) -> Lowered<()> {
        if nest.home.is_some() && self.flat(layout) {
            let width = self.width(layout)?;
            let span = intern(&mut self.image.spans, (nest.place.kind, nest.place.path.clone(), width));
            writeln!(body, "{{").unwrap();
            let row = self.row(body, nest, false, site);
            copy(body, dst, &format!("({row} + entry->spans[{span}])"), width);
            writeln!(body, "}}").unwrap();
            return Ok(());
        }
        match self.layout(layout).clone() {
            Layout::Text => {
                let path = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
                self.nest_host(body, 15, path, nest, "0", dst, "NULL", site);
            }
            Layout::Record(fields) => {
                let mut offset = 0;
                for (name, ty) in &fields {
                    let mut child = nest.clone();
                    child.place.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                    self.nest_read(body, &child, ty, &format!("({dst} + {offset})"), site)?;
                    offset += self.width(ty)?;
                }
            }
            Layout::Array(_) | Layout::Sum(_) => {
                self.width(layout)?;
                let index = intern(&mut self.image.array_ops, (nest.place.kind, nest.place.path.clone(), layout.to_owned()));
                self.nest_host(body, 24, index, nest, "0", dst, "NULL", site);
            }
            _ => return Err("该嵌套值不能读成固定字".into()),
        }
        Ok(())
    }

    /// 把 `src` 里的值写回位置。
    pub(super) fn nest_write(&mut self, body: &mut String, nest: &Nest, layout: &str, src: &str, site: Site) -> Lowered<()> {
        self.image.reads_arrays_only = false;
        if nest.home.is_some() && self.flat(layout) {
            let width = self.width(layout)?;
            let span = intern(&mut self.image.spans, (nest.place.kind, nest.place.path.clone(), width));
            writeln!(body, "{{").unwrap();
            let row = self.row(body, nest, true, site);
            copy(body, &format!("({row} + entry->spans[{span}])"), src, width);
            writeln!(body, "}}").unwrap();
            return Ok(());
        }
        match self.layout(layout).clone() {
            Layout::Text => {
                let path = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
                self.nest_host(body, 16, path, nest, &format!("{src}[0]"), "NULL", "NULL", site);
            }
            Layout::Record(fields) => {
                let mut offset = 0;
                for (name, ty) in &fields {
                    let mut child = nest.clone();
                    child.place.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                    self.nest_write(body, &child, ty, &format!("({src} + {offset})"), site)?;
                    offset += self.width(ty)?;
                }
            }
            Layout::Array(_) | Layout::Sum(_) => {
                self.width(layout)?;
                let index = intern(&mut self.image.array_ops, (nest.place.kind, nest.place.path.clone(), layout.to_owned()));
                self.nest_host(body, 25, index, nest, "0", src, "NULL", site);
            }
            _ => return Err("该嵌套值不支持写入".into()),
        }
        Ok(())
    }

    /// 经宿主在这个位置上做一次操作。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn nest_host(&mut self, body: &mut String, operation: u32, index: usize, nest: &Nest, value: &str, out: &str, input: &str, site: Site) {
        writeln!(body, "N6_HOST_IN({operation}, {index}, {}, {}, {}, {value}, {out}, {input}, {}, {});",
            nest.place.entity, nest.place.install, nest.marks(), site.site, site.ordinal).unwrap();
    }

    /// 数组的元素个数，写进新声明的 `size_t` 变量。
    pub(super) fn nest_len(&mut self, body: &mut String, declared: &mut String, nest: &Nest, site: Site) -> String {
        let path = intern(&mut self.image.paths, (nest.place.kind, nest.place.path.clone()));
        let (cache, len) = (self.cache(nest.depth), self.fresh("length"));
        writeln!(declared, "size_t {len};").unwrap();
        writeln!(body, "{{").unwrap();
        self.page(body, nest, &cache, path, "0", site);
        writeln!(body, "{len} = {cache}.len; }}").unwrap();
        len
    }
}

/// 同一种根下两个可写位置重叠的条件：静态字段在同一处不同就不会重叠；沿途下标都相同才会。
/// `arrays` 是资源数组计划，元素位置按它还原路径。有一边不在世界里时返回空。
pub(super) fn overlap(left: &Slot, right: &Slot, arrays: &[(u32, Vec<u32>, usize)]) -> Option<String> {
    let parts = |slot: &Slot| match slot {
        Slot::World(place) => Some((place.clone(), vec![])),
        Slot::Nest(nest) => Some((nest.place.clone(), (0..nest.depth).map(|level| format!("{}[{}]", nest.marks, 3 * level)).collect())),
        Slot::Element(array, element) | Slot::ElementField(array, element, ..) => {
            let (resource, mut path, _) = arrays[*array].clone();
            path.push(INDEX);
            if let Slot::ElementField(_, _, _, fields) = slot { path.extend(fields); }
            Some((WorldPlace { kind: Kind::Resource(resource), path, entity: "0".into(), install: "1".into() }, vec![format!("{element}.index")]))
        }
        _ => None,
    };
    let ((left, a), (right, b)) = (parts(left)?, parts(right)?);
    if left.kind != right.kind { return Some("0".into()); }
    let mut terms = vec![];
    if let Kind::Component(_) = left.kind {
        terms.push(format!("{} == {} && {} == {}", left.entity, right.entity, left.install, right.install));
    }
    let mut depth = 0;
    for (one, other) in left.path.iter().zip(&right.path) {
        if one != other { return Some("0".into()); }
        if *one == INDEX {
            terms.push(format!("{} == {}", a[depth], b[depth]));
            depth += 1;
        }
    }
    Some(if terms.is_empty() { "1".into() } else { terms.join(" && ") })
}
