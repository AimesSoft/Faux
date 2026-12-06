use crate::Serial;
use std::cell::UnsafeCell;

pub(crate) const ROWS: usize = 64;

/// 定长记录页：按行平铺的字槽、独立的元素见证列和占用位图。
/// 元素替换由调用方签发新见证；字段写不改变见证。
///
/// 见证列放在 `UnsafeCell` 里：区域追加经 [`RecordPage::witness_root`] 交出的地址就地写
/// 数组尾页的见证，这个地址会跨运行时的共享读沿用。区域只在运行时交出控制时写，
/// 运行时持有本页引用期间区域不运行，所以下面经共享引用读整列是安全的。
pub(crate) struct RecordPage<T = Vec<u64>> {
    width: usize,
    occupied: u64,
    witnesses: UnsafeCell<[Serial; ROWS]>,
    storage: T,
}

impl<T: Clone> Clone for RecordPage<T> {
    fn clone(&self) -> Self {
        Self { width: self.width, occupied: self.occupied, witnesses: UnsafeCell::new(*read(&self.witnesses)),
            storage: self.storage.clone() }
    }
}

/// 运行时侧的共享读。区域不在运行时持有引用期间写见证列。
#[inline]
fn read(witnesses: &UnsafeCell<[Serial; ROWS]>) -> &[Serial; ROWS] {
    unsafe { &*witnesses.get() }
}

pub(crate) enum RecordBackup {
    Empty,
    Saved { occupied: u64, start: usize },
}

impl RecordPage {
    pub(crate) fn words_mut(&mut self) -> &mut [u64] { &mut self.storage }

    pub(crate) fn region_parts(&mut self) -> (&[Serial; ROWS], &mut [u64]) {
        (read(&self.witnesses), &mut self.storage)
    }

    pub(crate) fn region_stamps(&self) -> &[Serial; ROWS] { read(&self.witnesses) }

    pub(crate) fn new(width: usize) -> Self {
        Self::from_storage(width, vec![0; ROWS * width])
    }
}

impl<T: AsRef<[u64]> + AsMut<[u64]>> RecordPage<T> {
    pub(crate) fn from_storage(width: usize, storage: T) -> Self {
        assert_eq!(storage.as_ref().len(), ROWS * width, "记录页宽度不符");
        Self {
            width,
            occupied: 0,
            witnesses: UnsafeCell::new([0; ROWS]),
            storage,
        }
    }

    pub(crate) fn storage(&self) -> &T { &self.storage }
    pub(crate) fn storage_mut(&mut self) -> &mut T { &mut self.storage }

    pub(crate) fn array_parts(&self, rows: usize) -> (&[Serial], &[u64]) {
        (&read(&self.witnesses)[..rows], &self.storage.as_ref()[..rows * self.width])
    }

    pub(crate) fn array_parts_mut(&mut self, rows: usize) -> (&[Serial], &mut [u64]) {
        (&read(&self.witnesses)[..rows], &mut self.storage.as_mut()[..rows * self.width])
    }

    /// 见证列的根地址，经 `UnsafeCell` 取得，不是任何引用的再借用；可写。
    /// 只用于发布给区域的数组页描述（尾页可写，其余只读）。
    #[inline]
    pub(crate) fn witness_root(&self) -> *mut Serial { self.witnesses.get().cast() }

    #[inline]
    pub(crate) fn witness(&self, index: usize) -> Option<Serial> {
        Some(read(&self.witnesses)[index]).filter(|&stamp| stamp != 0)
    }

    #[inline]
    pub(crate) fn matches(&self, index: usize, stamp: Serial) -> bool {
        stamp != 0 && read(&self.witnesses)[index] == stamp
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.occupied == 0
    }

    /// 本页已安装的行位图；查询按支点列枚举命中项时使用。
    #[inline]
    pub(crate) fn occupied(&self) -> u64 {
        self.occupied
    }

    #[inline]
    pub(crate) fn row(&self, index: usize) -> &[u64] {
        let start = index * self.width;
        &self.storage.as_ref()[start..start + self.width]
    }

    #[inline]
    pub(crate) fn row_mut(&mut self, index: usize) -> &mut [u64] {
        let start = index * self.width;
        &mut self.storage.as_mut()[start..start + self.width]
    }

    /// 行号小于页容量；链接后的范围完全落在该行的定长布局内。
    #[inline]
    fn span_range(index: usize, stride: usize, offset: usize, width: usize) -> std::ops::Range<usize> {
        let start = index.wrapping_mul(stride).wrapping_add(offset);
        start..start.wrapping_add(width)
    }

    #[inline]
    pub(crate) fn span(&self, index: usize, stride: usize, offset: usize, width: usize) -> &[u64] {
        &self.storage.as_ref()[Self::span_range(index, stride, offset, width)]
    }

    #[inline]
    pub(crate) fn span_mut(&mut self, index: usize, stride: usize, offset: usize, width: usize) -> &mut [u64] {
        let range = Self::span_range(index, stride, offset, width);
        &mut self.storage.as_mut()[range]
    }

    pub(crate) fn replace(&mut self, index: usize, stamp: Serial, words: &[u64]) {
        self.replace_with(index, stamp, |target| target.copy_from_slice(words));
    }

    #[inline]
    pub(crate) fn replace_with(&mut self, index: usize, stamp: Serial, fill: impl FnOnce(&mut [u64])) {
        debug_assert!(stamp != 0 && !self.matches(index, stamp));
        fill(self.row_mut(index));
        self.witnesses.get_mut()[index] = stamp;
        self.occupied |= 1 << index;
    }

    pub(crate) fn remove(&mut self, index: usize) {
        self.witnesses.get_mut()[index] = 0;
        self.occupied &= !(1 << index);
    }

    /// 连续的撤销字槽可跨页复用；空页不占撤销字槽。
    pub(crate) fn backup(&self, words: &mut Vec<u64>) -> RecordBackup {
        self.backup_from(self.storage.as_ref(), words)
    }

    pub(crate) fn backup_from(&self, before: &[u64], words: &mut Vec<u64>) -> RecordBackup {
        if self.is_empty() {
            return RecordBackup::Empty;
        }
        let start = words.len();
        words.extend_from_slice(read(&self.witnesses));
        words.extend_from_slice(before);
        RecordBackup::Saved { occupied: self.occupied, start }
    }

    /// 区域的写屏障已把旧载荷写进撤销区尾部；压紧时只移动发生偏移的页。
    pub(crate) fn finish_region_backup(&self, words: &mut [u64], source: std::ops::Range<usize>,
        start: usize) -> RecordBackup
    {
        let payload = start + ROWS;
        if source.start != payload {
            words.copy_within(source, payload);
        }
        words[start..payload].copy_from_slice(read(&self.witnesses));
        RecordBackup::Saved { occupied: self.occupied, start }
    }

    pub(crate) fn restore(&mut self, backup: RecordBackup, words: &[u64]) {
        match backup {
            RecordBackup::Empty => {
                self.occupied = 0;
                self.witnesses.get_mut().fill(0);
            }
            RecordBackup::Saved { occupied, start } => {
                self.occupied = occupied;
                let middle = start + ROWS;
                self.witnesses.get_mut().copy_from_slice(&words[start..middle]);
                let cells = self.storage.as_mut();
                let end = middle + cells.len();
                cells.copy_from_slice(&words[middle..end]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_writes_preserve_witness_but_replacement_and_removal_do_not() {
        let mut page = RecordPage::new(2);
        page.replace(0, 1, &[10, 20]);
        page.row_mut(0)[1] = 30;
        assert!(page.matches(0, 1));
        assert_eq!(page.row(0), [10, 30]);
        page.replace(0, 2, &[10, 30]);
        assert!(!page.matches(0, 1));
        assert!(page.matches(0, 2));
        page.remove(0);
        assert!(!page.matches(0, 2));
        assert!(!page.matches(0, 0));
        assert!(page.is_empty());
    }

    #[test]
    fn restore_two_pages_from_one_buffer() {
        let mut first = RecordPage::new(2);
        let mut second = RecordPage::new(1);
        first.replace(63, 1, &[10, 20]);
        second.replace(0, 2, &[30]);
        let mut undo = Vec::new();
        let first_backup = first.backup(&mut undo);
        let second_backup = second.backup(&mut undo);
        first.remove(63);
        second.replace(0, 3, &[40]);
        first.restore(first_backup, &undo);
        second.restore(second_backup, &undo);
        assert!(first.matches(63, 1));
        assert_eq!(first.row(63), [10, 20]);
        assert!(second.matches(0, 2));
        assert!(!second.matches(0, 3));
        assert_eq!(second.row(0), [30]);
    }
}
