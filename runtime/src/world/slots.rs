use crate::Id;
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
    pub(super) owners: Vec<u64>,
    /// 每个槽的已安装组件；不扫描无关列，也不为每次销毁分配键表。
    components: Vec<SmallVec<[Id; 4]>>,
    free: Vec<u32>,
    undo: Vec<Change>,
}
enum Change {
    Born(bool),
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
        self.rows.push(slot);
        if active { self.undo.push(Change::Born(reused.is_some())); }
    }
    #[inline]
    pub(super) fn slot(&self, born: u64) -> Option<u64> {
        let slot = *self.rows.get(born.wrapping_sub(1) as usize)?;
        (slot != 0).then_some(u64::from(slot))
    }
    pub(super) fn owner(&self, slot: u64) -> u64 { self.owners[slot as usize - 1] }
    pub(super) fn components_at(&self, row: u64) -> &[Id] {
        &self.components[row as usize - 1]
    }
    pub(crate) fn restore(&mut self, born: u64, live_entities: &[u64]) {
        let len = usize::try_from(born).expect("实体出生号超出地址空间");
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
            self.rows[id as usize - 1] = slot;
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
        self.rows[born as usize - 1] = 0;
        self.owners[slot as usize - 1] = 0;
        self.free.push(slot);
        if active { self.undo.push(Change::Died(EntitySlot { slot, generation: born })); }
    }
    pub(super) fn finish(&mut self, rollback: bool) {
        if rollback {
            for change in self.undo.drain(..).rev() {
                match change {
                    Change::Born(reused) => {
                        let slot = self.rows.pop().unwrap();
                        if reused { self.owners[slot as usize - 1] = 0; self.free.push(slot); }
                        else { self.owners.pop(); self.components.pop(); }
                    }
                    Change::Died(key) => {
                        self.free.pop();
                        self.owners[key.slot as usize - 1] = key.generation;
                        self.rows[key.generation as usize - 1] = key.slot;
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
