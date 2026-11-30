use super::*;
use crate::record_page::{RecordPage, ROWS};

/// 分页数组每页的最大元素数。
pub const ARRAY_PAGE_ROWS: usize = ROWS;

/// 当前世界帧对这个窗口所属的安装页的撤销状态。
/// 数组记录页用写时复制保留在安装页的快照中；引用计数不代表帧备份状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayBackup {
    /// 没有活动帧；字槽写入不登记帧撤销。
    OutsideFrame,
    /// 活动帧尚未为所属安装页登记撤销；仅从只读窗口观察到。
    Pending,
    /// 活动帧已登记所属安装页的撤销；在可写窗口内不另做屏障。
    Protected,
}

/// 动态数组的一页连续字槽。只交付实际存在的行，见证列只读。
/// 下标使用 `first` 转成页内行号；已有元素位置须比较 `(epoch, witnesses[row])`。
/// `words` 按行排列，每行 `width` 个字；只能按已链接的布局读写，不得改变元素或容器身份。
pub struct ArrayPage<'a, W> {
    pub first: usize,
    pub width: usize,
    pub epoch: Serial,
    pub witnesses: &'a [Serial],
    pub words: W,
    pub backup: ArrayBackup,
}

impl AsRef<[u64]> for Grid {
    fn as_ref(&self) -> &[u64] { &self.words }
}
impl AsMut<[u64]> for Grid {
    fn as_mut(&mut self) -> &mut [u64] { &mut self.words }
}

/// 元素按布局共用组件的记录页。堆引用和内部见证以页内字偏移索引。
#[derive(Clone, Default)]
pub(super) struct Records {
    pages: Vec<Rc<RecordPage<Grid>>>,
    pub(super) len: usize,
}

impl Records {
    fn window(&self, number: usize, width: usize, epoch: Serial, backup: ArrayBackup)
        -> Result<ArrayPage<'_, &[u64]>>
    {
        let page = self.pages.get(number).ok_or(InvalidLocation)?;
        let first = number * ROWS;
        let (witnesses, words) = page.array_parts((self.len - first).min(ROWS));
        Ok(ArrayPage { first, width, epoch, witnesses, words, backup })
    }

    fn prepared_window(&mut self, number: usize, width: usize, epoch: Serial, backup: ArrayBackup)
        -> ArrayPage<'_, &mut [u64]>
    {
        let first = number * ROWS;
        let page = Rc::make_mut(&mut self.pages[number]);
        let (witnesses, words) = page.array_parts_mut((self.len - first).min(ROWS));
        ArrayPage { first, width, epoch, witnesses, words, backup }
    }

    fn extend(&mut self, width: usize) {
        if self.len % ROWS == 0 {
            let grid = Grid { words: smallvec![0; ROWS * width], ..Default::default() };
            self.pages.push(Rc::new(RecordPage::from_storage(width, grid)));
        }
        self.len += 1;
    }
    pub(super) fn stamp(&self, index: usize) -> Option<Serial> {
        self.pages.get(index / ROWS)?.witness(index % ROWS)
    }
    pub(super) fn grid(&self, index: usize) -> &Grid { self.pages[index / ROWS].storage() }
    pub(super) fn grid_mut(&mut self, index: usize) -> &mut Grid {
        Rc::make_mut(&mut self.pages[index / ROWS]).storage_mut()
    }
    pub(super) fn offset(index: usize, shape: &AbiShape) -> usize { index % ROWS * shape.cells }
    pub(super) fn value(&self, index: usize, shape: &AbiShape) -> Value {
        self.grid(index).value(Self::offset(index, shape), shape)
    }
    fn put(&mut self, index: usize, stamp: Serial, item: Grid) {
        let page = Rc::make_mut(&mut self.pages[index / ROWS]);
        let at = index % ROWS * item.words.len();
        page.replace(index % ROWS, stamp, &item.words);
        let grid = page.storage_mut();
        let range = at..at + item.words.len();
        grid.heaps.retain(|slot, _| !range.contains(slot));
        grid.epochs.retain(|slot, _| !range.contains(slot));
        grid.heaps.extend(item.heaps.into_iter().map(|(slot, heap)| (at + slot, heap)));
        grid.epochs.extend(item.epochs.range(..).map(|(slot, epoch)| (at + slot, epoch)));
    }
    fn shift(&mut self, from: usize, to: usize, clock: &mut Serial) {
        let width = self.pages[from / ROWS].row(from % ROWS).len();
        let item = self.grid(from).copy_range(from % ROWS * width, width);
        self.put(to, fresh(clock), item);
    }
    pub(super) fn insert(&mut self, index: usize, shape: &Rc<AbiShape>, value: &Value, clock: &mut Serial) -> Result<()> {
        if index > self.len { return Err(InvalidLocation); }
        self.extend(shape.cells);
        for to in (index + 1..self.len).rev() { self.shift(to - 1, to, clock); }
        let item = Packed::make(shape, value, clock);
        self.put(index, fresh(clock), item.grid);
        Ok(())
    }
    pub(super) fn edit(&mut self, edit: &Edit, shape: &Rc<AbiShape>, clock: &mut Serial) -> Result<()> {
        match edit {
            Edit::Insert(index, value) => self.insert(*index as usize, shape, value, clock)?,
            Edit::Erase(index) => {
                let index = *index as usize;
                if index >= self.len { return Err(InvalidLocation); }
                for from in index + 1..self.len { self.shift(from, from - 1, clock); }
                self.len -= 1;
                if self.len % ROWS == 0 { self.pages.pop(); }
                else {
                    let page = Rc::make_mut(self.pages.last_mut().unwrap());
                    page.remove(self.len % ROWS);
                    let at = Self::offset(self.len, shape);
                    let grid = page.storage_mut();
                    grid.heaps.retain(|slot, _| *slot < at);
                    grid.epochs.retain(|slot, _| *slot < at);
                }
            }
            Edit::Clear => { self.pages.clear(); self.len = 0; }
            Edit::Sort => {
                let mut rows: Vec<_> = (0..self.len).map(|index|
                    self.grid(index).copy_range(Self::offset(index, shape), shape.cells)).collect();
                rows.sort_by_key(|row| row.words[0] as i32);
                for (index, row) in rows.into_iter().enumerate() { self.put(index, fresh(clock), row); }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

fn words_to_records(words: &[u64], stamps: &[Serial]) -> Records {
    let mut records = Records::default();
    for (&word, &stamp) in words.iter().zip(stamps) {
        let index = records.len;
        records.extend(1);
        let page = Rc::make_mut(&mut records.pages[index / ROWS]);
        page.replace(index % ROWS, stamp, &[word]);
    }
    records
}

impl Packed {
    /// 逐页给出（见证、可写字、只读字）。可写字只在本页可就地写时非空；只读字对共享页也有效。
    pub(crate) fn describe_record_array(&mut self, offset: usize, protected: bool,
        mut page: impl FnMut(*const Serial, *mut u64, *const u64)) -> (Serial, usize) {
        let epoch = self.grid.epochs[&offset];
        let heap = self.grid.heaps.get_mut(&offset).unwrap();
        if matches!(&**heap, Heap::Words(..)) {
            let converted = match &**heap {
                Heap::Words(grid, stamps) => words_to_records(&grid.words, stamps),
                _ => unreachable!(),
            };
            *Rc::make_mut(heap) = Heap::Records(converted);
        }
        if protected && let Some(Heap::Records(items)) = Rc::get_mut(heap) {
            for entry in &mut items.pages {
                if let Some(record) = Rc::get_mut(entry) {
                    let (stamps, words) = record.array_parts_mut(ROWS);
                    let words = words.as_mut_ptr();
                    page(stamps.as_ptr(), words, words.cast_const());
                } else {
                    let (stamps, values) = entry.array_parts(ROWS);
                    page(stamps.as_ptr(), std::ptr::null_mut(), values.as_ptr());
                }
            }
            return (epoch, items.len);
        }
        let Heap::Records(items) = &**heap else { unreachable!() };
        for entry in &items.pages {
            let (stamps, values) = entry.array_parts(ROWS);
            page(stamps.as_ptr(), std::ptr::null_mut(), values.as_ptr());
        }
        (epoch, items.len)
    }

    pub(crate) fn separate_record_array_page(&mut self, offset: usize, number: usize) {
        let heap = self.grid.unique(offset);
        if let Heap::Words(grid, stamps) = heap {
            *heap = Heap::Records(words_to_records(&grid.words, stamps));
        }
        let Heap::Records(items) = heap else { unreachable!() };
        Rc::make_mut(&mut items.pages[number]);
    }
}

impl Grid {
    pub(super) fn array_window<'a>(&'a self, at: usize, shape: &'a AbiShape, path: &[(Step, Witness)],
        page: usize, backup: ArrayBackup) -> Result<ArrayPage<'a, &'a [u64]>>
    {
        let (mut grid, mut at, mut shape) = self.locate(at, shape, path)?;
        while matches!(shape.plan, Plan::Large(_)) {
            let Heap::Large(item) = &*grid.heaps[&at] else { unreachable!() };
            (grid, at, shape) = (&item.grid, 0, &item.shape);
        }
        let Plan::Array(element) = &shape.plan else { return Err(InvalidLocation) };
        if !element.is_flat() { return Err(InvalidLocation); }
        let Heap::Records(items) = &*grid.heaps[&at] else { return Err(InvalidLocation) };
        items.window(page, element.cells, grid.epochs[&at], backup)
    }

    pub(super) fn prepared_array_window(&mut self, at: usize, shape: &AbiShape, path: &[(Step, Witness)],
        page: usize, backup: ArrayBackup) -> ArrayPage<'_, &mut [u64]>
    {
        if matches!(shape.plan, Plan::Large(_)) {
            let Heap::Large(item) = self.unique(at) else { unreachable!() };
            return item.grid.prepared_array_window(0, &item.shape, path, page, backup);
        }
        if let Some(((step, _), tail)) = path.split_first() {
            return match (&shape.plan, step) {
                (Plan::Fields(fields), Step::Field(id)) => {
                    let (offset, child) = &fields[id];
                    self.prepared_array_window(at + offset, child, tail, page, backup)
                }
                (Plan::Arms(arms), Step::Case(id)) => self.prepared_array_window(at + 1, &arms[id], tail, page, backup),
                (Plan::Array(element), Step::Index(index)) => {
                    let index = *index as usize;
                    let Heap::Records(items) = self.unique(at) else { unreachable!() };
                    items.grid_mut(index).prepared_array_window(Records::offset(index, element), element, tail, page, backup)
                }
                (Plan::Map(item, _), Step::Key(key)) => {
                    let Heap::Map(table) = self.unique(at) else { unreachable!() };
                    let slot = table.slot(key).unwrap();
                    let (grid, offset) = table.cell_mut(slot);
                    grid.prepared_array_window(offset, item, tail, page, backup)
                }
                _ => unreachable!(),
            };
        }
        let Plan::Array(element) = &shape.plan else { unreachable!() };
        let epoch = self.epochs[&at];
        let Heap::Records(items) = self.unique(at) else { unreachable!() };
        items.prepared_window(page, element.cells, epoch, backup)
    }
}
