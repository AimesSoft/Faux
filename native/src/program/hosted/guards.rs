//! 展开的调用里留的检查：被调者被模组改过时，带着值和位置进解释器执行它，回来接着跑原生代码。

use super::*;

/// 一个位置参数占的字数：种类、路径号或局部字地址、根的出生号与安装号、沿途见证的地址。
pub(in crate::program) const PLACE_WORDS: usize = 5;

impl Emitter<'_> {
    /// 发射解释执行第 `guard` 个留检查的被调者。`bindings` 是已求好的实参。
    pub(super) fn interpret(&mut self, body: &mut String, params: &[(String, Ty)], bindings: &BTreeMap<String, Slot>,
        guard: usize, result: &str, site: nests::Site) -> Lowered<()>
    {
        self.image.reads_arrays_only = false;
        let input = self.fresh("guard_args");
        // 两个位置可以指向同一个局部数组元素。所有 inout 都要先分离
        // 共享数组，否则排在前面的 ref 可能仍然指向分离前的存储。
        let mut writable = String::new();
        let mut fill = String::new();
        let mut total = 0;
        for (key, ty) in params {
            let layout = crate::program::layout_id(ty);
            let binding = &bindings[key];
            let at = format!("({input} + {total})");
            if let Ty::Value(_) = ty {
                let Slot::Words(words) = binding else { return Err("值参数不在字槽里".into()) };
                let width = self.width(layout)?;
                copy(&mut fill, &at, words, width);
                total += width;
                continue;
            }
            total += PLACE_WORDS;
            let (kind, path, entity, install, marks) = match binding {
                Slot::World(place) => (place.kind, place.path.clone(), place.entity.clone(), place.install.clone(), "0".to_owned()),
                Slot::Nest(nest) => (nest.place.kind, nest.place.path.clone(), nest.place.entity.clone(), nest.place.install.clone(), nest.marks()),
                Slot::Element(array, element) | Slot::ElementField(array, element, ..) => {
                    let (resource, mut path, _) = self.image.arrays[*array].clone();
                    path.push(nests::INDEX);
                    if let Slot::ElementField(_, _, _, fields) = binding { path.extend(fields); }
                    // 元素见证的三个字与嵌套位置的一层同形。
                    (Kind::Resource(resource), path, "0".into(), "1".into(), format!("(uint64_t)(uintptr_t)&{element}"))
                }
                Slot::Words(_) | Slot::Item(_) => {
                    // 数组换成新的一份会让调用者手里的旧元素位置失效，含数组的局部不走这条路。
                    if self.contains_array(layout) { return Err("含数组的局部不能借给解释执行的函数".into()); }
                    self.width(layout)?;
                    let write = matches!(ty, Ty::Inout(_));
                    let setup = if write { &mut writable } else { &mut fill };
                    let words = self.address(setup, binding, write, site.lost)?;
                    writeln!(fill, "{at}[0] = 1; {at}[1] = (uint64_t)(uintptr_t){words};").unwrap();
                    continue;
                }
                _ => return Err("该实参不能借给解释执行的函数".into()),
            };
            let index = intern(&mut self.image.paths, (kind, path));
            writeln!(fill, "{at}[0] = 0; {at}[1] = {index}; {at}[2] = {entity}; {at}[3] = {install}; {at}[4] = {marks};").unwrap();
        }
        writeln!(body, "{{ uint64_t {input}[{}];\n{writable}{fill}N6_HOST_IN(36, entry->guards[{guard}] - 1, 0, call->metered, 0, 0, {result}, {input}, {}, {}); }}",
            total.max(1), site.site, site.ordinal).unwrap();
        Ok(())
    }
}
