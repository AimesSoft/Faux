use crate::Serial;

pub(crate) const ROWS: usize = 64;

/// 定长记录页：按行平铺的字槽、独立的元素见证列和占用位图。
/// 元素替换由调用方签发新见证；字段写不改变见证。
pub(crate) struct RecordPage {
    width: usize,
    occupied: u64,
    witnesses: [Serial; ROWS],
    words: Vec<u64>,
}

pub(crate) enum RecordBackup {
    Empty,
    Saved { occupied: u64, start: usize },
}

impl RecordPage {
    pub(crate) fn new(width: usize) -> Self {
        Self {
            width,
            occupied: 0,
            witnesses: [0; ROWS],
            words: vec![0; ROWS * width],
        }
    }

    #[inline]
    pub(crate) fn witness(&self, index: usize) -> Option<Serial> {
        Some(self.witnesses[index]).filter(|&stamp| stamp != 0)
    }

    #[inline]
    pub(crate) fn matches(&self, index: usize, stamp: Serial) -> bool {
        stamp != 0 && self.witnesses[index] == stamp
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.occupied == 0
    }

    #[inline]
    pub(crate) fn row(&self, index: usize) -> &[u64] {
        let start = index * self.width;
        &self.words[start..start + self.width]
    }

    #[inline]
    pub(crate) fn row_mut(&mut self, index: usize) -> &mut [u64] {
        let start = index * self.width;
        &mut self.words[start..start + self.width]
    }

    pub(crate) fn replace(&mut self, index: usize, stamp: Serial, words: &[u64]) {
        debug_assert!(stamp != 0 && !self.matches(index, stamp));
        self.row_mut(index).copy_from_slice(words);
        self.witnesses[index] = stamp;
        self.occupied |= 1 << index;
    }

    pub(crate) fn remove(&mut self, index: usize) {
        self.witnesses[index] = 0;
        self.occupied &= !(1 << index);
    }

    /// 连续的撤销字槽可跨页复用；空页不占撤销字槽。
    pub(crate) fn backup(&self, words: &mut Vec<u64>) -> RecordBackup {
        if self.is_empty() {
            return RecordBackup::Empty;
        }
        let start = words.len();
        words.extend_from_slice(&self.witnesses);
        words.extend_from_slice(&self.words);
        RecordBackup::Saved { occupied: self.occupied, start }
    }

    pub(crate) fn restore(&mut self, backup: RecordBackup, words: &[u64]) {
        match backup {
            RecordBackup::Empty => {
                self.occupied = 0;
                self.witnesses.fill(0);
            }
            RecordBackup::Saved { occupied, start } => {
                self.occupied = occupied;
                let middle = start + ROWS;
                self.witnesses.copy_from_slice(&words[start..middle]);
                let end = middle + self.words.len();
                self.words.copy_from_slice(&words[middle..end]);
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
