//! 只记录实际涉及的布局。整值赋值会同时撤下旧值和写入新值，
//! 容器局部修改只影响命中的元素。观察结果不保存业务值或闭包环境。
use super::*;

#[derive(Clone, Copy)]
enum MemberChange {
    Added,
    Removed,
    Reordered,
    KeyAdded,
    KeyRemoved,
}

use MemberChange::*;

impl MemberChange {
    // 第一次进入键后，嵌套表的键和值都只能随外层键加入或撤下。
    fn key(self) -> Option<Self> {
        match self {
            Added | KeyAdded => Some(KeyAdded),
            Removed | KeyRemoved => Some(KeyRemoved),
            Reordered => None,
        }
    }
}

// 同名组件替换会先撤下旧安装，再写入新安装。两次观察使用各自的见证，
// 不把不存在的组件当作已删除的位置。
pub(super) fn components(
    writes: &mut Vec<ObservedWrite>,
    region: &Id,
    site: &Site,
    world: &mut World,
    cfg: &Config,
    entity: u64,
    kind: Option<&Id>,
    installed: bool,
) {
    let roots = match kind {
        Some(key) => world.component(entity, key).into_iter().collect::<Vec<_>>(),
        None => world
            .roots()
            .filter(|(root, _)| matches!(root, Root::Component(id, ..) if *id == entity))
            .map(|(root, _)| root.clone())
            .collect(),
    };
    for root in roots {
        let Root::Component(_, key, _) = &root else {
            unreachable!()
        };
        let ty = &cfg.components[key];
        let mut write = ObservedWrite::at(region, site, Place { root, path: vec![] });
        write.visit(
            cfg,
            ty,
            &world.read(&write.place).unwrap(),
            if installed { Added } else { Removed },
        );
        writes.push(write);
    }
}

impl ObservedWrite {
    pub(super) fn at(region: &Id, site: &Site, place: Place) -> Self {
        Self {
            region: region.clone(),
            site: site.clone(),
            place,
            members: Default::default(),
            inserted_keys: Default::default(),
            removed_keys: Default::default(),
            unknown_keys: false,
        }
    }

    fn visit(&mut self, cfg: &Config, ty: &str, value: &Value, change: MemberChange) {
        let member = |write: &mut Self, name: &str| {
            let target = match change {
                KeyAdded => &mut write.inserted_keys,
                KeyRemoved => &mut write.removed_keys,
                _ => &mut write.members,
            };
            target.insert((ty.to_owned(), name.to_owned()));
        };
        match &cfg.layouts[ty] {
            Layout::Record(fields) => {
                if let Some(tags) = fields.variants() {
                    if let Some(tag) = value["$tag"].as_u64().and_then(|i| tags.get(i as usize)) {
                        member(self, tag);
                    }
                    return;
                }
                for (name, child) in fields {
                    member(self, name);
                    self.visit(cfg, child, &value[name], change);
                }
            }
            Layout::Sum(arms) if !ty.starts_with("$fn:") => {
                for (name, item) in value.as_object().unwrap() {
                    member(self, name);
                    self.visit(cfg, &arms[name], item, change);
                }
            }
            Layout::Array(child) | Layout::FixedArray(child, _) => {
                for item in value.as_array().unwrap() {
                    self.visit(cfg, child, item, change);
                }
            }
            Layout::Map(key, child) => {
                for (name, item) in value.as_object().unwrap() {
                    if let Some(key_change) = change.key() {
                        if let Some(index) = cfg.keys().parse(key, name) {
                            self.visit(cfg, key, &index, key_change);
                        } else {
                            self.unknown_keys = true;
                        }
                    }
                    self.visit(cfg, child, item, change);
                }
            }
            _ => (),
        }
    }

    pub(super) fn collect(
        &mut self,
        world: &mut World,
        cfg: &Config,
        ty: &str,
        slots: &Names<Operand>,
        op: &Op,
        removed: Option<&Value>,
    ) {
        if matches!(self.place.root, Root::Local(..)) {
            return;
        }
        let data = |id: &Id| match &slots[id] {
            Operand::Data(value) => value,
            _ => unreachable!(),
        };
        let layout = &cfg.layouts[ty];
        if let Some(item) = removed {
            match layout {
                Layout::Map(key, child) => {
                    // 只在 take_key 成功后记录。删除使用的实参仍在当前帧里。
                    let index = match op {
                        Op::Remove(_, index) => index,
                        Op::Builtin(_, Builtin::MapRemove, args, _) => &args[1],
                        _ => unreachable!(),
                    };
                    self.visit(cfg, key, data(index), KeyRemoved);
                    self.visit(cfg, child, item, Removed);
                }
                Layout::Array(child) => self.visit(cfg, child, item, Removed),
                _ => (),
            }
            return;
        }
        match (op, layout) {
            (Op::Put(_, index, src), Layout::Map(key, child)) => {
                let name = crate::key::name(data(index));
                if let Ok(place) = world.key_place(self.place.clone(), name)
                    && let Ok(old) = world.read(&place)
                {
                    self.visit(cfg, child, &old, Removed);
                } else {
                    self.visit(cfg, key, data(index), KeyAdded);
                }
                self.visit(cfg, child, data(src), Added);
            }
            (Op::Builtin(_, Builtin::ArrayPush, args, _), Layout::Array(child)) => {
                self.visit(cfg, child, data(&args[1]), Added);
            }
            (Op::Insert(_, _, src), Layout::Array(child)) => {
                self.visit(cfg, child, data(src), Added);
            }
            (Op::Erase(_, at), Layout::Array(child)) => {
                let index = Projection::Index(data(at).as_i64().unwrap() as i32);
                if let Ok(place) = world.project(self.place.clone(), index)
                    && let Ok(old) = world.read(&place)
                {
                    self.visit(cfg, child, &old, Removed);
                }
            }
            (
                _,
                Layout::Record(_)
                | Layout::Sum(_)
                | Layout::Array(_)
                | Layout::FixedArray(..)
                | Layout::Map(..),
            ) => {
                if let Ok(old) = world.read(&self.place) {
                    let change = if matches!(op, Op::Sort(_)) {
                        Reordered
                    } else {
                        Removed
                    };
                    self.visit(cfg, ty, &old, change);
                }
                if let Op::Write(_, src) = op {
                    self.visit(cfg, ty, data(src), Added);
                }
            }
            _ => (),
        }
    }
}
