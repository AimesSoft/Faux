use crate::Id;
use std::collections::BTreeMap;
use std::ffi::c_void;

// 小世界保留直接寻址。出生号跨度超过槽高水位后，只为仍存活的实体保存条目。
fn dense_limit(slots: usize) -> usize { slots.saturating_mul(2).max(1024) }

pub(super) type Lookup = unsafe extern "C" fn(*const c_void, u64) -> u32;

/// 仅在区域同步借用期间有效，结构回调结束后重新发布。
pub(super) unsafe extern "C" fn lookup(data: *const c_void, born: u64) -> u32 {
    let sparse = unsafe { &*data.cast::<BTreeMap<u64, u32>>() };
    sparse.get(&born).copied().unwrap_or(0)
}
use smallvec::SmallVec;

/// 仅在本次会话内解析的物理实体位置；代数取占用此槽的逻辑出生号。
/// 对外的查询、续体与组件根仍用出生号，不序列化这个缓存。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntitySlot {
    pub slot: u32,
    pub generation: u64,
}

#[derive(Default)]
pub(super) struct Slots {
    pub(super) rows: Vec<u32>,
    sparse: BTreeMap<u64, u32>,
    pub(super) owners: Vec<u64>,
    /// 每个槽的已安装组件；不扫描无关列，也不为每次销毁分配键表。
    components: Vec<SmallVec<[Id; 4]>>,
    free: Vec<u32>,
    undo: Vec<Change>,
}
enum Change {
    Born(u64, bool),
    Died(EntitySlot),
    Installed(u32),
    Detached(u32, usize, Id),
}

impl Slots {
    pub(super) fn spawn(&mut self, born: u64, active: bool) {
        let reused = self.free.pop();
        let slot = match reused {
            Some(slot) => { self.owners[slot as usize - 1] = born; slot }
            None => {
                self.owners.push(born);
                self.components.push(SmallVec::new());
                self.owners.len().try_into().expect("实体槽号耗尽")
            }
        };
        if born == self.rows.len() as u64 + 1 && self.rows.len() < dense_limit(self.owners.len()) {
            self.rows.push(slot);
        } else {
            self.sparse.insert(born, slot);
        }
        if active { self.undo.push(Change::Born(born, reused.is_some())); }
    }
    pub(super) fn overflow(&self) -> *const c_void { std::ptr::from_ref(&self.sparse).cast() }
    fn set(&mut self, born: u64, slot: u32) {
        if born <= self.rows.len() as u64 {
            self.rows[born as usize - 1] = slot;
        } else {
            self.sparse.insert(born, slot);
        }
    }
    fn remove(&mut self, born: u64) -> u32 {
        if born <= self.rows.len() as u64 {
            std::mem::take(&mut self.rows[born as usize - 1])
        } else {
            self.sparse.remove(&born).unwrap()
        }
    }
    #[inline]
    pub(super) fn slot(&self, born: u64) -> Option<u64> {
        let index = born.wrapping_sub(1);
        if index >= self.rows.len() as u64 { return self.sparse.get(&born).copied().map(u64::from); }
        let slot = self.rows[index as usize];
        (slot != 0).then_some(u64::from(slot))
    }
    pub(super) fn owner(&self, slot: u64) -> u64 { self.owners[slot as usize - 1] }
    pub(super) fn components_at(&self, row: u64) -> &[Id] {
        &self.components[row as usize - 1]
    }
    pub(crate) fn restore(&mut self, born: u64, live_entities: &[u64]) {
        let len = (dense_limit(live_entities.len()) as u64).min(born) as usize;
        self.sparse.clear();
        self.rows.clear();
        self.rows.resize(len, 0);
        self.owners.clear();
        self.owners.reserve(live_entities.len());
        self.components.clear();
        self.components.reserve(live_entities.len());
        self.free.clear();
        self.undo.clear();
        for (index, &id) in live_entities.iter().enumerate() {
            debug_assert!(id >= 1 && id <= born);
            debug_assert!(index == 0 || live_entities[index - 1] < id);
            let slot = u32::try_from(index + 1).expect("实体槽号耗尽");
            self.set(id, slot);
            self.owners.push(id);
            self.components.push(SmallVec::new());
        }
    }
    pub(super) fn contains(&self, entity: EntitySlot) -> bool {
        entity.generation != 0
            && self.owners.get((entity.slot as usize).wrapping_sub(1)) == Some(&entity.generation)
    }
    pub(super) fn install_at(&mut self, row: u64, id: Id, active: bool) {
        let slot = row as u32;
        self.components[slot as usize - 1].push(id);
        if active { self.undo.push(Change::Installed(slot)); }
    }
    pub(super) fn detach_at(&mut self, row: u64, id: Id, active: bool) {
        let slot = row as u32;
        let components = &mut self.components[slot as usize - 1];
        let index = components.iter().rposition(|&component| component == id).unwrap();
        components.remove(index);
        if active { self.undo.push(Change::Detached(slot, index, id)); }
    }
    pub(super) fn pop_component(&mut self, row: u64, active: bool) -> Option<Id> {
        let slot = row as u32;
        let components = &mut self.components[slot as usize - 1];
        let id = components.pop()?;
        if active { self.undo.push(Change::Detached(slot, components.len(), id)); }
        Some(id)
    }
    pub(super) fn destroy_at(&mut self, born: u64, row: u64, active: bool) {
        let slot = row as u32;
        let removed = self.remove(born);
        debug_assert_eq!(removed, slot);
        self.owners[slot as usize - 1] = 0;
        self.free.push(slot);
        if active { self.undo.push(Change::Died(EntitySlot { slot, generation: born })); }
    }
    pub(super) fn finish(&mut self, rollback: bool) {
        if rollback {
            while let Some(change) = self.undo.pop() {
                match change {
                    Change::Born(born, reused) => {
                        let slot = if born == self.rows.len() as u64 { self.rows.pop().unwrap() }
                            else { self.sparse.remove(&born).unwrap() };
                        if reused { self.owners[slot as usize - 1] = 0; self.free.push(slot); }
                        else { self.owners.pop(); self.components.pop(); }
                    }
                    Change::Died(key) => {
                        self.free.pop();
                        self.owners[key.slot as usize - 1] = key.generation;
                        self.set(key.generation, key.slot);
                    }
                    Change::Installed(slot) => {
                        self.components[slot as usize - 1].pop().unwrap();
                    }
                    Change::Detached(slot, index, id) => {
                        self.components[slot as usize - 1].insert(index, id);
                    }
                }
            }
        } else { self.undo.clear(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn churn_preserves_live_generations_and_bounds_the_directory() {
        let mut s = Slots::default();
        s.spawn(1, false);
        for born in 2..=32_768 {
            s.spawn(born, true);
            assert_eq!(s.slot(born), Some(2));
            s.destroy_at(born, 2, true);
            s.finish(false);
        }
        assert_eq!(s.slot(1), Some(1));
        assert_eq!(s.slot(32_768), None);
        assert_eq!(s.owners.len(), 2);
        assert!(s.rows.len() <= dense_limit(2) && s.sparse.is_empty());
    }

    #[test]
    fn sparse_restore_rollback_and_native_lookup() {
        let mut s = Slots::default();
        let old = 1u64 << 40;
        s.restore(old, &[1, old]);
        s.destroy_at(old, 2, true);
        s.spawn(old + 1, true);
        assert_eq!(unsafe { lookup(s.overflow(), old + 1) }, 2);
        assert_eq!(s.slot(old), None);
        s.finish(true);
        assert_eq!(unsafe { lookup(s.overflow(), old) }, 2);
        assert_eq!(s.slot(old + 1), None);
        assert_eq!(s.slot(0), None);
        assert_eq!(s.slot(1), Some(1));
        assert_eq!(s.sparse.len(), 1);
    }
}
