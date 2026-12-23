//! 物理化：把世界位置的描述符解析结果（根所在的页描述符、资源数组视图）放进 C 局部变量，
//! 在两次回调之间复用，不再每次访问都从 `ctx` 重取。
//!
//! 规则是区域 ABI 的 A1：回调杀死全部地址值，没有例外。回调有三类：效果表登记为回调的指令
//! （原样指令、未内联的调用、外部调用）；发射时经宿主桥或旧写入口实现的访问，由发射器在发出
//! 那段代码的地方调 `clobber`；写屏障慢路径（页备份、数组页备份）。前两类之后地址全部失效；
//! 慢路径就地重取当时还可能被用到的全部地址再继续，不打断缓存。
//!
//! 检查是优化形里单独的指令，留在原位点。访问本身（取长、下标投影、读、写、追加）不再复验：
//! 校验过的优化形保证每次访问都被它的前置事实（位置有效、下标在界内）支配，这些事实要么来自
//! 仍在原位点的检查，要么有凭据。带断言陷阱降级时，省去的复验在原处作断言。
//!
//! 可用集沿控制流前向求交：块入口取各入边出口集的交。尚未发射的入边（回边）只在它所在的
//! 自然循环不含回调时略去：循环里没有杀死，回边出口必然仍持有循环头入口的那些地址。不含回调
//! 的循环在进入它的边上预先解析循环里用到的全局地址（资源根页、资源数组视图），循环里不再
//! 解析；慢路径重取时也要把外层这些循环头入口的地址一起重取，否则回边带回的是失效的地址。
//!
//! 预先解析与慢路径重取的代码等整个函数发射完才填进占位：那时才知道循环里用到的键的变量名和
//! 列表达式，而且这样不改变描述符表的登记顺序，探测遍与正式遍登记出的编号一致。

use super::*;

/// 地址值的键。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Key {
    /// 资源根所在的页（槽 0）。
    Resource(u32),
    /// 组件根列里某实体所在的页；实体是已换成物理行号的 C 表达式。
    Component(u32, String),
    /// 资源数组的父记录页与视图：资源、字段路径、元素字宽，与描述符表的登记项相同。
    Array(u32, Vec<u32>, usize),
}

impl Key {
    /// 不依赖任何运行时值，可以在任何地方解析。
    fn global(&self) -> bool {
        !matches!(self, Self::Component(..))
    }

    /// 依赖的 C 变量；它被重新赋值时地址失效。
    fn depends_on(&self, variable: &str) -> bool {
        matches!(self, Self::Component(_, entity) if super::super::root(entity) == variable)
    }
}

struct Variable {
    name: String,
    /// 重新解析这个地址的一行代码。
    resolve: String,
}

/// 不含回调的自然循环：循环体各块，进入循环时预先解析的全局地址。
struct Loop {
    body: BTreeSet<BlockId>,
    keys: BTreeSet<Key>,
}

/// 填占位时要解析的地址：这些键，加上这些循环头入口处可用的键。
struct Marker {
    keys: BTreeSet<Key>,
    loops: Vec<BlockId>,
}

#[derive(Default)]
pub(super) struct Physical {
    pub enabled: bool,
    variables: BTreeMap<Key, Variable>,
    /// 当前程序点可用的地址。
    available: BTreeSet<Key>,
    /// 已发射的边（按边号）在跳转处可用的地址。
    exits: BTreeMap<usize, BTreeSet<Key>>,
    /// 不含回调的循环头入口处可用的地址。
    entries: BTreeMap<BlockId, BTreeSet<Key>>,
    markers: Vec<Marker>,
    loops: BTreeMap<BlockId, Loop>,
    /// 正在发射的块。
    block: Option<BlockId>,
    /// 含回调的块，以及各块用到的全局地址；探测遍记下，供正式遍规划循环。
    calls: BTreeSet<BlockId>,
    uses: BTreeMap<BlockId, BTreeSet<Key>>,
}

/// 占位的前后界：不会出现在生成的 C 里。
const MARK: char = '\u{1}';

impl Physical {
    /// 回调之后：全部地址失效。
    pub fn kill(&mut self) {
        self.available.clear();
        if let Some(block) = self.block {
            self.calls.insert(block);
        }
    }

    /// 进块：取各入边出口集的交，再去掉依赖本块参数的地址。
    pub fn enter(&mut self, block: BlockId, incoming: &[usize], edges: &[Edge], params: &[String]) {
        self.block = Some(block);
        let mut state: Option<BTreeSet<Key>> = None;
        for &edge in incoming {
            let exit = match self.exits.get(&edge) {
                Some(exit) => exit.clone(),
                None if self.loops.get(&block).is_some_and(|clean| clean.body.contains(&edges[edge].from)) => continue,
                None => BTreeSet::new(),
            };
            state = Some(match state {
                Some(state) => state.intersection(&exit).cloned().collect(),
                None => exit,
            });
        }
        let mut state = state.unwrap_or_default();
        state.retain(|key| params.iter().all(|param| !key.depends_on(param)));
        if self.loops.contains_key(&block) {
            self.entries.insert(block, state.clone());
        }
        self.available = state;
    }

    /// 当前可用的地址；分支的两条边各自从同一状态出发。
    pub fn state(&self) -> BTreeSet<Key> {
        self.available.clone()
    }

    pub fn restore(&mut self, state: BTreeSet<Key>) {
        self.available = state;
    }

    /// 探测遍里每个块单独看：只记回调和用到的地址，不跨块传。
    pub fn enter_probe(&mut self, block: BlockId) {
        self.block = Some(block);
        self.available.clear();
    }

    /// 一个 C 变量被重新赋值：依赖它的地址失效。
    pub fn redefine(&mut self, variable: &str) {
        self.available.retain(|key| !key.depends_on(variable));
    }

    /// 跳向 `edge` 之前：若目标是不含回调的循环头而这条边从循环外进来，先占位预先解析
    /// 循环里用到的全局地址。返回要放在跳转前的代码。
    pub fn leave(&mut self, edge: usize, edges: &[Edge]) -> String {
        let Edge { from, to, .. } = edges[edge];
        let mut code = String::new();
        if let Some(clean) = self.loops.get(&to)
            && !clean.body.contains(&from)
        {
            let keys: BTreeSet<Key> = clean.keys.difference(&self.available).cloned().collect();
            if !keys.is_empty() {
                code = self.marker(keys.clone(), vec![]);
                self.available.extend(keys);
            }
        }
        self.exits.insert(edge, self.available.clone());
        code
    }

    /// 写屏障慢路径返回后：重取当前可用的地址，以及外层不含回调的循环头入口可用的地址。
    pub fn refetch(&mut self) -> String {
        let block = self.block.expect("慢路径不在块里");
        let loops = self.loops.iter().filter(|(_, clean)| clean.body.contains(&block)).map(|(head, _)| *head).collect();
        self.marker(self.available.clone(), loops)
    }

    fn marker(&mut self, keys: BTreeSet<Key>, loops: Vec<BlockId>) -> String {
        self.markers.push(Marker { keys, loops });
        format!("{MARK}{}{MARK}", self.markers.len() - 1)
    }

    /// 把占位换成解析代码。只解析函数里真用到（有变量）的键。
    pub fn fill(&self, body: &str) -> String {
        let mut parts = body.split(MARK);
        let mut out = parts.next().unwrap_or_default().to_owned();
        while let (Some(index), Some(rest)) = (parts.next(), parts.next()) {
            let marker = &self.markers[index.parse::<usize>().expect("占位编号")];
            let mut keys = marker.keys.clone();
            for head in &marker.loops {
                keys.extend(self.entries.get(head).into_iter().flatten().cloned());
            }
            for key in &keys {
                if let Some(variable) = self.variables.get(key) {
                    out.push_str(&variable.resolve);
                }
            }
            out.push_str(rest);
        }
        out
    }

    /// 按探测遍记下的回调与用途规划循环：找自然循环，留下不含回调的，记下循环里用到的全局地址。
    pub fn plan(&mut self, function: &Function, probe: &Physical) {
        let index: BTreeMap<BlockId, usize> = function.blocks.iter().enumerate().map(|(index, block)| (block.id, index)).collect();
        let successors: Vec<Vec<usize>> = function.blocks.iter().map(|block| successors(&block.end.term).iter().map(|id| index[id]).collect()).collect();
        let dominators = dominators(&successors);
        let mut predecessors = vec![vec![]; successors.len()];
        for (block, targets) in successors.iter().enumerate() {
            for &target in targets { predecessors[target].push(block); }
        }
        let mut bodies: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (latch, targets) in successors.iter().enumerate() {
            for &head in targets {
                if !dominates(&dominators, head, latch) { continue; }
                let body = bodies.entry(head).or_insert_with(|| BTreeSet::from([head]));
                let mut pending = vec![latch];
                while let Some(block) = pending.pop() {
                    if body.insert(block) { pending.extend(&predecessors[block]); }
                }
            }
        }
        let id = |block: usize| function.blocks[block].id;
        for (head, body) in bodies {
            if body.iter().any(|&block| probe.calls.contains(&id(block))) { continue; }
            let keys = body.iter().flat_map(|&block| probe.uses.get(&id(block))).flatten().cloned().collect();
            self.loops.insert(id(head), Loop { body: body.into_iter().map(id).collect(), keys });
        }
    }
}

pub(super) fn successors(term: &Term) -> Vec<BlockId> {
    match term {
        Term::Br(_, yes, no) => vec![yes.block, no.block],
        Term::Jump(next) | Term::Yield { next, .. } | Term::Call { next, .. } | Term::Next { next, .. } => vec![next.block],
        Term::Ret(_) => vec![],
        Term::RawTerm { normal, exhausted, .. } => vec![normal.target.block, exhausted.target.block],
    }
}

/// 直接支配者（入口块是第一个块；不可达的块没有，记 `usize::MAX`）。
fn dominators(successors: &[Vec<usize>]) -> Vec<usize> {
    let count = successors.len();
    let mut order = vec![];
    let mut seen = vec![false; count];
    let mut stack = vec![(0, 0)];
    seen[0] = true;
    while let Some((block, next)) = stack.pop() {
        if let Some(&successor) = successors[block].get(next) {
            stack.push((block, next + 1));
            if !seen[successor] {
                seen[successor] = true;
                stack.push((successor, 0));
            }
        } else {
            order.push(block);
        }
    }
    order.reverse();
    let mut rank = vec![usize::MAX; count];
    for (position, &block) in order.iter().enumerate() { rank[block] = position; }
    let mut predecessors = vec![vec![]; count];
    for (block, targets) in successors.iter().enumerate() {
        if seen[block] {
            for &target in targets { predecessors[target].push(block); }
        }
    }
    let mut idom = vec![usize::MAX; count];
    idom[0] = 0;
    let mut changed = true;
    while changed {
        changed = false;
        for &block in order.iter().skip(1) {
            let mut best = usize::MAX;
            for &predecessor in &predecessors[block] {
                if idom[predecessor] == usize::MAX { continue; }
                best = if best == usize::MAX { predecessor } else {
                    let (mut a, mut b) = (predecessor, best);
                    while a != b {
                        while rank[a] > rank[b] { a = idom[a]; }
                        while rank[b] > rank[a] { b = idom[b]; }
                    }
                    a
                };
            }
            if idom[block] != best {
                idom[block] = best;
                changed = true;
            }
        }
    }
    idom
}

fn dominates(idom: &[usize], a: usize, b: usize) -> bool {
    if idom[b] == usize::MAX { return false; }
    let mut block = b;
    loop {
        if block == a { return true; }
        if block == 0 { return false; }
        block = idom[block];
    }
}

impl OptimizedEmitter<'_> {
    /// 发出一段经宿主桥的代码：之后全部地址失效。
    pub(super) fn host(&mut self, code: std::fmt::Arguments<'_>) {
        self.body.write_fmt(code).unwrap();
        self.body.push('\n');
        self.clobber();
    }

    /// 刚发出的代码可能回到宿主且不重取地址。
    pub(super) fn clobber(&mut self) {
        if self.phys.enabled { self.phys.kill(); }
    }

    /// 访问的前置事实：校验过的优化形保证它成立，只在带断言陷阱时原处复验。
    pub(super) fn assume(&mut self, condition: std::fmt::Arguments<'_>) {
        if self.traps { writeln!(self.body, "N6_ASSUME({condition});").unwrap(); }
    }

    /// 取地址变量；当前不可用时先发出解析代码。`column` 是根所在列的 C 表达式。
    fn address(&mut self, key: Key, column: &str) -> String {
        if !self.phys.variables.contains_key(&key) {
            let (prefix, type_name) = if matches!(key, Key::Array(..)) { ("n6_a", "N6ArrayRef") } else { ("n6_p", "N6PageRef") };
            let name = format!("{prefix}{}", self.phys.variables.len());
            writeln!(self.declared, "{type_name} {name};").unwrap();
            let resolve = match &key {
                Key::Resource(_) => format!("{name} = n6_page_ref(ctx, {column}, 0, 1);\n"),
                Key::Component(_, entity) => format!("{name} = n6_page_ref(ctx, {column}, {entity}, 0);\n"),
                Key::Array(..) => format!("{name} = n6_array_ref(ctx, {column});\n"),
            };
            self.phys.variables.insert(key.clone(), Variable { name, resolve });
        }
        if key.global() && let Some(block) = self.phys.block {
            self.phys.uses.entry(block).or_default().insert(key.clone());
        }
        let variable = &self.phys.variables[&key];
        if !self.phys.available.contains(&key) {
            self.body.push_str(&variable.resolve);
            self.phys.available.insert(key);
        }
        variable.name.clone()
    }

    /// 世界根所在页的地址值。
    fn root_page(&mut self, world: &WorldPlace) -> Result<String, String> {
        match world.kind {
            Kind::Resource(resource) => {
                let field = intern(&mut self.legacy.image.fields, (world.kind, vec![], None));
                Ok(self.address(Key::Resource(resource), &format!("entry->fields[{field}].root_column")))
            }
            Kind::Component(component) => {
                let column = self.legacy.component(world.kind)?;
                Ok(self.address(Key::Component(component, world.entity.clone()), &column))
            }
            Kind::Local(_) => Err("局部根不在世界列里".into()),
        }
    }

    /// 资源数组的地址值。
    fn array_view(&mut self, array: usize) -> String {
        let key = Key::Array(self.legacy.image.arrays[array].0, self.legacy.image.arrays[array].1.clone(), self.legacy.image.arrays[array].2);
        self.address(key, &format!("entry->arrays[{array}]"))
    }

    pub(super) fn phys_applies(&self, world: &WorldPlace, layout: &str) -> bool {
        self.phys.enabled && matches!(world.kind, Kind::Resource(_) | Kind::Component(_)) && self.legacy.flat(layout)
    }

    /// 只有封闭镜像在编译时给出完整的被调集合。它按合并后的声明建资源列，
    /// 所有字段都在根页的第零行，仍使用链接偏移。共享世界保留逐字段选列。
    fn field_address(&self, world: &WorldPlace, root: &str, field: &str) -> (String, String) {
        if self.callees.is_some() && matches!(world.kind, Kind::Resource(_)) {
            (format!("{root}.page"), format!("page->rows[0] + {field}.offset"))
        } else {
            (format!("n6_column_page(ctx, {field}, &{root}, &stride)"),
                format!("n6_address({field}, page, {root}.slot % 64, stride)"))
        }
    }

    /// 平铺字段读：页描述符取地址值。
    pub(super) fn phys_read_world(&mut self, world: &WorldPlace, layout: &str, temporary: &str) -> Result<(), String> {
        let width = self.legacy.width(layout)?;
        let field = self.legacy.field(world, layout)?;
        let root = self.root_page(world)?;
        self.assume(format_args!("n6_field_valid(ctx, {field}, &{root}, {})", world.install));
        let (page, address) = self.field_address(world, &root, &field);
        writeln!(self.body, "{{ size_t stride; const N3RegionPageV2 *page = {page};").unwrap();
        writeln!(self.body, "const uint64_t *address = {address};").unwrap();
        super::super::copy(&mut self.body, temporary, "address", width);
        writeln!(self.body, "}}").unwrap();
        Ok(())
    }

    /// 平铺字段写：页未脏时走页备份，返回后重取地址再写。
    pub(super) fn phys_write_world(&mut self, world: &WorldPlace, layout: &str, source: &str, site: usize, ordinal: u32) -> Result<(), String> {
        let width = self.legacy.width(layout)?;
        let field = self.legacy.field(world, layout)?;
        let root = self.root_page(world)?;
        self.assume(format_args!("n6_field_valid(ctx, {field}, &{root}, {}) && !({field}.kind & N3_REGION_READ_ONLY)", world.install));
        let (page, address) = self.field_address(world, &root, &field);
        writeln!(self.body, "{{ size_t stride; const N3RegionPageV2 *page = {page};").unwrap();
        let refetch = self.phys.refetch();
        writeln!(self.body, "if (!page->dirty) {{ N6_STATUS(n6_backup_page(ctx, {field}.column, {root}.slot / 64), {site}, {ordinal});").unwrap();
        writeln!(self.body, "{refetch}page = {page}; }}").unwrap();
        writeln!(self.body, "uint64_t *address = {address};").unwrap();
        super::super::copy(&mut self.body, "address", source, width);
        writeln!(self.body, "}}").unwrap();
        Ok(())
    }

    /// 根位置是否有效（资源：根行已初始化；组件：实体存活且安装号未变）。
    pub(super) fn phys_valid_root(&mut self, world: &WorldPlace) -> Result<String, String> {
        let root = self.root_page(world)?;
        Ok(match world.kind {
            Kind::Resource(_) => format!("n6_root_valid(&{root}, 1, 1)"),
            _ => format!("n6_root_valid(&{root}, 0, {})", world.install),
        })
    }

    /// 组件根当前的安装号；实体已死或页不存在时为 0。
    pub(super) fn phys_stamp(&mut self, world: &WorldPlace) -> Result<String, String> {
        self.phys.redefine(&world.entity);
        let root = self.root_page(world)?;
        Ok(format!("n6_root_stamp(&{root})"))
    }

    pub(super) fn phys_element_valid(&mut self, array: usize, element: &str) -> String {
        let view = self.array_view(array);
        format!("n6_element_valid(&{view}, {element})")
    }

    pub(super) fn phys_read_element(&mut self, array: usize, element: &str, temporary: &str, count: usize) {
        let view = self.array_view(array);
        self.assume(format_args!("n6_element_valid(&{view}, {element})"));
        writeln!(self.body, "{{ const uint64_t *address = {view}.view->pages[{element}.index / 64].values + {element}.index % 64 * entry->arrays[{array}].width;").unwrap();
        super::super::copy(&mut self.body, temporary, "address", count);
        writeln!(self.body, "}}").unwrap();
    }

    /// 元素写：页不可就地写时走数组页备份，返回后重取地址再写。
    pub(super) fn phys_write_element(&mut self, array: usize, element: &str, source: &str, count: usize, site: usize, ordinal: u32) {
        let view = self.array_view(array);
        self.assume(format_args!("n6_element_valid(&{view}, {element})"));
        let refetch = self.phys.refetch();
        writeln!(self.body, "{{ if (entry->arrays[{array}].width) {{ const N3RegionArrayPageV2 *page = {view}.view->pages + {element}.index / 64;").unwrap();
        writeln!(self.body, "if (!page->words) {{ N6_STATUS(n6_backup_array(ctx, entry->arrays[{array}].index, {element}.index / 64), {site}, {ordinal});").unwrap();
        writeln!(self.body, "{refetch}page = {view}.view->pages + {element}.index / 64; }}").unwrap();
        writeln!(self.body, "uint64_t *address = page->words + {element}.index % 64 * entry->arrays[{array}].width;").unwrap();
        super::super::copy(&mut self.body, "address", source, count);
        writeln!(self.body, "}} }}").unwrap();
    }

    /// 资源数组下标投影：元素位置带上此刻的代数与见证，供以后的有效性检查用。
    pub(super) fn phys_index(&mut self, array: usize, element: &str, index: &str) {
        let view = self.array_view(array);
        self.assume(format_args!("n6_array_parent(&{view}) && (size_t)(int32_t){index} < *{view}.view->len"));
        writeln!(self.body, "{{ const size_t at = (size_t)(int32_t){index};").unwrap();
        writeln!(self.body, "{element} = (N3RegionElementV2){{at, {view}.view->epoch, {view}.view->pages[at / 64].stamps[at % 64]}}; }}").unwrap();
    }

    /// 资源数组追加：与 `n3_region_v2_array_push` 同义，视图取地址值；尾页满时经回调追加，返回后重取地址。
    pub(super) fn phys_push(&mut self, array: usize, item: &str, site: usize, ordinal: u32) {
        let view = self.array_view(array);
        self.assume(format_args!("n6_array_parent(&{view})"));
        let refetch = self.phys.refetch();
        writeln!(self.body, "{{ const N3RegionArrayViewV2 *view = {view}.view; const size_t at = *view->len, width = entry->arrays[{array}].width;").unwrap();
        writeln!(self.body, "if (at < view->tail.limit) {{ const size_t row = at % 64; for (size_t word = 0; word < width; ++word) view->tail.words[row * width + word] = {item}[word];").unwrap();
        writeln!(self.body, "view->tail.stamps[row] = ++*ctx->witness; *view->len = at + 1; }}").unwrap();
        writeln!(self.body, "else {{ N6_STATUS(n6_push_array(ctx, entry->arrays[{array}].index, {item}), {site}, {ordinal});\n{refetch}}} }}").unwrap();
    }

    pub(super) fn phys_len(&mut self, array: usize, output: &str) {
        let view = self.array_view(array);
        self.assume(format_args!("n6_array_parent(&{view})"));
        writeln!(self.body, "{output} = *{view}.view->len;").unwrap();
    }
}
