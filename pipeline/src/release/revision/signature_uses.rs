//! 签名改到旧用法不能直接沿用时，没有改写的调用、函数值和补丁目标逐处与新签名比较。交换两个
//! 同类型的形参、改变字面量的推断类型，都能通过类型检查，但含义已经不同。作者改写这处引用，
//! 或者用 `confirm` 写明按新签名解释。
use super::signatures::root;
use super::*;
use ast::NodeId;
use faux::core::{Decl as Definition, Mode, Plan, PlanTarget, Slot, Ty};

/// 作者确认这些声明中没有改写的旧用法按新签名解释。只免去调用计划的比较，不写进归档，也不改变
/// 任何来源。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::release) struct Confirm {
    /// 改了签名的函数，接口的方法写作 `模块::接口.#interface.方法`。
    confirm: String,
    /// 写下旧用法的声明，用基础版中的地址。
    callers: Vec<String>,
}

/// 一处没有改写、在新签名下含义不同的旧用法。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::release) struct StaleUse {
    function: String,
    caller: String,
    at: Option<String>,
    /// 取用的是函数值，不是调用。
    value: bool,
    /// 仍对应同一个被调者。对应不上的引用不能只凭确认放行。
    confirmable: bool,
}

// 引用某个函数的一个节点。
struct Use<'a> {
    module: &'a str,
    /// 写下它的声明，匿名函数取外层的声明。
    writer: String,
    place: Option<NodeId>,
    node: &'a Node,
}

// 一个模块的原文，以及其中各个名字绑定的声明。
struct Source {
    tree: Value,
    targets: BTreeMap<NodeId, String>,
}

// 一次调用的写法。不是调用的写法没有实参。
struct Written {
    const_args: Value,
    /// 各个实参写在哪里和写下的内容。没写名字的取它是第几个这样的实参，方法的接收者占第一个。
    args: Vec<(Value, Value)>,
}

impl Written {
    fn same(&self, other: &Written) -> bool {
        same(&self.const_args, &other.const_args)
            && self.args.len() == other.args.len()
            && self
                .args
                .iter()
                .zip(&other.args)
                .all(|(a, b)| same_arg(a, b))
    }
}

fn same_arg(left: &(Value, Value), right: &(Value, Value)) -> bool {
    left.0 == right.0 && same(&left.1, &right.1)
}

impl Use<'_> {
    fn written(&self, sources: &BTreeMap<String, Source>) -> Option<Written> {
        let Source { tree, targets } = sources.get(self.module)?;
        let outline = |value| outline(value, targets);
        let fields = &written::find(tree, self.place?)?["kind"]["Call"];
        let mut next = usize::from(call(&self.node.op).is_some_and(|plan| plan.receiver));
        let args = fields["args"].as_array().into_iter().flatten().map(|arg| {
            let place = match &arg["label"] {
                Value::Null => {
                    next += 1;
                    json!(next - 1)
                }
                label => label.clone(),
            };
            (place, outline(&arg["value"]))
        });
        Some(Written {
            args: args.collect(),
            const_args: outline(&fields["const_args"]),
        })
    }
}

// 一个名字的写法和它绑定的声明。变体、登记条目和内建原语只凭所属的声明分不清，连末段一起记。
fn named(spelled: Value, target: Option<&String>, last: &Value) -> Value {
    json!({"spelled":spelled,"declared":target.map(|target| json!([target, last]))})
}

// 两份写法是否相同。名字写得一样，或者指的是同一个声明，都算相同：补上模块名没有改变所指，
// 新增的局部变量遮住原来的声明时，作者也没有改写这里。
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            let declared = a.get("declared").filter(|target| !target.is_null());
            if declared.is_some() && declared == b.get("declared") {
                return true;
            }
            let mut pairs = a.iter().zip(b).filter(|((key, _), _)| *key != "declared");
            a.len() == b.len() && pairs.all(|((k, a), (l, b))| k == l && same(a, b))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        _ => left == right,
    }
}

// 实参自己的写法，不含编号和行列。里面另成一体的部分只留下是哪一种：嵌套的调用和花括号里的代码
// 改了，不说明作者重新核对过外面这次调用。标签不影响求值。
fn outline(value: &Value, targets: &BTreeMap<NodeId, String>) -> Value {
    let target = |value| written::id(value).and_then(|id| targets.get(&id));
    let outline = |value| outline(value, targets);
    let fields = match value {
        Value::Object(fields) => fields,
        Value::Array(items) => return items.iter().map(outline).collect(),
        value => return value.clone(),
    };
    // 状态的类型实参另存在节点上。
    let name = |named| json!({"name":named,"state":fields.get("state").map(outline)});
    let path = |path: &Value| {
        let last = path.as_array().and_then(|path| path.last());
        named(path.clone(), target(value), last.unwrap_or(&Value::Null))
    };
    let kind = fields.get("kind").and_then(Value::as_object);
    if let Some((kind, item)) = kind.and_then(|kind| kind.iter().next()) {
        match kind.as_str() {
            "Labeled" => return outline(&item["inner"]),
            "Call" => {
                // 方法只看名字，接收者换了也是同一种调用。
                let callee = &item["callee"];
                let callee = match callee["kind"].get("Field").map(|field| &field["name"]) {
                    Some(last) => json!({
                        "name":named(json!([last]), target(callee), last),"state":null
                    }),
                    None => outline(callee),
                };
                return json!([kind, callee]);
            }
            "Record" => return json!([kind, path(&item["ty"])]),
            "Lambda" | "Block" | "If" | "Match" | "Update" => return json!([kind]),
            "Name" => return name(named(item.clone(), target(value), item)),
            "Field" => {
                let spelled = json!([outline(&item["base"]), item["name"]]);
                return name(named(spelled, target(value), &item["name"]));
            }
            _ => (),
        }
    }
    let fields = fields.iter();
    let fields = fields.filter(|(key, _)| *key != "id" && *key != "pos");
    let fields = fields.map(|(key, item)| {
        match (key.as_str(), item.as_str()) {
            // 同一个数可以有几种写法，分隔符、开头的零和小数末尾的零都不改变它。
            ("Int" | "Decimal", Some(digits)) => {
                let digits = digits.replace('_', "");
                let digits = digits.trim_start_matches('0');
                let digits = match key.as_str() {
                    "Decimal" => digits.trim_end_matches('0').trim_end_matches('.'),
                    _ => digits,
                };
                ("Number".into(), json!(digits))
            }
            ("path", _) => (key.clone(), path(item)),
            _ => (key.clone(), outline(item)),
        }
    });
    fields.collect()
}

fn call(op: &Op) -> Option<&Plan> {
    match op {
        Op::Apply { plan } | Op::Start { plan } | Op::Schedule { plan } => Some(plan),
        _ => None,
    }
}

/// 引用的函数。接口方法随接口一起重新引入，以接口为准。
pub(super) fn callee(op: &Op) -> Option<&Id> {
    match op {
        Op::MakeFn { target } => Some(target),
        op => match &call(op)?.target {
            PlanTarget::Decl(id) => Some(id),
            PlanTarget::Method { method } => Some(&method.iface),
        },
    }
}

// 确认和报告中的写法，接口的各个方法分开。
fn function(op: &Op) -> Option<String> {
    Some(match call(op).map(|plan| &plan.target) {
        Some(PlanTarget::Method { method }) => {
            format!("{}.#interface.{}", key(&method.iface), method.name)
        }
        _ => key(callee(op)?),
    })
}

// 写出的实参须仍落到同一个形参，没有写出的旧槽仍取默认值。写出的实参先求值，省略的默认值随后按声明
// 次序求值，都可以有副作用，所以省略的旧槽要保持相对次序。constant 依次说明旧、新签名中哪些默认值
// 是字面常量，它们不再求或换个次序都没有影响。
fn same_plan(old: &Plan, new: &Plan, constant: [&dyn Fn(&str) -> bool; 2]) -> bool {
    use faux::core::Origin::DefaultValue;
    let place = |name: &str| new.slots.iter().position(|(key, _)| key == name);
    let evaluated = old.slots.iter().filter(|(name, origin)| {
        *origin == DefaultValue && !constant[0](name) && !constant[1](name)
    });
    old.receiver == new.receiver
        && old.slots.iter().all(|(name, origin)| match place(name) {
            Some(at) => new.slots[at].1 == *origin,
            None => *origin == DefaultValue && constant[0](name),
        })
        && new.slots.iter().all(|(name, origin)| {
            *origin == DefaultValue || old.slots.iter().any(|(key, _)| key == name)
        })
        && evaluated.filter_map(|(name, _)| place(name)).is_sorted()
}

/// 形参的默认值是一个字面常量时取出它。这里不看补丁，装在字面量上的补丁可以有副作用。
pub(crate) fn literal_default<'a>(decl: &'a Definition, name: &str) -> Option<(&'a Ty, &'a Value)> {
    let slot = decl.api.params.iter().find(|slot| slot.key == name)?;
    let root = slot.default_root.as_ref()?;
    let mut nodes = decl.default_nodes.iter();
    match &nodes.find(|node| node.key == *root)?.op {
        Op::Lit { v } => Some((&slot.ty, v)),
        _ => None,
    }
}

// 一次调用的被调者的签名。
struct Signature<'a> {
    release: &'a Release,
    decl: &'a Definition,
    params: &'a [Slot],
    result: &'a Ty,
}

impl Signature<'_> {
    fn slot(&self, name: &str) -> Option<(&Ty, &Mode)> {
        let slot = self.params.iter().find(|slot| slot.key == name)?;
        Some((&slot.ty, &slot.mode))
    }

    fn constant(&self, name: &str) -> bool {
        self.release.constant_default(self.decl, name)
    }

    fn generics(&self) -> Value {
        json!(self.decl.generics)
    }
}

/// 从旧用法中去掉作者确认过的。每项确认都须确有所指。
pub(in crate::release) fn confirmed(
    mut uses: Vec<StaleUse>,
    confirms: &[Confirm],
) -> Check<Vec<StaleUse>> {
    let mut seen = BTreeSet::new();
    for Confirm { confirm, callers } in confirms {
        if callers.is_empty() {
            return Err(format!("确认 {confirm} 时没有列出写下旧用法的声明"));
        }
        for caller in callers {
            if !seen.insert((confirm, caller)) {
                return Err(format!("重复确认 {caller} 中的 {confirm}"));
            }
            let count = uses.len();
            uses.retain(|used| {
                !(used.confirmable && used.function == *confirm && used.caller == *caller)
            });
            if uses.len() == count {
                return Err(format!("{caller} 中没有需要确认的 {confirm} 旧用法"));
            }
        }
    }
    Ok(uses)
}

/// 补齐这些旧用法所需的确认，同一函数的各处合成一项。
pub(super) fn confirmations(uses: &[StaleUse]) -> Vec<Value> {
    let mut callers = BTreeMap::<&str, BTreeSet<&str>>::new();
    for used in uses.iter().filter(|used| used.confirmable) {
        callers
            .entry(&used.function)
            .or_default()
            .insert(&used.caller);
    }
    let edits = callers.into_iter();
    edits
        .map(|(function, callers)| json!({"confirm":function,"callers":callers}))
        .collect()
}

pub(super) fn listed(uses: &[StaleUse]) -> Value {
    let uses = uses.iter().map(|used| {
        json!({"function":used.function,"caller":used.caller,"at":used.at,
            "kind":if used.value { "value" } else { "call" },"confirmable":used.confirmable})
    });
    Value::Array(uses.collect())
}

/// 一处改动常使多处用法失效，全部列出，作者可以一次改完。
pub(in crate::release) fn unconfirmed(uses: &[StaleUse]) -> Check<()> {
    if uses.is_empty() {
        return Ok(());
    }
    let mut stale = BTreeMap::<String, Vec<String>>::new();
    for used in uses {
        let at = used
            .at
            .as_ref()
            .map_or_else(String::new, |at| format!("（{at}）"));
        let value = if used.value {
            "中的函数值引用"
        } else {
            ""
        };
        let places = stale
            .entry(bindings::described(&used.function))
            .or_default();
        places.push(format!("{}{at}{value}", used.caller));
    }
    let list = stale
        .iter()
        .map(|(function, places)| format!("{} 仍按 {function} 的旧签名书写", places.join("、")));
    Err(format!(
        "{}。新签名下实参或结果的含义已变，请改写这些引用，例如写明实参名，或用 confirm 确认按新签名解释",
        list.collect::<Vec<_>>().join("；")
    ))
}

impl Release {
    fn definition(&self, id: &Id) -> Option<&Definition> {
        let mut modules = self.definitions_by_module();
        let module = modules.find(|module| module.pkg == id.pkg)?;
        module.decls.iter().find(|decl| decl.id == *id)
    }

    // 省略这个形参时只取一个字面常量，没有补丁在取值时执行别的代码。
    fn constant_default(&self, decl: &Definition, name: &str) -> bool {
        let mut params = decl.api.params.iter();
        let slot = params.find(|slot| slot.key == name);
        literal_default(decl, name).is_some()
            && !self.patches().any(|patch| {
                patch.target.decl == decl.id
                    && slot.and_then(|slot| slot.default_root.as_ref()) == Some(&patch.target.key)
            })
    }

    // 旧调用取用的每个形参在新签名中名字、类型和传递方式都不变，结果类型也不变。省略时取字面常量
    // 的形参可以删去。
    fn same_use(&self, next: &Release, old: &Node, new: &Node) -> bool {
        if function(&old.op) != function(&new.op)
            || std::mem::discriminant(&old.op) != std::mem::discriminant(&new.op)
        {
            return false;
        }
        // 函数值按位置接收实参，类型里没有形参名。
        if let (Op::MakeFn { target: a }, Op::MakeFn { target: b }) = (&old.op, &new.op) {
            let slots = |release: &Release, id| {
                let slots = release.definition(id)?.api.params.iter();
                Some(slots.map(|slot| slot.key.clone()).collect::<Vec<_>>())
            };
            return old.ty == new.ty && slots(self, a) == slots(next, b);
        }
        let (Some(plan), Some(now)) = (call(&old.op), call(&new.op)) else {
            return old.op == new.op;
        };
        let Some((before, after)) = self.compared(next, old, new) else {
            return false;
        };
        // 换了接收者时只看声明中写下的结果。
        let same_result = match plan.target == now.target {
            true => plan.types == now.types && old.ty == new.ty,
            false => before.result == after.result,
        };
        let mut names = plan.slots.iter().map(|(name, _)| name);
        same_result
            && same_plan(
                plan,
                now,
                [&|name| before.constant(name), &|name| after.constant(name)],
            )
            && before.generics() == after.generics()
            && names.all(|name| {
                after
                    .slot(name)
                    .is_none_or(|now| before.slot(name) == Some(now))
            })
    }

    fn compared<'a>(
        &'a self,
        next: &'a Release,
        old: &Node,
        new: &Node,
    ) -> Option<(Signature<'a>, Signature<'a>)> {
        Some((self.signature(old)?, next.signature(new)?))
    }

    // 被调者的签名。接口方法取接口中写下的签名。
    fn signature(&self, node: &Node) -> Option<Signature<'_>> {
        let plan = call(&node.op)?;
        let decl = self.definition(callee(&node.op)?)?;
        let api = match &plan.target {
            PlanTarget::Decl(_) => &decl.api,
            PlanTarget::Method { method } => {
                let mut members = decl.members.iter();
                let member = members.find(|member| member.name == method.name)?;
                member.api.as_ref()?
            }
        };
        Some(Signature {
            release: self,
            decl,
            params: &api.params,
            result: &api.result,
        })
    }

    // 改写过的函数体里的一处引用。before 是旧函数体中对同一函数的各处引用。实参只要在其中某处
    // 写在同样的位置、内容也相同，就算原样留着，须仍落到同名、同类型的形参。一个都没有留下时，
    // 作者已按新签名重新写过。不去猜它原来是哪一处：按整体配对时，别处相近的写法会掩盖改变。
    fn same_rewritten(
        &self,
        next: &Release,
        before: &[(&Use<'_>, Written)],
        now: &Use<'_>,
        written: &Written,
    ) -> bool {
        use faux::core::Origin::{Arg, DefaultValue};
        let Some(plan) = call(&now.node.op) else {
            let mut values = before
                .iter()
                .filter(|(old, _)| call(&old.node.op).is_none());
            return values.clone().next().is_none()
                || values.any(|(old, _)| self.same_use(next, old.node, now.node));
        };
        let before = before.iter();
        let before = before.filter_map(|(old, written)| Some((old, call(&old.node.op)?, written)));
        let before = before.collect::<Vec<_>>();
        let Some((first, ..)) = before.first() else {
            return true;
        };
        let Some((old, new)) = self.compared(next, first.node, now.node) else {
            return false;
        };
        let taken = |plan: &Plan, at: usize| {
            let mut slots = plan.slots.iter();
            let slot = slots.find(|(_, from)| matches!(from, Arg { index } if *index == at as u64));
            slot.map(|(name, _)| name.clone())
        };
        let mut kept = false;
        for (at, arg) in written.args.iter().enumerate() {
            let param = taken(plan, at);
            for (_, plan, written) in &before {
                let places = 0..written.args.len();
                for from in places.filter(|from| same_arg(&written.args[*from], arg)) {
                    kept = true;
                    let same = |name: &String| {
                        taken(plan, from).as_ref() == Some(name) && old.slot(name) == new.slot(name)
                    };
                    if !param.as_ref().is_some_and(same) {
                        return false;
                    }
                }
            }
        }
        // 没有实参时看旧函数体中有没有同样的写法。
        let bare = || written.args.is_empty() && before.iter().any(|(.., old)| old.args.is_empty());
        if !kept && !bare() {
            return true;
        }
        // 一字未改的调用，推断出的类型实参和结果也须出现过。
        let mut exact = before.iter().filter(|(old, other, text)| {
            text.same(written)
                && other.target == plan.target
                && std::mem::discriminant(&old.node.op) == std::mem::discriminant(&now.node.op)
        });
        let inferred = exact.clone().next().is_none()
            || exact.any(|(old, other, _)| other.types == plan.types && old.node.ty == now.node.ty);
        // 按旧签名解释现在的写法，省略的默认值须同样省略，先后不变。
        let given = |slot: &(usize, &Slot)| {
            let (at, slot) = slot;
            plan.receiver && *at == 0
                || written
                    .args
                    .iter()
                    .any(|(place, _)| *place == json!(at) || *place == json!(slot.key))
        };
        let omitted = old.params.iter().enumerate().filter(|slot| !given(slot));
        let omitted = omitted.filter(|(_, slot)| slot.default_root.is_some());
        let omitted = omitted
            .map(|(_, slot)| slot.key.as_str())
            .collect::<Vec<_>>();
        let place = |name: &str| plan.slots.iter().position(|(key, _)| key == name);
        let still = |name: &&str| place(name).filter(|at| plan.slots[*at].1 == DefaultValue);
        let evaluated = omitted
            .iter()
            .filter(|name| !old.constant(name) && !new.constant(name));
        inferred
            && old.result == new.result
            && old.generics() == new.generics()
            && omitted.iter().all(|name| match (place(name), still(name)) {
                (None, _) => old.constant(name),
                (_, None) => true,
                _ => old.slot(name) == new.slot(name),
            })
            && evaluated.filter_map(still).is_sorted()
    }

    /// 目标声明或选中的调用是否属于改了签名的函数。
    pub(super) fn signature_target<'a>(
        &self,
        anchor: &Anchor,
        resigned: &'a BTreeMap<Id, usize>,
    ) -> Option<(&'a Id, usize)> {
        let selected = || operation(self, anchor).and_then(|node| callee(&node.op));
        let entry = resigned
            .get_key_value(root(&anchor.decl))
            .or_else(|| resigned.get_key_value(selected()?))?;
        Some((entry.0, *entry.1))
    }

    /// 补丁选中的调用在新签名下含义是否不变。around 和 replace 按位置接收实参，原有各位
    /// 还须是同一个形参。
    pub(super) fn same_selected_call(
        &self,
        next: &Release,
        patch: &Id,
        old: &Node,
        new: &Node,
    ) -> bool {
        use faux::core::Advice::{Around, Replace};
        // 选中整个表达式时不接收实参。
        let positional = self.patches().any(|other| {
            other.id == *patch
                && matches!(other.advice, Around | Replace)
                && !other.target.key.ends_with("$expr")
        });
        let names = |node: &Node| {
            let slots = call(&node.op).into_iter().flat_map(|plan| &plan.slots);
            slots.map(|(name, _)| name.clone()).collect::<Vec<_>>()
        };
        // 接收者换了类型，接口调用会选中另一份实现，补丁的位置要重新确认。
        let target = |node: &Node| call(&node.op).map(|plan| plan.target.clone());
        target(old) == target(new)
            && self.same_use(next, old, new)
            && (!positional || names(new).starts_with(&names(old)))
    }

    /// 补丁以重新引入的函数为目标，或选中的调用以它为被调者而含义已变时，要求明确确认。
    pub(in crate::release) fn check_signature_targets(
        &self,
        next: &Release,
        resigned: &BTreeSet<Id>,
        confirmed: impl Fn(&Id) -> bool,
    ) -> Check<()> {
        if resigned.is_empty() {
            return Ok(());
        }
        for (id, old) in self.selectors().filter(|(id, _)| !confirmed(id)) {
            let target = root(&old.decl);
            if resigned.contains(target) {
                return Err(format!(
                    "{} 的目标 {} 已改签名，请用 retarget 确认仍要作用于它",
                    key(id),
                    key(target)
                ));
            }
            let Some(node) = operation(self, old) else {
                continue;
            };
            let Some(function) = callee(&node.op).filter(|id| resigned.contains(id)) else {
                continue;
            };
            let mut now = next.selectors().filter(|(other, _)| *other == id);
            let current = now.next().and_then(|(_, anchor)| operation(next, anchor));
            if !current.is_some_and(|current| self.same_selected_call(next, id, node, current)) {
                return Err(format!(
                    "{} 选中的 {} @ {} 调用 {}，它的签名已改，请用 retarget 确认这处调用",
                    key(id),
                    self.target_address(&old.decl),
                    old.key,
                    key(function)
                ));
            }
        }
        Ok(())
    }

    /// 用同一目标确认补丁时，目标须确实改变了含义：被调者改了签名，或接口调用选中了另一份实现。
    pub(super) fn target_changed(&self, next: &Release, target: &Anchor) -> bool {
        let (Some(old), Some(now)) = (operation(self, target), operation(next, target)) else {
            return false;
        };
        let resigned = callee(&old.op)
            .is_some_and(|id| self.addition_identity(id) != next.addition_identity(id));
        let target = |node: &Node| call(&node.op).map(|plan| plan.target.clone());
        resigned || target(old) != target(now)
    }

    /// entry 是不是只由登记自己引用 function。表按位置调用登记的回调，类型由表的字段决定，形参的
    /// 名字不影响登记。作者在子句中写出的同一个函数仍算引用。
    pub(in crate::release) fn registers(&self, entry: &str, function: &str) -> bool {
        let Ok(entry) = batch::target(entry) else {
            return false;
        };
        let mut files = self.syntax().iter().map(|(_, file)| file);
        let Some(file) = files.find(|file| file.module.join(".") == entry.pkg) else {
            return false;
        };
        let nodes = self.nodes(&entry).into_iter();
        let mut uses = nodes.filter(|node| callee(&node.op).is_some_and(|id| key(id) == function));
        self.form_index(&entry).is_some()
            && uses.all(|node| {
                let place = self.syntax_node(&entry, node).ok().flatten();
                place.is_some_and(|place| place.0 > file.nodes)
            })
    }

    // 各个定义和成员中引用 functions 的节点。
    fn uses_of(&self, functions: &BTreeSet<Id>) -> Check<Vec<Use<'_>>> {
        let fields = self.fields();
        let position = |pkg: &str| self.modules().iter().position(|module| module.pkg == pkg);
        let mut owners = vec![];
        for (id, _) in self.definitions().into_values() {
            owners.extend(position(&id.pkg).map(|at| (id.clone(), at, None, self.nodes(id))));
        }
        // 变体的回退树附着在成员上，折叠过的字段默认值也不单独发射为声明。
        for (name, field) in &fields {
            if field.body_owner().is_none() || field.member.fallback_tree.is_some() {
                // 标签写在求值这个成员的内部声明里。
                let scope = field.body_owner().cloned().unwrap_or_else(|| field.id());
                owners.push((
                    scope,
                    field.package,
                    Some(name.clone()),
                    self.member_nodes(field),
                ));
            }
        }
        let mut result = vec![];
        for (owner, at, member, nodes) in owners {
            let mut writer = None;
            for node in nodes {
                if !callee(&node.op).is_some_and(|id| functions.contains(id)) {
                    continue;
                }
                let file = &self.syntax()[at].1;
                // 展开登记产生的引用是临时编号，没有原文。登记自己引用它的回调也属于这种。
                let place = self.syntax_node(&owner, node)?;
                if place.is_some_and(|place| place.0 > file.nodes) {
                    continue;
                }
                let writer = writer.get_or_insert_with(|| {
                    member
                        .clone()
                        .unwrap_or_else(|| self.written_target(&owner))
                });
                let module = self.modules()[at].pkg.as_str();
                result.push(Use {
                    module,
                    writer: writer.clone(),
                    place,
                    node,
                });
            }
        }
        Ok(result)
    }

    /// 没有改写、又不能按新签名直接沿用的旧用法。修订函数体会给整段代码重新编号，其中原文没有
    /// 变的引用仍算旧用法。
    pub(in crate::release) fn stale_uses(
        &self,
        next: &Release,
        resigned: &BTreeSet<Id>,
        removed: &BTreeSet<String>,
        written: &dyn Fn(&str, NodeId) -> Option<String>,
    ) -> Check<Vec<StaleUse>> {
        if resigned.is_empty() {
            return Ok(vec![]);
        }
        let (before, after) = (self.uses_of(resigned)?, next.uses_of(resigned)?);
        let mut nodes = BTreeMap::new();
        let mut stale = BTreeSet::new();
        // 行列对应作者的草稿，没有草稿时取发布物附带的原文。caller 用基础版的地址。
        let report = |used: &Use<'_>,
                      release: &Release,
                      place: Option<NodeId>,
                      function: &str,
                      caller: &str,
                      confirmable| StaleUse {
            function: function.to_owned(),
            caller: caller.to_owned(),
            at: place.and_then(|place| {
                let mut modules = release.modules().iter();
                let at = modules.position(|module| module.pkg == used.module)?;
                written(used.module, place).or_else(|| release.node_location(at, place))
            }),
            value: matches!(used.node.op, Op::MakeFn { .. }),
            confirmable,
        };
        // 函数体改写以后重新编号，里面的引用与同一声明中重新编号以前的各处比较。
        let (mut renumbered, mut matched) = (vec![], BTreeSet::new());
        for old in before.iter().filter(|old| !removed.contains(old.module)) {
            // 同批新增的同名方法会占用成员原来的地址。
            let writer = self.address_in(next, &old.writer);
            let writer = writer.map_or_else(|| old.writer.clone(), String::from);
            let retained = nodes
                .entry(old.module)
                .or_insert_with(|| next.written_nodes(old.module));
            if old.place.is_some_and(|place| !retained.contains(&place)) {
                renumbered.push((writer, old));
                continue;
            }
            let kind = std::mem::discriminant(&old.node.op);
            let found = after.iter().position(|now| {
                now.module == old.module
                    && now.writer == writer
                    && std::mem::discriminant(&now.node.op) == kind
                    && match old.place {
                        Some(_) => now.place == old.place,
                        None => now.node.key == old.node.key,
                    }
            });
            matched.extend(found);
            // 原处还在，却找不到同样的引用，不能只凭确认放行。
            let now = found.map(|at| after[at].node);
            if !now.is_some_and(|now| self.same_use(next, old.node, now)) {
                let name = function(&old.node.op);
                let confirmable = now.is_some_and(|now| function(&now.op) == name);
                let name = name.unwrap_or_default();
                stale.insert(report(
                    old,
                    self,
                    old.place,
                    &name,
                    &old.writer,
                    confirmable,
                ));
            }
        }
        if renumbered.is_empty() {
            return Ok(stale.into_iter().collect());
        }
        let [old_sources, sources] = [self, next].map(Release::written_sources);
        let (old_sources, sources) = (old_sources?, sources?);
        let mut uses = BTreeMap::<_, Vec<_>>::new();
        for (writer, old) in &renumbered {
            if let (Some(name), Some(written)) = (function(&old.node.op), old.written(&old_sources))
            {
                let uses = uses.entry((old.module, writer.as_str(), name)).or_default();
                uses.push((*old, written));
            }
        }
        for (_, now) in after
            .iter()
            .enumerate()
            .filter(|(at, _)| !matched.contains(at))
        {
            let (Some(name), Some(written)) = (function(&now.node.op), now.written(&sources))
            else {
                continue;
            };
            let Some(before) = uses.get(&(now.module, now.writer.as_str(), name.clone())) else {
                continue;
            };
            if !self.same_rewritten(next, before, now, &written) {
                let writer = &before[0].0.writer;
                stale.insert(report(now, next, now.place, &name, writer, true));
            }
        }
        Ok(stale.into_iter().collect())
    }

    fn written_sources(&self) -> Check<BTreeMap<String, Source>> {
        let files = self.syntax().iter().map(|(_, file)| file);
        let sources = files
            .zip(bindings::declared_targets(self)?)
            .map(|(file, targets)| {
                let tree = written::tree(file);
                (file.module.join("."), Source { tree, targets })
            });
        Ok(sources.collect())
    }

    fn written_nodes(&self, module: &str) -> BTreeSet<NodeId> {
        let mut files = self.syntax().iter().map(|(_, file)| file);
        let mut nodes = BTreeSet::new();
        if let Some(file) = files.find(|file| file.module.join(".") == *module) {
            // 归档语法已经核对过，这里只收集节点号。
            let _ = syntax::nodes(&mut json!(file), &mut |id, _| {
                nodes.insert(id);
                Ok(id)
            });
        }
        nodes
    }
}
