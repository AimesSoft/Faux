//! 区域 ABI v1。一次借用固定一组（已链接字段，实体页号），不公开世界目录。
//! 同页不同字段共用一个脏位。结构调用、宿主调用、挂起或换帧前必须退出。
use super::*;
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
}

/// 返回值原样交还调度器；无论是否故障，首次写备份都归入当前事务。
pub type RegionEntry = extern "C" fn(*const RegionContext, *mut c_void) -> u32;

impl Fast {
    /// 按传入顺序绑定单字字段及其实体页（entity_slot 返回的槽号 / 64），布局不合或页不存在时
    /// 不进入回调。所有绑定须来自本世界。传入上下文而不是 Rust 容器布局；
    /// 回调不得重入、保存地址、改见证或绕过 n3_region_store 的屏障。
    pub fn with_region(&mut self, fields: &[(&FieldSpan, u64)], budget: &mut u64,
        fuel: &mut u64, entry: RegionEntry, data: *mut c_void) -> Result<u32> {
        let mut indices = BTreeMap::new();
        let mut bindings = Vec::with_capacity(fields.len());
        for &(span, number) in fields {
            if span.width != 1 || !self.pages.now.flat.get(span.column).and_then(Option::as_ref)
                .is_some_and(|shape| Rc::ptr_eq(shape, &span.layout)) { return Err(InvalidLocation); }
            let next = indices.len();
            let page = *indices.entry((span.column, number)).or_insert(next);
            bindings.push(Binding { page, number, component: span.component, offset: span.offset });
        }
        let mut pages: Vec<_> = (0..indices.len()).map(|_| None).collect();
        let mut dirty = vec![0; indices.len().div_ceil(64)];
        let mut pending = Vec::new();
        for (&(column, number), &index) in &indices {
            let key = PageKey::Component(column, number);
            let resident = self.pages.now.get_mut(key).ok_or(InvalidLocation)?;
            let Page::Flat(flat) = &mut resident.rows else { unreachable!() };
            let (stamps, words) = flat.records.region_parts();
            let before = if self.pages.active && !resident.dirty {
                let mut image = vec![0; words.len()];
                let ptr = image.as_mut_ptr();
                pending.push((index, key, image));
                ptr
            } else {
                dirty[index / 64] |= 1 << (index % 64);
                std::ptr::null_mut()
            };
            pages[index] = Some(RegionPage { stamps: stamps.as_ptr(), words: words.as_mut_ptr(),
                before, stride: flat.shape.cells });
        }
        let pages: Vec<_> = pages.into_iter().map(Option::unwrap).collect();
        let context = RegionContext { pages: pages.as_ptr(), fields: bindings.as_ptr(), count: fields.len(),
            dirty: dirty.as_mut_ptr(), budget, fuel, rows: self.slots.rows.as_ptr(), births: self.slots.rows.len() };
        let result = entry(&context, data);
        for (index, key, before) in pending {
            if dirty[index / 64] & (1 << (index % 64)) == 0 { continue; }
            let resident = self.pages.now.get_mut(key).unwrap();
            let Page::Flat(flat) = &resident.rows else { unreachable!() };
            let backup = flat.records.backup_from(&before, &mut self.pages.undo.words);
            self.pages.undo.pages.push((key, PageBackup::Flat(backup)));
            self.pages.copies += 1;
            resident.dirty = true;
        }
        Ok(result)
    }
}
