//! 区域 ABI v1。一次借用固定一组（已链接字段，实体页号），不公开世界目录。
//! 同页不同字段共用一个脏位。结构调用、宿主调用、挂起或换帧前必须退出。
use super::*;
use smallvec::{SmallVec, smallvec};
use std::ffi::c_void;

#[repr(C)]
struct RegionPage {
    stamps: *const Serial,
    words: *mut u64,
    before: *mut u64,
    stride: usize,
}

#[repr(C)]
struct Binding {
    page: usize,
    number: u64,
    component: Id,
    offset: usize,
}

/// 对应 n3.h 的 N3RegionContext；只在同步入口内有效。计量直接借用会话的两个账本。
#[repr(C)]
pub struct RegionContext {
    pages: *const RegionPage,
    fields: *const Binding,
    count: usize,
    dirty: *mut u64,
    budget: *mut u64,
    fuel: *mut u64,
    rows: *const u32,
    births: usize,
    sparse: *const c_void,
    lookup: slots::Lookup,
}

/// 返回值原样交还调度器；无论是否故障，首次写备份都归入当前事务。
pub type RegionEntry = extern "C" fn(*const RegionContext, *mut c_void) -> u32;

impl Fast {
    /// 按传入顺序绑定单字字段及其实体页（entity_slot 返回的槽号 / 64），布局不合或页不存在时
    /// 不进入回调。所有绑定须来自本世界。传入上下文而不是 Rust 容器布局；
    /// 回调不得重入、保存地址、改见证或绕过 n3_region_store 的屏障。
    /// 备份暂存在现有撤销区尾部；只保留本次确实写过的页，不改已有撤销记录。
    /// 降级器为整个无宿主调用、无让出、无世界结构修改的热段发出一个入口，
    /// 字段槽按整个段的访问顺序绑定，而不是每个读写各借一次。计量和故障位点
    /// 仍按原执行顺序产生；准备绑定时不能提前校验稍后的安装见证。
    pub fn with_region(&mut self, fields: &[(&FieldSpan, u64)], budget: &mut u64,
        fuel: &mut u64, entry: RegionEntry, data: *mut c_void) -> Result<u32> {
        let mut indices = (fields.len() > 8).then(BTreeMap::new);
        let mut keys = SmallVec::<[(usize, u64); 8]>::new();
        let mut bindings = SmallVec::<[Binding; 8]>::with_capacity(fields.len());
        for &(span, number) in fields {
            if span.width != 1 || !self.pages.now.flat.get(span.column).and_then(Option::as_ref)
                .is_some_and(|shape| Rc::ptr_eq(shape, &span.layout)) { return Err(InvalidLocation); }
            let key = (span.column, number);
            let append = |keys: &mut SmallVec<[(usize, u64); 8]>| {
                let index = keys.len();
                keys.push(key);
                index
            };
            let page = if let Some(indices) = &mut indices {
                *indices.entry(key).or_insert_with(|| append(&mut keys))
            } else {
                keys.iter().position(|&existing| existing == key).unwrap_or_else(|| append(&mut keys))
            };
            bindings.push(Binding { page, number, component: span.component, offset: span.offset });
        }
        let mut pages = SmallVec::<[RegionPage; 8]>::with_capacity(keys.len());
        let mut dirty: SmallVec<[u64; 1]> = smallvec![0; keys.len().div_ceil(64)];
        let mut pending = SmallVec::<[(usize, PageKey, std::ops::Range<usize>); 8]>::new();
        let mut written = self.pages.undo.words.len();
        let mut end = written;
        for (index, (column, number)) in keys.into_iter().enumerate() {
            let key = PageKey::Column(column, number);
            let resident = self.pages.now.get_mut(key).ok_or(InvalidLocation)?;
            let Page::Flat(flat) = &mut resident.rows else { unreachable!() };
            let (stamps, words) = flat.records.region_parts();
            if self.pages.active && !resident.dirty {
                let start = end + crate::record_page::ROWS;
                end = start + words.len();
                pending.push((index, key, start..end));
            } else {
                dirty[index / 64] |= 1 << (index % 64);
            }
            pages.push(RegionPage { stamps: stamps.as_ptr(), words: words.as_mut_ptr(),
                before: std::ptr::null_mut(), stride: flat.shape.cells });
        }
        self.pages.undo.words.resize(end, 0);
        let scratch = self.pages.undo.words.as_mut_ptr();
        for (index, _, range) in &pending {
            pages[*index].before = scratch.wrapping_add(range.start);
        }
        let context = RegionContext { pages: pages.as_ptr(), fields: bindings.as_ptr(), count: fields.len(),
            dirty: dirty.as_mut_ptr(), budget, fuel, rows: self.slots.rows.as_ptr(), births: self.slots.rows.len(),
            sparse: self.slots.overflow(), lookup: slots::lookup };
        let result = entry(&context, data);
        for (index, key, before) in pending {
            if dirty[index / 64] & (1 << (index % 64)) == 0 { continue; }
            let resident = self.pages.now.get_mut(key).unwrap();
            let Page::Flat(flat) = &resident.rows else { unreachable!() };
            let next = written + crate::record_page::ROWS + before.len();
            let backup = flat.records.finish_region_backup(&mut self.pages.undo.words, before, written);
            written = next;
            self.pages.undo.pages.push((key, PageBackup::Flat(backup)));
            self.pages.copies += 1;
            resident.dirty = true;
        }
        self.pages.undo.words.truncate(written);
        Ok(result)
    }
}
