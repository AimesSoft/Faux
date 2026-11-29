use faux_exec::{abi::{Layout, QueryAccess, Ty}, ir::{Builtin as Intrinsic, Op, Program, Site}, number::{Number, NumericOp, Overflow}};
use faux_runtime::{Kind, RegionArrayV2, RegionFieldV2, RegionSumV2, RuntimeIds};
use std::{collections::{BTreeMap, BTreeSet}, fmt::Write};

#[derive(Clone)]
struct WorldPlace {
    kind: Kind,
    path: Vec<u32>,
    entity: String,
    install: String,
}

#[derive(Clone)]
enum Slot {
    Words(String),
    World(WorldPlace),
    Literal(serde_json::Value),
    /// 冻结表的一行：运行时键与各键对应的字面量行，字段投影按键分派。
    Table(String, Vec<(u64, serde_json::Value)>),
    Cursor(usize),
    /// 冻结表游标：位置变量和冻结的各项。
    Frozen(String, Vec<serde_json::Value>),
    /// 资源数组元素：数组计划序号与原 Index 位点签发的元素见证。
    Element(usize, String),
}

/// 一个区域入口的降级结果。根入口无参数；调用入口由旧路径经宿主桥进入，
/// 参数与返回值按字槽平铺，实体字为逻辑出生号。
pub(super) struct Lowering {
    pub target: String,
    /// 段根由外壳直接进入；否则是旧路径调用者经桥进入的同步调用入口。
    pub root: bool,
    pub symbol: String,
    pub source: String,
    pub fields: Vec<(Kind, Vec<u32>, usize)>,
    pub sums: Vec<(Kind, Vec<u32>)>,
    pub arrays: Vec<(u32, Vec<u32>, usize)>,
    pub components: Vec<u32>,
    pub queries: Vec<faux_runtime::Query>,
    pub paths: Vec<(Kind, Vec<u32>)>,
    pub sites: Vec<Site>,
    pub optional_tags: Option<[u32; 2]>,
    pub params: Vec<String>,
    pub param_words: usize,
    pub result: String,
    pub result_words: usize,
}

struct Emitter<'a> {
    program: &'a Program,
    ids: &'a RuntimeIds,
    image: Lowering,
    serial: usize,
    stack: Vec<String>,
    cased: BTreeSet<String>,
    written: BTreeSet<String>,
}

type Lowered<T> = Result<T, &'static str>;

pub(super) fn prelude() -> &'static str {
    include_str!("hosted.c")
}

impl Lowering {
    pub(super) fn compile(program: &Program, ids: &RuntimeIds, target: &str, index: usize, root: bool) -> Lowered<Self> {
        let region = program.regions.get(target).ok_or("没有执行形")?;
        let symbol = format!("n6_hosted_{index}");
        let mut emitter = Emitter {
            program, ids, serial: 0, stack: vec![], cased: BTreeSet::new(), written: BTreeSet::new(),
            image: Self {
                target: target.into(), root, symbol: symbol.clone(), source: String::new(), fields: vec![], components: vec![],
                sums: vec![], arrays: vec![], queries: vec![], paths: vec![], sites: vec![], optional_tags: None,
                params: vec![], param_words: 0, result: region.header.signature.result.clone(), result_words: 0,
            },
        };
        let mut slots = BTreeMap::new();
        for (key, ty) in &region.header.signature.params {
            let Ty::Value(layout) = ty else { return Err("区域调用入口的参数须为值"); };
            slots.insert(key.clone(), Slot::Words(format!("(entry->params + {})", emitter.image.param_words)));
            emitter.image.param_words += emitter.width(layout)?;
            emitter.image.params.push(layout.clone());
        }
        emitter.image.result_words = emitter.width(&region.header.signature.result)?;
        let mut body = String::new();
        emitter.function(&mut body, target, slots, "entry->result")?;
        if emitter.cased.intersection(&emitter.written).next().is_some() {
            return Err("局部和型的分支投影之后又写入该局部，尚未接分支见证");
        }
        emitter.image.source = format!("\nN6_EXPORT uint32_t {symbol}(const N3RegionContextV2 *ctx, void *data) {{\n    N6Entry *entry = data;\n    size_t active = SIZE_MAX;\n{body}return N3_OK;\n}}\n");
        Ok(emitter.image)
    }
}

fn intern<T: PartialEq>(items: &mut Vec<T>, item: T) -> usize {
    items.iter().position(|old| *old == item).unwrap_or_else(|| {
        items.push(item);
        items.len() - 1
    })
}

/// 字槽表达式所属的局部数组名，如 `(local12 + 1)` 属于 `local12`。
fn root(expr: &str) -> String {
    expr.trim_start_matches('(').chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect()
}

fn int_type(bits: u8, signed: bool) -> String {
    format!("{}int{bits}_t", if signed { "" } else { "u" })
}

/// 数字字按语义位宽扩成 `__int128` 的精确值。
fn wide(number: Number, raw: &str) -> Lowered<String> {
    Ok(match number {
        Number::Integer { bits, signed, .. } => format!("((__int128)({}){raw})", int_type(bits, signed)),
        Number::Fix => format!("((__int128)(int64_t){raw})"),
        _ => return Err("浮点数尚未支持"),
    })
}

/// 比较和取最值时的 C 类型；定点数按有符号 64 位比较。
fn order_type(number: Number) -> Lowered<String> {
    Ok(match number {
        Number::Integer { bits, signed, .. } => int_type(bits, signed),
        Number::Fix => "int64_t".into(),
        _ => return Err("浮点比较尚未支持"),
    })
}

impl Emitter<'_> {
    fn optional_tags(&mut self) -> Lowered<[u32; 2]> {
        let tags = [self.ids.variants.resolve("some").ok_or("可选值缺 some")?,
            self.ids.variants.resolve("none").ok_or("可选值缺 none")?];
        self.image.optional_tags = Some(tags);
        Ok(tags)
    }

    fn fresh(&mut self, prefix: &str) -> String {
        self.serial += 1;
        format!("{prefix}{}", self.serial)
    }

    fn width(&self, layout: &str) -> Lowered<usize> {
        match &self.program.config.layouts[layout] {
            Layout::Record(fields) => fields.values().try_fold(0, |sum, ty| Ok(sum + self.width(ty)?)),
            Layout::Sum(arms) => arms.values().try_fold(1, |size, ty| Ok(size.max(1 + self.width(ty)?))),
            Layout::Entity | Layout::RegistryId(_) | Layout::Bool => Ok(1),
            layout if Number::of(layout).is_some() => Ok(1),
            _ => Err("没有固定字布局"),
        }
    }

    fn words(&self, layout: &str, value: &serde_json::Value) -> Lowered<Vec<u64>> {
        Ok(match &self.program.config.layouts[layout] {
            Layout::Record(fields) => {
                let mut words = vec![];
                for (name, ty) in fields { words.extend(self.words(ty, &value[name])?); }
                words
            }
            Layout::Sum(arms) => {
                let (tag, value) = value.as_object().and_then(|fields| fields.iter().next()).ok_or("和型字面量无分支")?;
                let mut words = vec![u64::from(self.ids.variants.resolve(tag).ok_or("和型分支未编号")?)];
                words.extend(self.words(&arms[tag], value)?);
                words.resize(self.width(layout)?, 0);
                words
            }
            Layout::RegistryId(_) => vec![u64::from(self.ids.entries.resolve(value.as_str().ok_or("表项不是名字")?).ok_or("表项未编号")?)],
            Layout::Bool => vec![u64::from(value.as_bool().ok_or("字面量不是布尔")?)],
            layout if Number::of(layout).is_some() => {
                let raw = value.as_u64().or_else(|| value.as_i64().map(|n| n as u64)).ok_or("字面量不是数字字")?;
                vec![match Number::of(layout).unwrap() {
                    Number::Integer { bits, .. } => raw & (u64::MAX >> (64 - bits)),
                    _ => raw,
                }]
            }
            _ => return Err("字面量没有固定字布局"),
        })
    }

    fn field(&mut self, place: &WorldPlace, layout: &str) -> Lowered<String> {
        if !self.flat(layout) { return Err("区域平铺字段不能包含分支见证"); }
        let width = self.width(layout)?;
        let field = intern(&mut self.image.fields, (place.kind, place.path.clone(), width));
        Ok(format!("entry->fields[{field}]"))
    }

    fn flat(&self, layout: &str) -> bool {
        match &self.program.config.layouts[layout] {
            Layout::Sum(_) => false,
            Layout::Record(fields) => fields.values().all(|ty| self.flat(ty)),
            _ => self.width(layout).is_ok(),
        }
    }

    fn component(&mut self, kind: Kind) -> Lowered<String> {
        let Kind::Component(id) = kind else { return Err("组件列需要组件编号"); };
        let index = intern(&mut self.image.components, id);
        Ok(format!("entry->components[{index}]"))
    }

    /// 在原读取位点把世界值按会话布局读成字槽：平铺区间一次读，定长和型只读活动分支，
    /// 含和型的记录逐字段读。实体字原样是逻辑出生号。
    fn read_world(&mut self, body: &mut String, place: &WorldPlace, layout: &str, dst: &str, site: usize, ordinal: u32) -> Lowered<()> {
        if self.flat(layout) {
            let width = self.width(layout)?;
            let field = self.field(place, layout)?;
            writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_read(ctx, {field}, n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
            copy(body, dst, "address", width);
            writeln!(body, "}}").unwrap();
            return Ok(());
        }
        match self.program.config.layouts[layout].clone() {
            Layout::Sum(arms) => {
                if !arms.values().all(|ty| self.flat(ty)) { return Err("区域和型载荷必须平铺"); }
                let width = self.width(layout)?;
                let sum = intern(&mut self.image.sums, (place.kind, place.path.clone()));
                writeln!(body, "{{ const uint64_t *address; N6_STATUS(n3_region_v2_read_sum(ctx, entry->sums[{sum}], n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
                writeln!(body, "{dst}[0] = address[0]; switch (address[0]) {{").unwrap();
                for (tag, arm) in &arms {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    let payload = self.width(arm)?;
                    writeln!(body, "case {tag}:").unwrap();
                    copy(body, &format!("({dst} + 1)"), "address + 1", payload);
                    for index in 1 + payload..width {
                        writeln!(body, "{dst}[{index}] = 0;").unwrap();
                    }
                    writeln!(body, "break;").unwrap();
                }
                writeln!(body, "default: __builtin_unreachable(); }} }}").unwrap();
                Ok(())
            }
            Layout::Record(fields) => {
                let mut offset = 0;
                for (name, ty) in &fields {
                    let mut child = place.clone();
                    child.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                    self.read_world(body, &child, ty, &format!("({dst} + {offset})"), site, ordinal)?;
                    offset += self.width(ty)?;
                }
                Ok(())
            }
            _ => Err("该世界值不能读成固定字"),
        }
    }

    fn function(&mut self, out: &mut String, name: &str, mut slots: BTreeMap<String, Slot>, result: &str) -> Lowered<()> {
        if self.stack.iter().any(|active| active == name) { return Err("同步展开不支持递归"); }
        let region = self.program.regions.get(name).ok_or("没有被调执行形")?;
        if region.header.owner.is_some() || region.header.lower.is_some() { return Err("区域不支持织入边界"); }
        self.stack.push(name.into());
        let label = self.fresh("body");
        let layout = |slot: &str| super::layout_id(super::slot_type(region, slot));
        let get = |slots: &BTreeMap<String, Slot>, key: &str| slots.get(key).cloned().ok_or("操作引用未定义的槽");
        let val = |slots: &BTreeMap<String, Slot>, key: &str| match get(slots, key)? {
            Slot::Words(value) => Ok(value),
            _ => Err("操作需要固定值"),
        };
        let mut declared = String::new();
        for (key, ty) in &region.header.slots {
            if let Ty::Value(layout) = ty && let Ok(width) = self.width(layout) {
                let value = self.fresh("value");
                writeln!(declared, "uint64_t {value}[{}];", width.max(1)).unwrap();
                slots.insert(key.clone(), Slot::Words(value));
            }
        }
        let labels = region.steps.iter().enumerate().map(|(pc, step)| (step.site.to_string(), pc)).collect::<BTreeMap<_, _>>();
        let target = |site: &str| format!("{label}_{}", labels[site]);
        let mut body = String::new();
        for (pc, step) in region.steps.iter().enumerate() {
            let site = intern(&mut self.image.sites, step.site.clone());
            let ordinal = step.site.ordinal;
            let fault = |code: &str| format!("n3_region_v2_fault(ctx, {code}, {site}, {ordinal})");
            let phase = |phase| Site { node: step.site.node.clone(), ordinal: step.site.ordinal + phase };
            let mut charge = |body: &mut String, phase, force| {
                let point = if phase == 0 { site } else { intern(&mut self.image.sites, phase_site(&step.site, phase)) };
                writeln!(body, "N6_CHARGE({point}, {}, {force});", step.site.ordinal + phase).unwrap();
            };
            let body = &mut body;
            writeln!(body, "{label}_{pc}:;").unwrap();
            use Op::*;
            match &step.op {
                Mark => (),
                Charge(_) => charge(body, 0, 1),
                Jump(to) => writeln!(body, "goto {};", target(to)).unwrap(),
                Back(to) => {
                    charge(body, 0, 0);
                    writeln!(body, "goto {};", target(to)).unwrap();
                }
                Branch(test, yes, no) => writeln!(body, "if ({}[0]) goto {}; else goto {};", val(&slots, test)?, target(yes), target(no)).unwrap(),
                Return(src) => {
                    copy(body, result, &val(&slots, src)?, self.width(layout(src))?);
                    writeln!(body, "goto {label}_end;").unwrap();
                }
                Call(dst, callee, args) => {
                    let callee_region = self.program.regions.get(callee).ok_or("没有被调执行形")?;
                    let exclusive = callee_region.header.signature.params.iter().filter(|(_, ty)| matches!(ty, Ty::Inout(_)))
                        .map(|(key, _)| get(&slots, args.get(key).ok_or("实参未齐")?)).collect::<Lowered<Vec<_>>>()?;
                    for (index, left) in exclusive.iter().enumerate() {
                        for right in &exclusive[..index] {
                            writeln!(body, "{}", overlap(left, right, &fault("N6_OVERLAPPING"))?).unwrap();
                        }
                    }
                    charge(body, 1, 0);
                    let bindings = callee_region.header.signature.params.iter().map(|(key, ty)| {
                        let source = args.get(key).ok_or("实参未齐")?;
                        if matches!(ty, Ty::Value(_)) {
                            let temporary = self.fresh("param");
                            let width = self.width(layout(source))?;
                            writeln!(declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
                            copy(body, &temporary, &val(&slots, source)?, width);
                            Ok((key.clone(), Slot::Words(temporary)))
                        } else {
                            Ok((key.clone(), get(&slots, source)?))
                        }
                    }).collect::<Lowered<BTreeMap<_, _>>>()?;
                    self.function(body, callee, bindings, &val(&slots, dst)?)?;
                }
                Int(dst, number) => writeln!(body, "{}[0] = UINT32_C({});", val(&slots, dst)?, *number as u32).unwrap(),
                Copy(dst, src) => copy(body, &val(&slots, dst)?, &val(&slots, src)?, self.width(layout(dst))?),
                Local(dst, src) | ReadOnlyLocal(dst, src) => {
                    let place = match get(&slots, src)? {
                        Slot::Words(source) => {
                            let temporary = self.fresh("local");
                            let width = self.width(layout(src))?;
                            writeln!(declared, "uint64_t {temporary}[{}];", width.max(1)).unwrap();
                            copy(body, &temporary, &source, width);
                            Slot::Words(temporary)
                        }
                        table @ Slot::Table(..) => table,
                        _ => return Err("局部初始化需要固定值或冻结表行"),
                    };
                    slots.insert(dst.clone(), place);
                }
                Resource(dst, name) => {
                    let place = if let Some(literal) = name.strip_prefix("$literal:") {
                        let (_, value) = serde_json::from_str::<(String, _)>(literal).map_err(|_| "字面量格式错误")?;
                        Slot::Literal(value)
                    } else {
                        Slot::World(WorldPlace { kind: Kind::Resource(self.ids.resources.resolve(name).ok_or("资源未编号")?), path: vec![], entity: "0".into(), install: "1".into() })
                    };
                    slots.insert(dst.clone(), place);
                }
                EntityComponent(dst, src, kind, true) => {
                    let kind = Kind::Component(self.ids.components.resolve(kind).ok_or("组件未编号")?);
                    let entity = self.fresh("born");
                    let install = self.fresh("stamp");
                    let column = self.component(kind)?;
                    writeln!(declared, "uint64_t {entity}, {install};").unwrap();
                    writeln!(body, "{entity} = n6_row(entry, {}[0]); {install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));\nif (!{install}) return {};", val(&slots, src)?, fault("N3_INVALID_LOCATION")).unwrap();
                    slots.insert(dst.clone(), Slot::World(WorldPlace { kind, path: vec![], entity, install }));
                }
                ProbeComponent(dst, src, name) => {
                    let id = self.ids.components.resolve(name).ok_or("组件未编号")?;
                    let kind = Kind::Component(id);
                    let Layout::Sum(arms) = &self.program.config.layouts[layout(dst)] else { return Err("组件探测结果不是可选值"); };
                    let some = arms.get("some").ok_or("组件探测结果缺 some")?.clone();
                    let [some_tag, none_tag] = self.optional_tags()?;
                    let entity = self.fresh("born");
                    let install = self.fresh("stamp");
                    let column = self.component(kind)?;
                    let output = val(&slots, dst)?;
                    writeln!(declared, "uint64_t {entity}, {install};").unwrap();
                    writeln!(body, "{entity} = n6_row(entry, {}[0]); {install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));", val(&slots, src)?).unwrap();
                    writeln!(body, "if (!{install}) {{ {output}[0] = {none_tag}; }} else {{ {output}[0] = {some_tag};").unwrap();
                    let place = WorldPlace { kind, path: vec![], entity, install };
                    self.read_world(body, &place, &some, &format!("({output} + 1)"), site, ordinal)?;
                    writeln!(body, "}}").unwrap();
                }
                Field(dst, base, name) => {
                    let place = match get(&slots, base)? {
                        Slot::World(mut place) => {
                            let array = matches!(self.program.config.layouts[layout(dst)], Layout::FixedArray(..) | Layout::Array(_));
                            let root_level = place.path.is_empty();
                            if root_level {
                                if let Kind::Component(_) = place.kind {
                                    if array { return Err("组件数组尚无区域计划"); }
                                    let column = self.component(place.kind)?;
                                    writeln!(body, "if (n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {})) != {}) return {};", place.entity, place.install, fault("N3_INVALID_LOCATION")).unwrap();
                                }
                            } else {
                                if array { return Err("嵌套数组尚无区域计划"); }
                                let parent = self.field(&place, layout(base))?;
                                writeln!(body, "N6_CHECK(n3_region_v2_checked(ctx, {parent}, n3_region_v2_entity(ctx, {}), {}, &slot_index), {site}, {ordinal});", place.entity, place.install).unwrap();
                            }
                            place.path.push(self.ids.fields.resolve(name).ok_or("字段未编号")?);
                            if array && root_level && let Kind::Resource(resource) = place.kind {
                                let array = self.array(resource, &place.path, layout(dst))?;
                                writeln!(body, "if (n3_region_v2_check_array_root(ctx, entry->arrays[{array}])) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                            }
                            Slot::World(place)
                        }
                        Slot::Words(base_words) => Slot::Words(format!("({base_words} + {})", self.offset(layout(base), name)?)),
                        Slot::Table(key, rows) => {
                            let rows = rows.iter().map(|(case, row)| (*case, row[name].clone())).collect::<Vec<_>>();
                            if self.width(layout(dst)).is_ok() {
                                let output = self.fresh("table_field");
                                writeln!(declared, "uint64_t {output}[{}];", self.width(layout(dst))?.max(1)).unwrap();
                                self.select(body, &key, &rows, layout(dst), &output)?;
                                Slot::Words(output)
                            } else {
                                Slot::Table(key, rows)
                            }
                        }
                        _ => return Err("不支持该父位置的字段投影"),
                    };
                    slots.insert(dst.clone(), place);
                }
                Index(dst, base, index) => {
                    let Slot::World(place) = get(&slots, base)? else { return Err("区域下标仅支持世界数组"); };
                    let Kind::Resource(resource) = place.kind else { return Err("区域下标仅支持资源数组"); };
                    let array = self.array(resource, &place.path, layout(base))?;
                    let element = self.fresh("element");
                    writeln!(declared, "N3RegionElementV2 {element};").unwrap();
                    let at = wide(self.number(layout(index))?, &format!("{}[0]", val(&slots, index)?))?;
                    // 与参考实现同序：先把下标收成 i32，再验父位置，最后查界。
                    writeln!(body, "{{ __int128 at = {at}; if (at < INT32_MIN || at > INT32_MAX) return {};", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    writeln!(body, "if (n3_region_v2_check_array_parent(ctx, entry->arrays[{array}])) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    writeln!(body, "if (at < 0 || n3_region_v2_array_index(ctx, entry->arrays[{array}], (int32_t)at, &{element})) return {}; }}", fault("N6_OUT_OF_BOUNDS")).unwrap();
                    slots.insert(dst.clone(), Slot::Element(array, element));
                }
                Case(dst, base, tag) => {
                    let base = val(&slots, base)?;
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "if ({base}[0] != {tag}) return {};", fault("N3_INVALID_LOCATION")).unwrap();
                    self.cased.insert(root(&base));
                    slots.insert(dst.clone(), Slot::Words(format!("({base} + 1)")));
                }
                IsCase(dst, src, tag) => {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "{}[0] = {}[0] == {tag};", val(&slots, dst)?, val(&slots, src)?).unwrap();
                }
                Read(dst, src) => {
                    let dst = val(&slots, dst)?;
                    let width = self.width(layout(src))?;
                    match get(&slots, src)? {
                        Slot::Words(src) => copy(body, &dst, &src, width),
                        Slot::Literal(value) => assign(body, &dst, self.words(layout(src), &value)?),
                        Slot::World(place) => self.read_world(body, &place, layout(src), &dst, site, ordinal)?,
                        Slot::Table(key, rows) => self.select(body, &key, &rows, layout(src), &dst)?,
                        Slot::Element(..) => return Err("资源数组元素读取尚无区域入口"),
                        _ => return Err("该位置不能读成固定值"),
                    }
                }
                Write(dst, src) => {
                    let src_value = val(&slots, src)?;
                    let width = self.width(layout(src))?;
                    match get(&slots, dst)? {
                        Slot::World(place) => {
                            let field = self.field(&place, layout(dst))?;
                            writeln!(body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_write(ctx, {field}, n3_region_v2_entity(ctx, {}), {}, &address), {site}, {ordinal});", place.entity, place.install).unwrap();
                            copy(body, "address", &src_value, width);
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::Element(array, element) => {
                            writeln!(body, "{{ uint64_t *address; N6_STATUS(n3_region_v2_array_write(ctx, entry->arrays[{array}], {element}, &address), {site}, {ordinal});").unwrap();
                            copy(body, "address", &src_value, width);
                            writeln!(body, "}}").unwrap();
                        }
                        Slot::Words(local) => {
                            self.written.insert(root(&local));
                            copy(body, &local, &src_value, width);
                        }
                        _ => return Err("该位置不支持写入"),
                    }
                }
                IntegerRepr(dst, src) => { slots.insert(dst.clone(), get(&slots, src)?); }
                PackRecord(dst, fields) => {
                    let dst_value = val(&slots, dst)?;
                    for (key, src) in fields {
                        let ptr = format!("({dst_value} + {})", self.offset(layout(dst), key)?);
                        copy(body, &ptr, &val(&slots, src)?, self.width(layout(src))?);
                    }
                }
                PackSum(dst, tag, src) => {
                    let dst_value = val(&slots, dst)?;
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    writeln!(body, "{dst_value}[0] = {tag};").unwrap();
                    copy(body, &format!("({dst_value} + 1)"), &val(&slots, src)?, self.width(layout(src))?);
                }
                Equal(dst, left, right, not) => {
                    let equals = self.equals(layout(left), &val(&slots, left)?, &val(&slots, right)?)?;
                    writeln!(body, "{}[0] = {}({equals});", val(&slots, dst)?, if *not { "!" } else { "" }).unwrap();
                }
                RegistryLookup(dst, src, rows) => {
                    let key = self.fresh("key");
                    let input = val(&slots, src)?;
                    writeln!(declared, "uint64_t {key};").unwrap();
                    writeln!(body, "{key} = {input}[0];").unwrap();
                    let rows = rows.iter().map(|(entry, row)| Ok((u64::from(self.ids.entries.resolve(entry).ok_or("冻结表项未编号")?), row.clone())))
                        .collect::<Lowered<Vec<_>>>()?;
                    slots.insert(dst.clone(), Slot::Table(key, rows));
                }
                OpenFrozen(dst, _, items) => {
                    let position = self.fresh("frozen");
                    writeln!(declared, "uint64_t {position};").unwrap();
                    writeln!(body, "{position} = 0;").unwrap();
                    slots.insert(dst.clone(), Slot::Frozen(position, items.clone()));
                }
                AdvanceFrozen(cursor, dst, end) => {
                    let Slot::Frozen(position, items) = get(&slots, cursor)? else { return Err("冻结表推进需要冻结游标"); };
                    writeln!(body, "if ({position} >= {}) goto {};", items.len(), target(end)).unwrap();
                    if let Some(dst) = dst {
                        let rows = items.iter().enumerate().map(|(index, item)| (index as u64, item.clone())).collect::<Vec<_>>();
                        if let Ok(Slot::Words(output)) = get(&slots, dst) {
                            self.select(body, &position, &rows, layout(dst), &output)?;
                        } else {
                            let key = self.fresh("item");
                            writeln!(declared, "uint64_t {key};").unwrap();
                            writeln!(body, "{key} = {position};").unwrap();
                            slots.insert(dst.clone(), Slot::Table(key, rows));
                        }
                    }
                    writeln!(body, "{position} += 1;").unwrap();
                }
                OpenQuery(dst, terms, pairs) => {
                    let mut query = faux_runtime::Query::default();
                    for (key, access) in terms {
                        let id = self.ids.components.resolve(key).ok_or("查询组件未编号")?;
                        match access {
                            QueryAccess::Read | QueryAccess::Write => query.required.push(id),
                            QueryAccess::Without => query.without.push(id),
                            QueryAccess::Optional => return Err("区域查询尚不支持可选项"),
                        }
                    }
                    let index = self.image.queries.len();
                    self.image.queries.push(query);
                    if *pairs {
                        writeln!(body, "N6_HOST(6, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal});").unwrap();
                    } else {
                        writeln!(body, "N6_HOST(1, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index};").unwrap();
                    }
                    slots.insert(dst.clone(), Slot::Cursor(index));
                }
                AdvanceQuery(cursor, bindings, end) => {
                    let Slot::Cursor(index) = get(&slots, cursor)? else { return Err("推进操作需要已冻结游标"); };
                    let Ty::QueryCursor(terms, pairs) = super::slot_type(region, cursor) else { return Err("查询游标类型不符"); };
                    let rows = if *pairs {
                        let pair = self.fresh("pair");
                        writeln!(declared, "uint64_t {pair}[3];").unwrap();
                        writeln!(body, "N6_HOST(7, {index}, 0, 0, 0, 0, {pair}, {site}, {ordinal}); if (!{pair}[0]) goto {};", target(end)).unwrap();
                        vec![format!("{pair}[1]"), format!("{pair}[2]")]
                    } else {
                        writeln!(body, "if (active != {index}) {{ N6_HOST(2, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index}; }}").unwrap();
                        let row = self.fresh("row");
                        writeln!(declared, "uint64_t {row};").unwrap();
                        writeln!(body, "{row} = n6_advance(ctx); if (!{row}) goto {};", target(end)).unwrap();
                        vec![row]
                    };
                    let mut bindings = bindings.iter();
                    for row in rows {
                        let entity = self.fresh("born");
                        writeln!(declared, "uint64_t {entity};").unwrap();
                        writeln!(body, "{entity} = {row};").unwrap();
                        if let Some(dst) = bindings.next().ok_or("查询绑定不齐")? {
                            writeln!(body, "{}[0] = n6_logical(entry, {entity});", val(&slots, dst)?).unwrap();
                        }
                        for (key, access) in terms {
                            if matches!(access, QueryAccess::Without) { continue; }
                            let dst = bindings.next().ok_or("查询绑定不齐")?;
                            let kind = Kind::Component(self.ids.components.resolve(key).ok_or("查询组件未编号")?);
                            let column = self.component(kind)?;
                            let install = self.fresh("stamp");
                            writeln!(declared, "uint64_t {install};").unwrap();
                            // 到达时已按冻结安装号复核，当前安装号即候选安装号。
                            writeln!(body, "{install} = n3_region_v2_component(ctx, {column}, n3_region_v2_entity(ctx, {entity}));").unwrap();
                            if let Some(dst) = dst {
                                slots.insert(dst.clone(), Slot::World(WorldPlace { kind, path: vec![], entity: entity.clone(), install }));
                            }
                        }
                    }
                }
                OpenEntities(dst, keys) => {
                    let required = keys.iter().map(|key| self.ids.components.resolve(key).ok_or("查询组件未编号")).collect::<Lowered<Vec<_>>>()?;
                    let index = self.image.queries.len();
                    self.image.queries.push(faux_runtime::Query { required, ..Default::default() });
                    writeln!(body, "N6_HOST(1, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index};").unwrap();
                    slots.insert(dst.clone(), Slot::Cursor(index));
                }
                AdvanceEntity(dst, cursor) => {
                    let Slot::Cursor(index) = get(&slots, cursor)? else { return Err("推进操作需要已冻结游标"); };
                    let dst_value = val(&slots, dst)?;
                    let [some, none] = self.optional_tags()?;
                    writeln!(body, "if (active != {index}) {{ N6_HOST(2, {index}, 0, 0, 0, 0, NULL, {site}, {ordinal}); active = {index}; }}").unwrap();
                    writeln!(body, "{{ uint64_t row = n6_advance(ctx); {dst_value}[0] = row ? {some} : {none}; {dst_value}[1] = row ? n6_logical(entry, row) : 0; }}").unwrap();
                }
                Destroy(src) => writeln!(body, "N6_HOST(3, 0, {}[0], 0, 0, 0, NULL, {site}, {ordinal});", val(&slots, src)?).unwrap(),
                ProbeIndex(dst, base, key) | Put(base, key, dst) => {
                    let Slot::World(place) = get(&slots, base)? else { return Err("动态表必须位于世界"); };
                    let Layout::RegistryMap(_, item) = &self.program.config.layouts[layout(base)] else { return Err("仅支持注册表键的动态表"); };
                    if !matches!(self.program.config.layouts[item], Layout::I32) { return Err("仅支持 i32 动态表项"); }
                    let path = intern(&mut self.image.paths, (place.kind, place.path));
                    let key = val(&slots, key)?;
                    let value = val(&slots, dst)?;
                    if matches!(step.op, ProbeIndex(..)) {
                        self.optional_tags()?;
                        writeln!(body, "N6_HOST(4, {path}, {}, {}, {key}[0], 0, {value}, {site}, {ordinal});", place.entity, place.install).unwrap();
                    } else {
                        writeln!(body, "N6_HOST(5, {path}, {}, {}, {key}[0], {value}[0], NULL, {site}, {ordinal});", place.entity, place.install).unwrap();
                    }
                }
                Numeric(dst, op, left, right) => {
                    let expr = self.numeric(body, layout(left), layout(right), *op, &val(&slots, left)?, &val(&slots, right)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Convert(dst, src) => {
                    let expr = self.convert(body, layout(src), layout(dst), &val(&slots, src)?, &fault)?;
                    writeln!(body, "{}[0] = {expr};", val(&slots, dst)?).unwrap();
                }
                Builtin(dst, builtin, args, metered) => {
                    if *metered { charge(body, 1, 0); }
                    let site = if *metered { intern(&mut self.image.sites, phase(2)) } else { site };
                    let ordinal = ordinal + 2 * u32::from(*metered);
                    let fault = |code: &str| format!("n3_region_v2_fault(ctx, {code}, {site}, {ordinal})");
                    let program = self.program;
                    let number = |slot: &str| Number::of(&program.config.layouts[layout(slot)]).ok_or("内建函数需要数字");
                    let result = match (builtin, args.as_slice()) {
                        (Intrinsic::Floor, [src]) if number(src)? == Number::Fix => format!("({}[0] & UINT64_C(18446744069414584320))", val(&slots, src)?),
                        (Intrinsic::SinTurns | Intrinsic::CosTurns, [src]) if number(src)? == Number::Fix => {
                            let shift = if *builtin == Intrinsic::CosTurns { " + (UINT64_C(1) << 30)" } else { "" };
                            format!("n6_sin_turns({}[0]{shift})", val(&slots, src)?)
                        }
                        (Intrinsic::Abs, [src]) => {
                            let value = val(&slots, src)?;
                            match number(src)? {
                                Number::Fix => {
                                    writeln!(body, "if ((int64_t){value}[0] == INT64_MIN) return {};", fault("N6_OVERFLOW")).unwrap();
                                    format!("(uint64_t)((int64_t){value}[0] < 0 ? -(int64_t){value}[0] : (int64_t){value}[0])")
                                }
                                Number::Integer { bits, signed, overflow } => {
                                    let magnitude = self.fresh("magnitude");
                                    let exact = wide(number(src)?, &format!("{value}[0]"))?;
                                    writeln!(body, "__int128 {magnitude} = {exact} < 0 ? -{exact} : {exact};").unwrap();
                                    self.fit(body, &magnitude, bits, signed, overflow, &fault)?
                                }
                                _ => return Err("浮点绝对值尚未支持"),
                            }
                        }
                        (Intrinsic::Min | Intrinsic::Max, [left, right]) => {
                            let ty = order_type(number(left)?)?;
                            let (left, right) = (val(&slots, left)?, val(&slots, right)?);
                            let (high, low) = if *builtin == Intrinsic::Max { (&left, &right) } else { (&right, &left) };
                            format!("(({ty}){left}[0] > ({ty}){right}[0] ? {high}[0] : {low}[0])")
                        }
                        (Intrinsic::Clamp, [src, low, high]) => {
                            let ty = order_type(number(src)?)?;
                            let (src, low, high) = (val(&slots, src)?, val(&slots, low)?, val(&slots, high)?);
                            let lower = self.fresh("lower");
                            writeln!(body, "uint64_t {lower} = ({ty}){src}[0] > ({ty}){low}[0] ? {src}[0] : {low}[0];").unwrap();
                            format!("(({ty}){lower} > ({ty}){high}[0] ? {high}[0] : {lower})")
                        }
                        _ => return Err("内建函数尚未支持"),
                    };
                    writeln!(body, "{}[0] = {result};", val(&slots, dst)?).unwrap();
                }
                _ => return Err("执行形操作尚未支持"),
            }
        }
        self.stack.pop();
        writeln!(out, "{{\n{declared}{body}{label}_end:;\n}}").unwrap();
        Ok(())
    }

    /// 按冻结表的运行时键选出一行字面量写进字槽。
    fn select(&self, body: &mut String, key: &str, rows: &[(u64, serde_json::Value)], layout: &str, output: &str) -> Lowered<()> {
        writeln!(body, "switch ({key}) {{").unwrap();
        for (case, row) in rows {
            writeln!(body, "case {case}:").unwrap();
            assign(body, output, self.words(layout, row)?);
            writeln!(body, "break;").unwrap();
        }
        writeln!(body, "default: __builtin_unreachable();\n}}").unwrap();
        Ok(())
    }

    /// 资源记录数组的装载计划：元素须为平铺定长记录。
    fn array(&mut self, resource: u32, path: &[u32], layout: &str) -> Lowered<usize> {
        let (Layout::FixedArray(item, _) | Layout::Array(item)) = &self.program.config.layouts[layout] else { return Err("区域下标的父位置不是数组"); };
        if !self.flat(item) || !matches!(self.program.config.layouts[item], Layout::Record(_)) { return Err("区域数组元素须为平铺记录"); }
        let width = self.width(item)?;
        Ok(intern(&mut self.image.arrays, (resource, path.to_vec(), width)))
    }

    fn offset(&self, layout: &str, field: &str) -> Lowered<usize> {
        let Layout::Record(fields) = &self.program.config.layouts[layout] else { return Err("字段父级不是记录"); };
        fields.range(..field.to_string()).try_fold(0, |sum, (_, ty)| Ok(sum + self.width(ty)?))
    }

    fn equals(&self, layout: &str, left: &str, right: &str) -> Lowered<String> {
        Ok(match &self.program.config.layouts[layout] {
            Layout::Record(fields) => {
                let mut terms = vec!["1".to_string()];
                let mut offset = 0;
                for ty in fields.values() {
                    terms.push(self.equals(ty, &format!("({left} + {offset})"), &format!("({right} + {offset})"))?);
                    offset += self.width(ty)?;
                }
                terms.join(" && ")
            }
            Layout::Sum(arms) => {
                let mut terms = vec!["0".to_string()];
                for (tag, ty) in arms {
                    let tag = self.ids.variants.resolve(tag).ok_or("分支未编号")?;
                    let payload = self.equals(ty, &format!("({left} + 1)"), &format!("({right} + 1)"))?;
                    terms.push(format!("({left}[0] == {tag} && ({payload}))"));
                }
                format!("{left}[0] == {right}[0] && ({})", terms.join(" || "))
            }
            Layout::Number(Number::F32 | Number::F64) => return Err("浮点比较尚未支持"),
            _ if self.width(layout)? == 1 => format!("{left}[0] == {right}[0]"),
            _ => return Err("值不支持比较"),
        })
    }

    fn number(&self, layout: &str) -> Lowered<Number> {
        Number::of(&self.program.config.layouts[layout]).ok_or("需要数字布局")
    }

    /// 把精确值收进目标整数：检查越界报溢出、回绕取低位、饱和取端点。结果是按位宽截断的字。
    fn fit(&mut self, body: &mut String, exact: &str, bits: u8, signed: bool, overflow: Overflow,
        fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let (low, high) = if signed { (format!("INT{bits}_MIN"), format!("INT{bits}_MAX")) } else { ("0".into(), format!("UINT{bits}_MAX")) };
        let truncate = format!("uint{bits}_t");
        Ok(match overflow {
            Overflow::Check => {
                writeln!(body, "if ({exact} < (__int128){low} || {exact} > (__int128){high}) return {};", fault("N6_OVERFLOW")).unwrap();
                format!("({truncate}){exact}")
            }
            Overflow::Wrap => format!("({truncate}){exact}"),
            Overflow::Saturate => format!("({truncate})({exact} < (__int128){low} ? (__int128){low} : {exact} > (__int128){high} ? (__int128){high} : {exact})"),
        })
    }

    fn numeric(&mut self, body: &mut String, layout: &str, rhs_layout: &str, op: NumericOp, left: &str, right: &str,
        fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let number = self.number(layout)?;
        let left = format!("{left}[0]");
        let right = format!("{right}[0]");
        use NumericOp::*;
        if op.comparison() {
            let token = match op { Eq => "==", Ne => "!=", Lt => "<", Le => "<=", Gt => ">", Ge => ">=", _ => unreachable!() };
            let ty = order_type(number)?;
            return Ok(format!("(({ty}){left} {token} ({ty}){right})"));
        }
        let value = self.fresh("arithmetic");
        Ok(match number {
            Number::Fix => match op {
                Add | Sub => {
                    let action = if op == Add { "add" } else { "sub" };
                    writeln!(body, "int64_t {value}; if (__builtin_{action}_overflow((int64_t){left}, (int64_t){right}, &{value})) return {};", fault("N6_OVERFLOW")).unwrap();
                    format!("(uint64_t){value}")
                }
                Mul | Div => {
                    if op == Div { writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap(); }
                    let exact = if op == Mul { format!("((__int128)(int64_t){left} * (int64_t){right}) >> 32") }
                        else { format!("((__int128)(int64_t){left} * ((__int128)1 << 32)) / (int64_t){right}") };
                    writeln!(body, "__int128 {value} = {exact}; if ({value} < INT64_MIN || {value} > INT64_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                    format!("(uint64_t)(int64_t){value}")
                }
                Rem => {
                    writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap();
                    format!("((int64_t){right} == -1 ? UINT64_C(0) : (uint64_t)((int64_t){left} % (int64_t){right}))")
                }
                _ => return Err("定点数不支持移位"),
            },
            Number::Integer { bits, signed, overflow } => {
                let ty = int_type(bits, signed);
                let truncate = format!("uint{bits}_t");
                match (op, overflow) {
                    (Add | Sub | Mul, Overflow::Check) => {
                        let action = match op { Add => "add", Sub => "sub", _ => "mul" };
                        writeln!(body, "{ty} {value}; if (__builtin_{action}_overflow(({ty}){left}, ({ty}){right}, &{value})) return {};", fault("N6_OVERFLOW")).unwrap();
                        format!("({truncate}){value}")
                    }
                    (Add | Sub | Mul, Overflow::Wrap) => {
                        let token = match op { Add => "+", Sub => "-", _ => "*" };
                        format!("({truncate})({left} {token} {right})")
                    }
                    (Div | Rem, Overflow::Check | Overflow::Wrap) => {
                        writeln!(body, "if (!{right}) return {};", fault("N6_DIVIDE_ZERO")).unwrap();
                        let token = if op == Div { "/" } else { "%" };
                        if !signed {
                            format!("({truncate})(({ty}){left} {token} ({ty}){right})")
                        } else if op == Rem {
                            format!("(({ty}){right} == -1 ? ({truncate})0 : ({truncate})(({ty}){left} {token} ({ty}){right}))")
                        } else if overflow == Overflow::Check {
                            writeln!(body, "if (({ty}){left} == INT{bits}_MIN && ({ty}){right} == -1) return {};", fault("N6_OVERFLOW")).unwrap();
                            format!("({truncate})(({ty}){left} / ({ty}){right})")
                        } else {
                            format!("(({ty}){right} == -1 ? ({truncate})(UINT64_C(0) - {left}) : ({truncate})(({ty}){left} / ({ty}){right}))")
                        }
                    }
                    (Shr, Overflow::Check | Overflow::Wrap) => {
                        let count = wide(self.number(rhs_layout)?, &right)?;
                        let exact = wide(number, &left)?;
                        writeln!(body, "__int128 {value} = {count}; {value} = {value} < 0 ? 0 : {value} > 127 ? 127 : {value};").unwrap();
                        format!("({truncate})({exact} >> (int){value})")
                    }
                    _ => return Err("整数操作或溢出方式尚未支持"),
                }
            }
            _ => return Err("浮点运算尚未支持"),
        })
    }

    fn convert(&mut self, body: &mut String, src: &str, dst: &str, value: &str, fault: &impl Fn(&str) -> String) -> Lowered<String> {
        let raw = format!("{value}[0]");
        let source = self.number(src)?;
        let target = self.number(dst)?;
        if source == target { return Ok(raw); }
        let whole = self.fresh("whole");
        let exact = match source {
            Number::Fix => format!("(__int128)((int64_t){raw} / INT64_C(4294967296))"),
            _ => wide(source, &raw)?,
        };
        writeln!(body, "__int128 {whole} = {exact};").unwrap();
        match target {
            Number::Integer { bits, signed, overflow } => self.fit(body, &whole, bits, signed, overflow, fault),
            Number::Fix => {
                writeln!(body, "if ({whole} < INT32_MIN || {whole} > INT32_MAX) return {};", fault("N6_OVERFLOW")).unwrap();
                Ok(format!("(uint64_t)((int64_t){whole} * INT64_C(4294967296))"))
            }
            _ => Err("浮点转换尚未支持"),
        }
    }
}

/// 两个可写实参的重叠门禁（A-4）：同根且静态路径互为前缀才可能重叠，比较根的出生号与安装号，不读世界。
/// 同根同路径的字段见证在区域里不会分叉，所以静态路径相合即见证相合。
fn overlap(left: &Slot, right: &Slot, fault: &str) -> Lowered<String> {
    Ok(match (left, right) {
        (Slot::World(left), Slot::World(right)) if left.kind == right.kind
            && (left.path.starts_with(&right.path) || right.path.starts_with(&left.path)) => match left.kind {
            Kind::Component(_) => format!("if ({} == {} && {} == {}) return {fault};", left.entity, right.entity, left.install, right.install),
            _ => format!("return {fault};"),
        },
        (Slot::Words(left), Slot::Words(right)) if root(left) == root(right) => return Err("同一局部的两个可写实参尚未支持"),
        (Slot::World(_) | Slot::Words(_), Slot::World(_) | Slot::Words(_)) => String::new(),
        _ => return Err("可写实参不是位置"),
    })
}

fn phase_site(site: &Site, phase: u32) -> Site {
    Site { node: site.node.clone(), ordinal: site.ordinal + phase }
}

fn copy(out: &mut String, dst: &str, src: &str, width: usize) {
    if width != 0 { writeln!(out, "memmove({dst}, {src}, {width} * sizeof(uint64_t));").unwrap(); }
}

fn assign(out: &mut String, dst: &str, words: Vec<u64>) {
    for (index, word) in words.into_iter().enumerate() {
        writeln!(out, "{dst}[{index}] = UINT64_C({word});").unwrap();
    }
}

#[repr(C)]
pub(super) struct Entry {
    pub fields: *const RegionFieldV2,
    pub sums: *const RegionSumV2,
    pub components: *const usize,
    pub arrays: *const RegionArrayV2,
    pub births: *const u64,
    pub births_len: usize,
    pub params: *const u64,
    pub result: *mut u64,
    pub metered: u32,
}

#[repr(C)]
pub(super) struct Operands {
    pub index: usize,
    pub born: u64,
    pub install: u64,
    pub key: u64,
    pub value: u64,
    pub output: *mut u64,
}
