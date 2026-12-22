//! 杀死集对照执行形模型：在模型世界上做同一个编辑，逐条比较写前写后的事实。
//! 杀死集没杀的事实必须真的保持：位置仍有效；长度、分支、值在位置仍有效时不变；安装与存活不变。
//! 每个用例另列设计明说要保留的事实，要求杀死集不杀它们。

use faux_exec::{
    abi::Layout,
    ir::Config,
    model::{Place, Projection, Root, World},
};
use faux_mid::kill::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Dyn {
    Int(i64),
    Name(String),
}

type Pos = Position<Root, Dyn>;
type F = Fact<Root, Dyn, u64>;
type W = Edit<Root, Dyn, u64>;

fn config() -> Config {
    let boxed = json!({"a": 1, "fixed": [7, 8, 9], "inner": {"n": 2, "xs": [3, 4]}, "opt": {"some": {"n": 5, "xs": [6]}}});
    serde_json::from_value(json!({
        "session": "kill",
        "entry": "main",
        "layouts": {
            "Box": {"Record": {"a": "i32", "fixed": "Fixed", "inner": "Inner", "opt": "Opt"}},
            "Fixed": {"FixedArray": ["i32", 3]},
            "Inner": {"Record": {"n": "i32", "xs": "Ints"}},
            "Ints": {"Array": "i32"},
            "Items": {"Array": "Inner"},
            "Kind": {"RegistryId": ["iron", "wood"]},
            "Opt": {"Sum": {"none": "unit", "some": "Inner"}},
            "Stock": {"RegistryMap": ["Kind", "Ints"]},
            "Table": {"Map": "Inner"},
            "i32": "I32",
            "unit": {"Record": {}}
        },
        "resources": {
            "box": ["Box", boxed],
            "spare": ["Box", boxed],
            "items": ["Items", [{"n": 1, "xs": [1]}, {"n": 2, "xs": [2, 2]}, {"n": 3, "xs": []}]],
            "nums": ["Ints", [5, 3, 4]],
            "table": ["Table", {"1": {"n": 1, "xs": [1]}, "2": {"n": 2, "xs": []}}],
            "stock": ["Stock", {"iron": [1, 2], "wood": [3]}]
        },
        "components": {"Bag": "Inner", "Health": "i32"},
        "installed": [
            [1, "Health", 10], [1, "Bag", {"n": 1, "xs": [1]}],
            [2, "Health", 20], [2, "Bag", {"n": 2, "xs": [2]}],
            [3, "Health", 30]
        ],
        "before_resume": null,
        "budget": 0,
        "fuel": 0
    }))
    .unwrap()
}

/// 模型世界与它的全部根：资源、组件、本激活的两个局部。
struct Fixture {
    cfg: Config,
    world: World,
    roots: Vec<(Root, String)>,
    locals: Vec<Root>,
}

const ACTIVATION: u64 = 1;

fn fixture() -> Fixture {
    let cfg = config();
    let mut world = World::new(&cfg);
    let mut roots: Vec<(Root, String)> = cfg
        .resources
        .iter()
        .map(|(name, (layout, _))| (Root::Resource(name.clone()), layout.clone()))
        .collect();
    for (born, key, _) in &cfg.installed {
        roots.push((
            world.component(*born, key).unwrap(),
            cfg.components[key].clone(),
        ));
    }
    let mut locals = vec![];
    for (layout, value) in [
        ("Inner", json!({"n": 9, "xs": [9, 9]})),
        ("Ints", json!([1, 2])),
    ] {
        let root = world.local(ACTIVATION, layout, &value, &cfg).root;
        roots.push((root.clone(), layout.into()));
        locals.push(root);
    }
    Fixture {
        cfg,
        world,
        roots,
        locals,
    }
}

fn component(fixture: &Fixture, entity: u64, key: &str) -> Root {
    fixture.world.component(entity, key).unwrap()
}

fn res(name: &str) -> Root {
    Root::Resource(name.into())
}
fn at(root: &Root, path: &[Step<Dyn>]) -> Pos {
    Position {
        root: root.clone(),
        path: path.to_vec(),
    }
}
fn f(name: &str) -> Step<Dyn> {
    Step::Field(name.into())
}
fn i(index: i64) -> Step<Dyn> {
    Step::Index(Dyn::Int(index))
}
fn k(key: i64) -> Step<Dyn> {
    Step::Key(Dyn::Int(key))
}
fn n(name: &str) -> Step<Dyn> {
    Step::Key(Dyn::Name(name.into()))
}
fn valid(position: Pos) -> F {
    Fact::At(PlaceFact::Valid, position)
}
fn len(position: Pos) -> F {
    Fact::At(PlaceFact::Len, position)
}
fn tag(position: Pos) -> F {
    Fact::At(PlaceFact::Tag, position)
}
fn val(position: Pos) -> F {
    Fact::At(PlaceFact::Val, position)
}

fn projection(step: &Step<Dyn>) -> Projection {
    match step {
        Step::Field(name) => Projection::Field(name.clone()),
        Step::Case(name) => Projection::Case(name.clone()),
        Step::Index(Dyn::Int(index)) => Projection::Index(*index as i32),
        Step::Key(Dyn::Int(key)) => Projection::Key(*key as i32),
        Step::Key(Dyn::Name(key)) => Projection::RegistryKey(key.clone()),
        Step::Index(Dyn::Name(_)) => unreachable!(),
    }
}

/// 按位置在当前世界里形成模型的位置（带当时的见证）。
fn locate(world: &mut World, position: &Pos) -> Place {
    let mut place = Place {
        root: position.root.clone(),
        path: vec![],
    };
    for step in &position.path {
        place = world.project(place, projection(step)).unwrap();
    }
    place
}

fn position(place: &Place) -> Pos {
    let path = place
        .path
        .iter()
        .map(|(step, _)| match step {
            Projection::Field(name) => Step::Field(name.clone()),
            Projection::Case(name) => Step::Case(name.clone()),
            Projection::Index(index) => Step::Index(Dyn::Int(i64::from(*index))),
            Projection::Key(key) => Step::Key(Dyn::Int(i64::from(*key))),
            Projection::RegistryKey(key) => Step::Key(Dyn::Name(key.clone())),
        })
        .collect();
    Position {
        root: place.root.clone(),
        path,
    }
}

struct Spot {
    place: Place,
    position: Pos,
    layout: String,
}

/// 根下全部能形成的位置。
fn walk(world: &mut World, cfg: &Config, place: Place, layout: &str, out: &mut Vec<Spot>) {
    let value = world.read(&place).unwrap();
    let children: Vec<(Projection, String)> = match &cfg.layouts[layout] {
        Layout::Record(fields) => fields
            .iter()
            .map(|(name, ty)| (Projection::Field(name.clone()), ty.clone()))
            .collect(),
        Layout::Sum(arms) => {
            let active = value.as_object().unwrap().keys().next().unwrap().clone();
            vec![(Projection::Case(active.clone()), arms[&active].clone())]
        }
        Layout::Array(item) | Layout::FixedArray(item, _) => (0..value.as_array().unwrap().len())
            .map(|index| (Projection::Index(index as i32), item.clone()))
            .collect(),
        Layout::Map(item) => value
            .as_object()
            .unwrap()
            .keys()
            .map(|key| (Projection::Key(key.parse().unwrap()), item.clone()))
            .collect(),
        Layout::RegistryMap(_, item) => value
            .as_object()
            .unwrap()
            .keys()
            .map(|key| (Projection::RegistryKey(key.clone()), item.clone()))
            .collect(),
        _ => vec![],
    };
    out.push(Spot {
        position: position(&place),
        place: place.clone(),
        layout: layout.into(),
    });
    for (step, ty) in children {
        let child = world.project(place.clone(), step).unwrap();
        walk(world, cfg, child, &ty, out);
    }
}

fn kinds(layout: &Layout) -> Vec<PlaceFact> {
    let mut kinds = vec![PlaceFact::Valid, PlaceFact::Val];
    match layout {
        Layout::Array(_) | Layout::FixedArray(..) | Layout::Map(_) | Layout::RegistryMap(..) => {
            kinds.push(PlaceFact::Len)
        }
        Layout::Sum(_) => kinds.push(PlaceFact::Tag),
        _ => {}
    }
    kinds
}

/// 位置上某种事实的观察值；位置无效时没有。
fn observe(world: &mut World, place: &Place, kind: PlaceFact) -> Option<Value> {
    let value = world.read(place).ok()?;
    Some(match kind {
        PlaceFact::Valid => json!(true),
        PlaceFact::Val => value,
        PlaceFact::Len => json!(
            value
                .as_array()
                .map(Vec::len)
                .unwrap_or_else(|| value.as_object().unwrap().len())
        ),
        PlaceFact::Tag => json!(value.as_object().unwrap().keys().next().unwrap()),
    })
}

/// 具体世界上的别名关系；`vague` 时一律回答"可能"。
struct Concrete {
    lengths: BTreeMap<Pos, usize>,
    vague: bool,
}

impl Alias for Concrete {
    type Root = Root;
    type Operand = Dyn;
    type Entity = u64;
    fn may_same_root(&self, a: &Root, b: &Root) -> bool {
        self.vague || a == b
    }
    fn may_same_operand(&self, a: &Dyn, b: &Dyn) -> bool {
        self.vague || a == b
    }
    fn may_same_entity(&self, a: &u64, b: &u64) -> bool {
        self.vague || a == b
    }
    fn may_reach(&self, index: &Dyn, from: &Dyn) -> bool {
        match (index, from) {
            (Dyn::Int(index), Dyn::Int(from)) => self.vague || index >= from,
            _ => unreachable!(),
        }
    }
    fn may_be_last(&self, array: &Pos, index: &Dyn) -> bool {
        self.vague || *index == Dyn::Int(self.lengths[array] as i64 - 1)
    }
    fn may_be_component(&self, root: &Root, entity: &u64, component: Option<&str>) -> bool {
        self.vague
            || matches!(root, Root::Component(born, key, _)
                if born == entity && component.is_none_or(|component| component == key))
    }
    fn may_be_local(&self, root: &Root) -> bool {
        self.vague || matches!(root, Root::Local(..))
    }
}

/// 在模型上做编辑，核对杀死集；返回模型里真的变了的事实条数。
fn verify(
    fixture: &Fixture,
    edit: &W,
    apply: impl FnOnce(&mut World, &Config),
    kept: &[F],
) -> usize {
    let cfg = &fixture.cfg;
    let mut before = fixture.world.clone();
    let mut spots = vec![];
    for (root, layout) in &fixture.roots {
        let place = Place {
            root: root.clone(),
            path: vec![],
        };
        walk(&mut before, cfg, place, layout, &mut spots);
    }
    let lengths: BTreeMap<Pos, usize> = spots
        .iter()
        .filter(|spot| {
            matches!(
                cfg.layouts[&spot.layout],
                Layout::Array(_) | Layout::FixedArray(..)
            )
        })
        .map(|spot| {
            let items = before.read(&spot.place).unwrap();
            (spot.position.clone(), items.as_array().unwrap().len())
        })
        .collect();
    let mut after = fixture.world.clone();
    apply(&mut after, cfg);

    let mut facts: Vec<(F, Option<Value>, Option<Value>)> = vec![];
    for spot in &spots {
        for kind in kinds(&cfg.layouts[&spot.layout]) {
            facts.push((
                Fact::At(kind, spot.position.clone()),
                observe(&mut before, &spot.place, kind),
                observe(&mut after, &spot.place, kind),
            ));
        }
    }
    for entity in before.entities().union(after.entities()) {
        let old = before.entities().contains(entity);
        facts.push((
            if old {
                Fact::Alive(*entity)
            } else {
                Fact::NotAlive(*entity)
            },
            Some(json!(old)),
            Some(json!(after.entities().contains(entity))),
        ));
        for key in cfg.components.keys() {
            facts.push((
                Fact::Installed(*entity, key.clone()),
                Some(json!(before.component(*entity, key).is_ok())),
                Some(json!(after.component(*entity, key).is_ok())),
            ));
        }
    }

    let set = edit.kills(&cfg.layouts);
    let mut changed = 0;
    for vague in [false, true] {
        let alias = Concrete {
            lengths: lengths.clone(),
            vague,
        };
        for (fact, old, new) in &facts {
            let preserved = match fact {
                Fact::At(PlaceFact::Valid, _) => new.is_some(),
                Fact::At(..) => new.is_none() || new == old,
                Fact::Installed(..) | Fact::Alive(_) | Fact::NotAlive(_) => new == old,
            };
            if !preserved && !vague {
                changed += 1;
            }
            assert!(
                preserved || set.hits(fact, &alias),
                "{edit:?}：{fact:?} 在模型里变了（{old:?} → {new:?}），杀死集却没杀"
            );
        }
    }
    let exact = Concrete {
        lengths,
        vague: false,
    };
    for fact in kept {
        assert!(
            facts.iter().any(|(known, ..)| known == fact),
            "{fact:?} 不是写之前成立的事实"
        );
        assert!(!set.hits(fact, &exact), "{edit:?}：设计要求保留 {fact:?}");
    }
    changed
}

#[test]
fn store_scalar_keeps_its_own_witness() {
    let fx = fixture();
    let q = at(&res("box"), &[f("a")]);
    let edit = W::Store {
        at: q.clone(),
        layout: "i32".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "i32", &json!(42), cfg).unwrap()
        },
        &[
            valid(q.clone()),
            valid(at(&res("box"), &[])),
            val(at(&res("box"), &[f("inner")])),
            val(at(&res("spare"), &[f("a")])),
            len(at(&res("box"), &[f("fixed")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn store_record_keeps_field_witnesses_and_renews_nested_members() {
    let fx = fixture();
    let q = at(&res("box"), &[f("inner")]);
    let edit = W::Store {
        at: q.clone(),
        layout: "Inner".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "Inner", &json!({"n": 9, "xs": [1, 2, 3]}), cfg)
                .unwrap()
        },
        &[
            valid(q.clone()),
            valid(at(&res("box"), &[f("inner"), f("n")])),
            valid(at(&res("box"), &[f("inner"), f("xs")])),
            val(at(&res("box"), &[f("a")])),
            tag(at(&res("box"), &[f("opt")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn store_sum_to_another_branch() {
    let fx = fixture();
    let q = at(&res("box"), &[f("opt")]);
    let edit = W::Store {
        at: q.clone(),
        layout: "Opt".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "Opt", &json!({"none": {}}), cfg).unwrap()
        },
        &[
            valid(q.clone()),
            valid(at(&res("box"), &[f("inner"), f("xs"), i(0)])),
            val(at(&res("box"), &[f("a")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn store_sum_to_the_same_branch() {
    let fx = fixture();
    let q = at(&res("box"), &[f("opt")]);
    let edit = W::Store {
        at: q.clone(),
        layout: "Opt".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "Opt", &json!({"some": {"n": 7, "xs": [6, 6]}}), cfg)
                .unwrap()
        },
        &[valid(q.clone()), val(at(&res("box"), &[f("fixed")]))],
    );
    assert!(changed > 0);
}

#[test]
fn store_dynamic_array_renews_every_member() {
    let fx = fixture();
    let q = at(&res("items"), &[]);
    let edit = W::Store {
        at: q.clone(),
        layout: "Items".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "Items", &json!([{"n": 0, "xs": []}]), cfg)
                .unwrap()
        },
        &[valid(q.clone()), valid(at(&res("nums"), &[i(0)]))],
    );
    assert!(changed > 0);
}

#[test]
fn store_fixed_array_renews_every_member() {
    let fx = fixture();
    let q = at(&res("box"), &[f("fixed")]);
    let edit = W::Store {
        at: q.clone(),
        layout: "Fixed".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "Fixed", &json!([1, 1, 1]), cfg).unwrap()
        },
        &[valid(q.clone()), val(at(&res("box"), &[f("a")]))],
    );
    assert!(changed > 0);
}

#[test]
fn store_into_a_fixed_array_member() {
    let fx = fixture();
    let q = at(&res("box"), &[f("fixed"), i(1)]);
    let edit = W::Store {
        at: q.clone(),
        layout: "i32".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &q);
            w.write(&p, "i32", &json!(5), cfg).unwrap()
        },
        &[
            valid(at(&res("box"), &[f("fixed"), i(0)])),
            valid(q.clone()),
            val(at(&res("box"), &[f("fixed"), i(0)])),
            val(at(&res("box"), &[f("fixed"), i(2)])),
            len(at(&res("box"), &[f("fixed")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn push_keeps_member_witnesses() {
    let fx = fixture();
    let a = at(&res("items"), &[]);
    let changed = verify(
        &fx,
        &W::Push(a.clone()),
        |w, cfg| {
            let p = locate(w, &a);
            w.push(&p, "Inner", &json!({"n": 4, "xs": []}), cfg)
                .unwrap()
        },
        &[
            valid(at(&res("items"), &[i(0)])),
            valid(at(&res("items"), &[i(2)])),
            valid(at(&res("items"), &[i(1), f("xs"), i(0)])),
            val(at(&res("nums"), &[])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn pop_kills_only_the_last_member() {
    let fx = fixture();
    let a = at(&res("items"), &[]);
    let changed = verify(
        &fx,
        &W::Pop(a.clone()),
        |w, _| {
            let p = locate(w, &a);
            w.pop(&p).unwrap();
        },
        &[
            valid(at(&res("items"), &[i(0)])),
            valid(at(&res("items"), &[i(1)])),
            valid(at(&res("items"), &[i(1), f("xs"), i(1)])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn insert_kills_members_from_the_index() {
    let fx = fixture();
    let a = at(&res("items"), &[]);
    let changed = verify(
        &fx,
        &W::Shift(a.clone(), Dyn::Int(1)),
        |w, cfg| {
            let p = locate(w, &a);
            let item = json!({"n": 0, "xs": [0]});
            w.resize(&p, 1, Some(("Inner", &item)), cfg).unwrap()
        },
        &[
            valid(at(&res("items"), &[i(0)])),
            valid(at(&res("items"), &[i(0), f("xs"), i(0)])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn append_by_insert_kills_no_member() {
    let fx = fixture();
    let a = at(&res("items"), &[]);
    let changed = verify(
        &fx,
        &W::Shift(a.clone(), Dyn::Int(3)),
        |w, cfg| {
            let p = locate(w, &a);
            let item = json!({"n": 0, "xs": []});
            w.resize(&p, 3, Some(("Inner", &item)), cfg).unwrap()
        },
        &[
            valid(at(&res("items"), &[i(0)])),
            valid(at(&res("items"), &[i(1)])),
            valid(at(&res("items"), &[i(2)])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn erase_kills_members_from_the_index() {
    let fx = fixture();
    let a = at(&res("items"), &[]);
    let changed = verify(
        &fx,
        &W::Shift(a.clone(), Dyn::Int(1)),
        |w, cfg| {
            let p = locate(w, &a);
            w.resize(&p, 1, None, cfg).unwrap()
        },
        &[valid(at(&res("items"), &[i(0)]))],
    );
    assert!(changed > 0);
}

#[test]
fn sort_and_clear_kill_every_member() {
    let fx = fixture();
    for (root, clear) in [("nums", false), ("items", true)] {
        let a = at(&res(root), &[]);
        let changed = verify(
            &fx,
            &W::Reorder(a.clone()),
            |w, _| {
                let p = locate(w, &a);
                w.reorder(&p, clear).unwrap()
            },
            &[valid(a.clone()), valid(at(&res("table"), &[k(1)]))],
        );
        assert!(changed > 0);
    }
}

#[test]
fn put_on_an_existing_key_assigns() {
    let fx = fixture();
    let m = at(&res("table"), &[]);
    let edit = W::Put {
        at: m.clone(),
        key: Dyn::Int(1),
        layout: "Table".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &m);
            w.put(&p, 1, "Inner", &json!({"n": 8, "xs": [5]}), cfg)
                .unwrap()
        },
        &[
            valid(at(&res("table"), &[k(1)])),
            valid(at(&res("table"), &[k(1), f("n")])),
            valid(at(&res("table"), &[k(2)])),
            len(at(&res("table"), &[k(2), f("xs")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn put_on_a_new_key_changes_the_length() {
    let fx = fixture();
    let m = at(&res("table"), &[]);
    let edit = W::Put {
        at: m.clone(),
        key: Dyn::Int(3),
        layout: "Table".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &m);
            w.put(&p, 3, "Inner", &json!({"n": 3, "xs": []}), cfg)
                .unwrap()
        },
        &[
            valid(at(&res("table"), &[k(1)])),
            valid(at(&res("table"), &[k(2)])),
            len(at(&res("table"), &[k(1), f("xs")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn put_on_a_registry_map() {
    let fx = fixture();
    let m = at(&res("stock"), &[]);
    let edit = W::Put {
        at: m.clone(),
        key: Dyn::Name("wood".into()),
        layout: "Stock".into(),
    };
    let changed = verify(
        &fx,
        &edit,
        |w, cfg| {
            let p = locate(w, &m);
            w.put_registry_key(&p, "wood".into(), "Ints", &json!([9, 9]), cfg)
                .unwrap()
        },
        &[
            valid(at(&res("stock"), &[n("wood")])),
            valid(at(&res("stock"), &[n("iron"), i(0)])),
            len(at(&res("stock"), &[n("iron")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn remove_kills_the_key_only() {
    let fx = fixture();
    let m = at(&res("table"), &[]);
    let changed = verify(
        &fx,
        &W::Remove(m.clone(), Dyn::Int(1)),
        |w, _| {
            let p = locate(w, &m);
            w.remove(&p, 1).unwrap()
        },
        &[
            valid(at(&res("table"), &[k(2)])),
            valid(at(&res("table"), &[k(2), f("n")])),
            len(at(&res("table"), &[k(2), f("xs")])),
        ],
    );
    assert!(changed > 0);
    let s = at(&res("stock"), &[]);
    let changed = verify(
        &fx,
        &W::Remove(s.clone(), Dyn::Name("iron".into())),
        |w, _| {
            let p = locate(w, &s);
            w.take_registry_key(&p, "iron").unwrap();
        },
        &[valid(at(&res("stock"), &[n("wood")]))],
    );
    assert!(changed > 0);
}

#[test]
fn take_local_kills_everything_under_that_local() {
    let fx = fixture();
    let local = at(&fx.locals[0], &[]);
    let other = at(&fx.locals[1], &[]);
    let changed = verify(
        &fx,
        &W::TakeLocal(local.clone()),
        |w, _| {
            let p = locate(w, &local);
            w.take_local(ACTIVATION, &p).unwrap();
        },
        &[
            valid(other.clone()),
            val(other.clone()),
            valid(at(&fx.locals[1], &[i(1)])),
            val(at(&res("box"), &[f("a")])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn leaving_an_activation_kills_only_facts_rooted_at_locals() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Leave,
        |w, _| w.leave(ACTIVATION),
        &[
            valid(at(&res("box"), &[f("a")])),
            val(at(&res("box"), &[])),
            valid(at(&component(&fx, 2, "Bag"), &[f("xs"), i(0)])),
            val(at(&component(&fx, 2, "Health"), &[])),
            Fact::Installed(2, "Health".into()),
            Fact::Alive(2),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn destroy_kills_every_component_of_the_entity() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Destroy(1),
        |w, _| w.destroy(1),
        &[
            valid(at(&component(&fx, 2, "Bag"), &[f("xs"), i(0)])),
            val(at(&component(&fx, 2, "Health"), &[])),
            Fact::Installed(2, "Health".into()),
            Fact::Installed(3, "Bag".into()),
            Fact::Alive(2),
            val(at(&res("box"), &[])),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn attach_replaces_the_component() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Install(1, "Bag".into()),
        |w, cfg| w.attach(1, "Bag", &json!({"n": 0, "xs": []}), cfg).unwrap(),
        &[
            valid(at(&component(&fx, 1, "Health"), &[])),
            Fact::Installed(1, "Health".into()),
            valid(at(&component(&fx, 2, "Bag"), &[f("xs")])),
            Fact::Alive(1),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn attach_installs_a_new_component() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Install(3, "Bag".into()),
        |w, cfg| w.attach(3, "Bag", &json!({"n": 0, "xs": []}), cfg).unwrap(),
        &[
            Fact::Installed(3, "Health".into()),
            valid(at(&component(&fx, 3, "Health"), &[])),
            Fact::Installed(1, "Bag".into()),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn detach_kills_that_component() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Install(2, "Health".into()),
        |w, _| w.detach(2, "Health").unwrap(),
        &[
            valid(at(&component(&fx, 2, "Bag"), &[])),
            Fact::Installed(2, "Bag".into()),
            Fact::Installed(1, "Health".into()),
        ],
    );
    assert!(changed > 0);
}

#[test]
fn spawn_kills_negative_liveness() {
    let fx = fixture();
    let changed = verify(
        &fx,
        &W::Spawn,
        |w, _| {
            w.spawn().unwrap();
        },
        &[
            Fact::Alive(1),
            Fact::Installed(3, "Bag".into()),
            valid(at(&res("items"), &[i(0)])),
        ],
    );
    assert_eq!(changed, 1);
}

#[test]
fn everything_kills_every_fact() {
    let fx = fixture();
    let set = W::Everything.kills(&fx.cfg.layouts);
    let alias = Concrete {
        lengths: BTreeMap::new(),
        vague: false,
    };
    for fact in [
        valid(at(&res("box"), &[f("a")])),
        Fact::Installed(1, "Bag".into()),
        Fact::Alive(3),
    ] {
        assert!(set.hits(&fact, &alias));
    }
}
