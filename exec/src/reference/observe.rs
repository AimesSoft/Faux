//! 只记录实际涉及的布局。整值赋值会同时撤下旧值和写入新值，
//! 容器局部修改只影响命中的元素。观察结果不保存业务值或闭包环境。
use super::*;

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
        write.visit(cfg, ty, &world.read(&write.place).unwrap());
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
        }
    }

    fn visit(&mut self, cfg: &Config, ty: &str, value: &Value) {
        match &cfg.layouts[ty] {
            Layout::Record(fields) => {
                if let Some(tags) = fields.variants() {
                    if let Some(tag) = value["$tag"].as_u64().and_then(|i| tags.get(i as usize)) {
                        self.members.insert((ty.to_owned(), tag.clone()));
                    }
                    return;
                }
                for (name, child) in fields {
                    self.members.insert((ty.to_owned(), name.clone()));
                    self.visit(cfg, child, &value[name]);
                }
            }
            Layout::Sum(arms) if !ty.starts_with("$fn:") => {
                for (name, item) in value.as_object().unwrap() {
                    self.members.insert((ty.to_owned(), name.clone()));
                    self.visit(cfg, &arms[name], item);
                }
            }
            Layout::Array(child) | Layout::FixedArray(child, _) => {
                for item in value.as_array().unwrap() {
                    self.visit(cfg, child, item);
                }
            }
            Layout::Map(_, child) => {
                for item in value.as_object().unwrap().values() {
                    self.visit(cfg, child, item);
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
            if let Layout::Map(_, child) | Layout::Array(child) = layout {
                self.visit(cfg, child, item);
            }
            return;
        }
        match (op, layout) {
            (Op::Put(_, key, src), Layout::Map(_, child)) => {
                let key = crate::key::name(data(key));
                if let Ok(place) = world.key_place(self.place.clone(), key)
                    && let Ok(old) = world.read(&place)
                {
                    self.visit(cfg, child, &old);
                }
                self.visit(cfg, child, data(src));
            }
            (Op::Builtin(_, Builtin::ArrayPush, args, _), Layout::Array(child)) => {
                self.visit(cfg, child, data(&args[1]));
            }
            (Op::Insert(_, _, src), Layout::Array(child)) => {
                self.visit(cfg, child, data(src));
            }
            (Op::Erase(_, at), Layout::Array(child)) => {
                let index = Projection::Index(data(at).as_i64().unwrap() as i32);
                if let Ok(place) = world.project(self.place.clone(), index)
                    && let Ok(old) = world.read(&place)
                {
                    self.visit(cfg, child, &old);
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
                    self.visit(cfg, ty, &old);
                }
                if let Op::Write(_, src) = op {
                    self.visit(cfg, ty, data(src));
                }
            }
            _ => (),
        }
    }
}
