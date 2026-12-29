//! 数组值的发射：一个数组占一字，指向帧内堆里的数组头；写时复制保持值语义。
//! 元素位置沿持有者逐层现取地址，每次访问都复验下标见证。

use super::*;
use std::sync::Arc;

/// 数组元素里的一个位置。`holder` 是持有数组的位置，本身可以又是一个元素。
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub holder: Box<Slot>,
    pub at: String,
    pub epoch: String,
    /// 数组的元素布局。
    pub element: String,
    /// 位置在元素内的字偏移。
    pub offset: usize,
}

/// 一个函数的执行形里与数组值、分支投影有关的静态事实。
pub(super) struct Facts {
    /// 每步所在的基本块。
    blocks: Vec<usize>,
    /// 每个槽出现在哪些步，同一步出现两次记两次。
    mentions: BTreeMap<String, Vec<usize>>,
    /// 位置槽由哪个位置投影而来，以及那一步投影。
    parents: BTreeMap<String, (String, Option<Projection>)>,
    /// 本函数自己初始化的局部槽。
    locals: BTreeSet<String>,
    /// 分支投影之后又整体换掉所在和型、旧投影还可能再用：区域代码不记分支见证，不接受。
    pub stale_case: bool,
}

#[derive(Clone, PartialEq)]
enum Projection {
    Field(String),
    Case(String),
    Element,
}

fn mentions(value: serde_json::Value, slots: &faux_exec::abi::Names<Ty>, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(name) => if slots.contains_key(&name) { out.push(name) },
        serde_json::Value::Array(items) => items.into_iter().for_each(|item| mentions(item, slots, out)),
        serde_json::Value::Object(fields) => for (name, item) in fields {
            if slots.contains_key(&name) { out.push(name); }
            mentions(item, slots, out);
        },
        _ => {}
    }
}

impl Facts {
    pub(super) fn unused(&self, slot: &str) -> bool {
        self.mentions.get(slot).is_some_and(|steps| steps.len() == 1)
    }

    pub fn of(region: &faux_exec::ir::Region) -> Self {
        let sites = region.steps.iter().enumerate().map(|(pc, step)| (step.site.clone(), pc)).collect::<BTreeMap<_, _>>();
        let next = region.steps.iter().enumerate().map(|(pc, step)| crate::program::successors(&step.op, pc, &sites)).collect::<Vec<_>>();
        let mut heads = vec![false; region.steps.len() + 1];
        for (pc, next) in next.iter().enumerate() {
            if *next != [pc + 1] {
                heads[pc + 1] = true;
                for &to in next { heads[to] = true; }
            }
        }
        let mut block = 0;
        let blocks = heads.iter().take(region.steps.len()).map(|&head| { block += usize::from(head); block }).collect();
        let mut facts = Self { blocks, mentions: BTreeMap::new(), parents: BTreeMap::new(), locals: BTreeSet::new(), stale_case: false };
        for (pc, step) in region.steps.iter().enumerate() {
            let mut names = vec![];
            // 常量只含数据，不看里面的字符串。
            match &step.op {
                Op::Const(dst, _) => names.push(dst.clone()),
                Op::RegistryLookup(dst, src, _) => names.extend([dst.clone(), src.clone()]),
                Op::OpenFrozen(dst, ..) => names.push(dst.clone()),
                op => mentions(serde_json::to_value(op).unwrap(), &region.header.slots, &mut names),
            }
            for name in names { facts.mentions.entry(name).or_default().push(pc); }
            let (dst, base, projection) = match &step.op {
                Op::Local(dst, _) | Op::ReadOnlyLocal(dst, _) => { facts.locals.insert(dst.clone()); continue; }
                Op::Field(dst, base, name) => (dst, base, Some(Projection::Field(name.clone()))),
                Op::Case(dst, base, tag) => (dst, base, Some(Projection::Case(tag.clone()))),
                Op::Index(dst, base, _) | Op::Key(dst, base, _) | Op::AdvanceArray(base, dst, _) => (dst, base, Some(Projection::Element)),
                Op::BorrowRead(dst, base) | Op::IntegerRepr(dst, base) | Op::OpenArray(dst, base, _) => (dst, base, None),
                Op::ProbePlace(dst, base, projection, _) => (dst, base, match projection {
                    PlaceProjection::Identity => None,
                    PlaceProjection::Field(name) => Some(Projection::Field(name.clone())),
                    PlaceProjection::Case(tag) => Some(Projection::Case(tag.clone())),
                    PlaceProjection::Index(_) | PlaceProjection::Key(_) => Some(Projection::Element),
                }),
                _ => continue,
            };
            facts.parents.insert(dst.clone(), (base.clone(), projection));
        }
        facts.stale_case = facts.find_stale_case(region, &next);
        facts
    }

    /// 位置槽的根和从根起的静态路径。
    fn path(&self, slot: &str) -> (String, Vec<Projection>) {
        let mut slot = slot;
        let mut path = vec![];
        while let Some((base, projection)) = self.parents.get(slot) {
            path.extend(projection.clone());
            slot = base;
        }
        path.reverse();
        (slot.to_owned(), path)
    }

    fn descends(&self, slot: &str, from: &str) -> bool {
        let mut slot = slot;
        loop {
            if slot == from { return true; }
            match self.parents.get(slot) { Some((base, _)) => slot = base, None => return false }
        }
    }

    fn find_stale_case(&self, region: &faux_exec::ir::Region, next: &[Vec<usize>]) -> bool {
        let cases = region.steps.iter().enumerate().filter_map(|(pc, step)| match &step.op {
            Op::Case(dst, base, _) | Op::ProbePlace(dst, base, PlaceProjection::Case(_), _) => Some((pc, dst, self.path(base))),
            _ => None,
        }).collect::<Vec<_>>();
        if cases.is_empty() { return false; }
        // 整体替换一个位置的步：直接写，或借给被调者。
        let mut writes = vec![];
        for (pc, step) in region.steps.iter().enumerate() {
            match &step.op {
                Op::Write(dst, _) => writes.push((pc, dst)),
                Op::Call(_, _, args) => writes.extend(args.values().filter(|slot| matches!(region.header.slots.get(*slot), Some(Ty::Inout(_)))
                    || region.header.signature.params.iter().any(|(key, ty)| key == *slot && matches!(ty, Ty::Inout(_)))).map(|slot| (pc, slot))),
                _ => {}
            }
        }
        cases.iter().any(|(case, payload, (root, path))| {
            let users = self.mentions.iter().filter(|(slot, _)| self.descends(slot, payload))
                .flat_map(|(_, pcs)| pcs.iter().copied()).filter(|pc| pc != case).collect::<BTreeSet<_>>();
            writes.iter().any(|(pc, slot)| {
                if self.descends(slot, payload) { return false; }
                let (other, written) = self.path(slot);
                if other != *root || !path.starts_with(&written) { return false; }
                let mut seen = BTreeSet::new();
                let mut pending = next[*pc].clone();
                while let Some(at) = pending.pop() {
                    if at == *case || !seen.insert(at) { continue; }
                    if users.contains(&at) { return true; }
                    pending.extend(&next[at]);
                }
                false
            })
        })
    }

    /// 值槽只被用一次，而且就在产生它的基本块里：那次使用可以拿走它持有的数组。
    /// 参数在函数开头产生。
    fn moves(&self, slot: &str, param: bool) -> bool {
        match self.mentions.get(slot).map(Vec::as_slice) {
            None => true,
            Some([_]) if !param => true,
            Some([only]) => self.blocks[*only] == 0,
            Some([def, only]) if !param => def != only && self.blocks[*def] == self.blocks[*only],
            _ => false,
        }
    }

    /// 第 `pc` 步读过之后，所在的局部不会再用到。
    fn last_read(&self, region: &faux_exec::ir::Region, pc: usize, slot: &str) -> bool {
        let (root, _) = self.path(slot);
        if !self.locals.contains(&root) { return false; }
        let family = self.mentions.iter().filter(|(slot, _)| self.descends(slot, &root))
            .flat_map(|(_, pcs)| pcs.iter().copied()).collect::<BTreeSet<_>>();
        let block = self.blocks[pc];
        for at in pc + 1..region.steps.len() {
            if self.blocks[at] != block { break; }
            if family.contains(&at) { return false; }
            if matches!(region.steps[at].op, Op::Return(_)) { return true; }
        }
        family.iter().all(|&at| self.blocks[at] == block)
    }
}

impl Emitter<'_> {
    pub(super) fn facts(&mut self, function: &str) -> Arc<Facts> {
        let program = self.program;
        self.facts.lock().unwrap().entry(function.to_owned()).or_insert_with(|| Arc::new(Facts::of(&program.regions[function]))).clone()
    }

    pub(super) fn contains_array(&self, layout: &str) -> bool {
        match self.layout(layout) {
            Layout::Array(_) => true,
            shape @ (Layout::Record(_) | Layout::Sum(_)) => shape.member_types().into_iter().any(|ty| self.contains_array(ty)),
            _ => false,
        }
    }

    pub(super) fn element(&self, layout: &str) -> Lowered<String> {
        let Layout::Array(item) = self.layout(layout) else { return Err("需要动态数组".into()) };
        Ok(item.clone())
    }

    /// 对值里直接持有的每个数组字各发射一句；和型只看活动分支。
    fn each_array(&self, body: &mut String, layout: &str, words: &str, act: &dyn Fn(&str) -> String) -> Lowered<()> {
        match self.layout(layout) {
            Layout::Array(_) => writeln!(body, "{}", act(&format!("{words}[0]"))).unwrap(),
            Layout::Record(fields) => {
                let mut offset = 0;
                for ty in fields.values() {
                    if self.contains_array(ty) { self.each_array(body, ty, &format!("({words} + {offset})"), act)?; }
                    offset += self.width(ty)?;
                }
            }
            Layout::Sum(arms) => {
                for (tag, ty) in arms {
                    if !self.contains_array(ty) { continue; }
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "if ({words}[0] == {tag}) {{").unwrap();
                    self.each_array(body, ty, &format!("({words} + 1)"), act)?;
                    writeln!(body, "}}").unwrap();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 值从此可能有第二个持有者。
    pub(super) fn share(&self, body: &mut String, layout: &str, words: &str) -> Lowered<()> {
        if !self.contains_array(layout) { return Ok(()); }
        self.each_array(body, layout, words, &|word| format!("n6_share({word});"))
    }

    /// 值整体写进了一个已有位置。
    pub(super) fn renew(&self, body: &mut String, layout: &str, words: &str) -> Lowered<()> {
        if !self.contains_array(layout) { return Ok(()); }
        self.each_array(body, layout, words, &|word| format!("{word} = n6_renew(call->heap, {word});"))
    }

    /// 产生值的一步之后：槽不止一个静态使用时，它持有的数组按共享处理。
    pub(super) fn settle(&mut self, body: &mut String, function: &str, slot: &str, layout: &str, words: &str, param: bool) -> Lowered<()> {
        if !self.contains_array(layout) || self.facts(function).moves(slot, param) { return Ok(()); }
        self.share(body, layout, words)
    }

    pub(super) fn last_read(&mut self, function: &str, pc: usize, slot: &str) -> bool {
        let program = self.program;
        self.facts(function).last_read(&program.regions[function], pc, slot)
    }

    /// 取得持有者里可写的数组头；刚分出来的一份与原来那份共用元素里嵌套的数组。
    pub(super) fn own(&mut self, body: &mut String, holder: &str, element: &str, extra: usize) -> Lowered<String> {
        let array = self.fresh("own");
        let stride = self.width(element)?;
        if self.contains_array(element) {
            let split = self.fresh("split");
            writeln!(body, "const int {split} = n6_borrowed({holder}[0]); N6Array *{array} = n6_own(call->heap, {holder}, {stride}, {extra});").unwrap();
            writeln!(body, "if ({split}) for (size_t n6_i = 0; n6_i < {array}->len; ++n6_i) {{").unwrap();
            self.share(body, element, &format!("({array}->words + n6_i * {stride})"))?;
            writeln!(body, "}}").unwrap();
        } else {
            writeln!(body, "N6Array *{array} = n6_own(call->heap, {holder}, {stride}, {extra});").unwrap();
        }
        Ok(array)
    }

    /// 局部或数组元素位置的字地址；元素见证失效时执行 `lost`。
    pub(super) fn address(&mut self, body: &mut String, slot: &Slot, write: bool, lost: &str) -> Lowered<String> {
        match slot {
            Slot::Words(words) => Ok(words.clone()),
            Slot::Item(item) => {
                let holder = self.address(body, &item.holder, write, lost)?;
                let stride = self.width(&item.element)?;
                let array = if write {
                    self.own(body, &holder, &item.element, 0)?
                } else {
                    let array = self.fresh("items");
                    writeln!(body, "const N6Array *{array} = n6_items({holder}[0]);").unwrap();
                    array
                };
                writeln!(body, "if (!n6_item_valid({array}, (uint64_t){}, {})) {lost}", item.at, item.epoch).unwrap();
                Ok(format!("({array}->words + {} * {stride} + {})", item.at, item.offset))
            }
            _ => Err("位置不在局部值里".into()),
        }
    }

    /// 持有数组的位置里第 `at` 个元素；越界时执行 `outside`。
    pub(super) fn project(&mut self, body: &mut String, declared: &mut String, holder: &Slot, element: &str,
        at: &str, outside: &str, lost: &str) -> Lowered<Slot>
    {
        let index = self.fresh("at");
        let epoch = self.fresh("epoch");
        writeln!(declared, "int64_t {index}; uint64_t {epoch};").unwrap();
        let words = self.address(body, holder, false, lost)?;
        let items = self.fresh("items");
        writeln!(body, "const N6Array *{items} = n6_items({words}[0]);").unwrap();
        writeln!(body, "if ({at} < 0 || (uint64_t){at} >= {items}->len) {outside}\n{index} = (int64_t){at}; {epoch} = n6_project({items});").unwrap();
        Ok(Slot::Item(Item { holder: Box::new(holder.clone()), at: index, epoch, element: element.to_owned(), offset: 0 }))
    }

    /// 把第 `at` 个元素作为可选值写进 `output`，越界时写空；`total` 是可选值的字宽。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn element_or_none(&mut self, body: &mut String, declared: &mut String, base: &Slot, layout: &str,
        at: &str, output: &str, total: usize, site: nests::Site) -> Lowered<()>
    {
        let element = self.element(layout)?;
        let width = self.width(&element)?;
        let [some, none] = self.optional_tags()?;
        let missing = format!("{output}[0] = {none}; memset({output} + 1, 0, {} * sizeof(uint64_t));", total - 1);
        writeln!(body, "{{ const __int128 at = {at};").unwrap();
        if let Some(nest) = self.nest(base, layout) {
            let (absent, done) = (self.fresh("absent"), self.fresh("done"));
            let item = self.nest_index(body, declared, &nest, "at", &format!("goto {absent};"), site);
            writeln!(body, "{output}[0] = {some};").unwrap();
            self.nest_read(body, &item, &element, &format!("({output} + 1)"), site)?;
            writeln!(body, "goto {done};\n{absent}:; {missing}\n{done}:; }}").unwrap();
            return Ok(());
        }
        match base {
            Slot::Words(_) | Slot::Item(_) => {
                let words = self.address(body, base, false, site.lost)?;
                writeln!(body, "const N6Array *items = n6_items({words}[0]);\nif (at < 0 || at > INT32_MAX || (uint64_t)at >= items->len) {{ {missing} }} else {{ {output}[0] = {some};").unwrap();
                copy(body, &format!("({output} + 1)"), &format!("(items->words + (size_t)at * {width})"), width);
                self.share(body, &element, &format!("({output} + 1)"))?;
            }
            Slot::World(place) => {
                let Kind::Resource(resource) = place.kind else { return Err("区域下标仅支持资源数组".into()) };
                let array = self.array(resource, &place.path, layout)?;
                writeln!(body, "N3RegionElementV2 found; const uint64_t *address;\nif (at < 0 || at > INT32_MAX || n3_region_v2_array_index(ctx, entry->arrays[{array}], (int32_t)at, &found) || n3_region_v2_array_read(ctx, entry->arrays[{array}], found, &address)) {{ {missing} }} else {{ {output}[0] = {some};").unwrap();
                copy(body, &format!("({output} + 1)"), "address", width);
            }
            _ => return Err("数组探测需要局部或世界数组".into()),
        }
        writeln!(body, "}} }}").unwrap();
        Ok(())
    }

    /// 两个局部值里的可写位置是否重叠的 C 条件；根不同时恒不重叠。
    pub(super) fn overlap_items(&self, left: (&Slot, usize), right: (&Slot, usize)) -> Option<String> {
        fn chain<'s>(slot: &'s Slot, width: usize, out: &mut Vec<(Option<&'s str>, String, usize)>) -> Option<()> {
            match slot {
                Slot::Words(words) => out.push((None, words.clone(), width)),
                Slot::Item(item) => {
                    chain(&item.holder, 1, out)?;
                    out.push((Some(&item.at), item.offset.to_string(), width));
                }
                _ => return None,
            }
            Some(())
        }
        let (mut a, mut b) = (vec![], vec![]);
        chain(left.0, left.1, &mut a)?;
        chain(right.0, right.1, &mut b)?;
        if root(&a[0].1) != root(&b[0].1) { return None; }
        let mut terms = vec![];
        for ((at, start, width), (other_at, other_start, other_width)) in a.iter().zip(&b) {
            if let (Some(at), Some(other)) = (at, other_at) { terms.push(format!("{at} == {other}")); }
            terms.push(format!("({start}) < ({other_start}) + {other_width} && ({other_start}) < ({start}) + {width}"));
        }
        Some(terms.join(" && "))
    }

    /// 同步值调用是否经入口槽进入：被调者的参数都是值，不读本帧事件，也没有小到适合展开。
    /// 读表版里只传值的都经入口槽，被改的函数能单独换掉。
    pub(super) fn enters(&self, callee: &str) -> bool {
        if !self.calls { return false; }
        let region = &self.program.regions[callee];
        if region.header.signature.params.iter().any(|(_, ty)| !matches!(ty, Ty::Value(_))) { return false; }
        let mut steps = 0;
        let mut seen = BTreeSet::new();
        let mut pending = vec![callee];
        let mut large = false;
        while let Some(name) = pending.pop() {
            if !seen.insert(name) { continue; }
            let Some(region) = self.program.regions.get(name) else { return false };
            steps += region.steps.len();
            large |= steps > INLINE_STEPS;
            for step in &region.steps {
                match &step.op {
                    Op::OpenInputs(..) => return false,
                    Op::Call(_, target, _) => pending.push(target),
                    _ => {}
                }
            }
        }
        large || self.image.tabled
    }
}

/// 被调者连同它调用的函数不超过这么多步时直接展开。
const INLINE_STEPS: usize = 60;
