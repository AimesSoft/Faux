use super::*;
use crate::record_page::{RecordPage, ROWS};
use std::cell::Cell;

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
/// `revision` 在页地址、页数或页归属可能改变时换成新值；区域只用它判断已发布的
/// 页描述符是否仍然有效，因此任何改动记录页结构的路径都必须经过这里的方法。
///
/// 不变式：页数等于长度按 64 向上取整；尾页里下标不小于长度的行见证为 0
/// （`stamp` 不比较长度，靠它拒绝越过末尾的旧位置）。区域追加只在尾页的下一行
/// 写字和见证、再把长度加一，不换 `revision`。长度放在 `Cell` 里，区域经它的地址就地加一，
/// 这个地址会跨运行时的共享读沿用。数组页的占用位图不作数。
pub(super) struct Records {
    pages: Vec<Rc<RecordPage<Grid>>>,
    len: Cell<usize>,
    revision: Cell<Serial>,
}

thread_local! {
    static REVISIONS: Cell<Serial> = const { Cell::new(0) };
}

/// 结构代数从线程内唯一的计数器取，不按数组各自从零数：同一地址上重建的数组
/// （回滚后重做、字形态往返）也一定拿到新值，指纹不会与已释放的旧数组撞上。
/// 记录数组持有 `Rc`，不能跨线程，线程内唯一就够了。
fn fresh_revision() -> Serial {
    REVISIONS.with(|next| { next.set(next.get() + 1); next.get() })
}

impl Default for Records {
    fn default() -> Self { Self { pages: Vec::new(), len: Cell::new(0), revision: Cell::new(fresh_revision()) } }
}

impl Clone for Records {
    /// 克隆后两份共享全部记录页：原件已发布的可写页从此可能被另一方看见，
    /// 所以原件也换新代数，持有它的计划下一次刷新必定重描述。
    fn clone(&self) -> Self {
        self.revision.set(fresh_revision());
        Self { pages: self.pages.clone(), len: self.len.clone(), revision: Cell::new(fresh_revision()) }
    }
}

impl Records {
    #[inline]
    fn bump(&mut self) { self.revision.set(fresh_revision()); }

    #[inline]
    pub(super) fn len(&self) -> usize { self.len.get() }

    fn window(&self, number: usize, width: usize, epoch: Serial, backup: ArrayBackup)
        -> Result<ArrayPage<'_, &[u64]>>
    {
        let page = self.pages.get(number).ok_or(InvalidLocation)?;
        let first = number * ROWS;
        let (witnesses, words) = page.array_parts((self.len() - first).min(ROWS));
        Ok(ArrayPage { first, width, epoch, witnesses, words, backup })
    }

    fn prepared_window(&mut self, number: usize, width: usize, epoch: Serial, backup: ArrayBackup)
        -> ArrayPage<'_, &mut [u64]>
    {
        self.bump();
        let first = number * ROWS;
        let len = self.len();
        let page = Rc::make_mut(&mut self.pages[number]);
        let (witnesses, words) = page.array_parts_mut((len - first).min(ROWS));
        ArrayPage { first, width, epoch, witnesses, words, backup }
    }

    fn extend(&mut self, width: usize) {
        self.bump();
        if self.len() % ROWS == 0 {
            let grid = Grid { words: smallvec![0; ROWS * width], ..Default::default() };
            self.pages.push(Rc::new(RecordPage::from_storage(width, grid)));
        }
        *self.len.get_mut() += 1;
    }

    /// 在末尾追加一个平铺元素：尾页满时新建一页，否则分离尾页；见证由调用方发号。
    pub(super) fn push_words(&mut self, width: usize, words: &[u64], stamp: Serial) {
        let index = self.len();
        self.extend(width);
        Rc::make_mut(&mut self.pages[index / ROWS]).replace(index % ROWS, stamp, words);
    }
    pub(super) fn stamp(&self, index: usize) -> Option<Serial> {
        self.pages.get(index / ROWS)?.witness(index % ROWS)
    }
    /// 平铺元素里的连续几个字；下标越界时没有值。
    #[inline]
    pub(super) fn span(&self, index: usize, stride: usize, inside: usize, width: usize) -> Option<&[u64]> {
        (index < self.len()).then(|| &self.pages[index / ROWS].storage().words[index % ROWS * stride + inside..][..width])
    }
    pub(super) fn span_mut(&mut self, index: usize, stride: usize, inside: usize, width: usize) -> &mut [u64] {
        &mut self.grid_mut(index).words[index % ROWS * stride + inside..][..width]
    }
    pub(super) fn grid(&self, index: usize) -> &Grid { self.pages[index / ROWS].storage() }
    pub(super) fn grid_mut(&mut self, index: usize) -> &mut Grid {
        self.bump();
        Rc::make_mut(&mut self.pages[index / ROWS]).storage_mut()
    }
    pub(super) fn offset(index: usize, shape: &AbiShape) -> usize { index % ROWS * shape.cells }
    pub(super) fn value(&self, index: usize, shape: &AbiShape) -> Value {
        self.grid(index).value(Self::offset(index, shape), shape)
    }
    fn put(&mut self, index: usize, stamp: Serial, item: Grid) {
        self.bump();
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
        if index > self.len() { return Err(InvalidLocation); }
        self.extend(shape.cells);
        for to in (index + 1..self.len()).rev() { self.shift(to - 1, to, clock); }
        let item = Packed::make(shape, value, clock);
        self.put(index, fresh(clock), item.grid);
        Ok(())
    }
    pub(super) fn edit(&mut self, edit: &Edit, shape: &Rc<AbiShape>, clock: &mut Serial) -> Result<()> {
        match edit {
            Edit::Insert(index, value) => self.insert(*index as usize, shape, value, clock)?,
            Edit::Erase(index) => {
                let index = *index as usize;
                if index >= self.len() { return Err(InvalidLocation); }
                for from in index + 1..self.len() { self.shift(from, from - 1, clock); }
                self.bump();
                let len = self.len() - 1;
                self.len.set(len);
                if len % ROWS == 0 { self.pages.pop(); }
                else {
                    let page = Rc::make_mut(self.pages.last_mut().unwrap());
                    page.remove(len % ROWS);
                    let at = Self::offset(len, shape);
                    let grid = page.storage_mut();
                    grid.heaps.retain(|slot, _| *slot < at);
                    grid.epochs.retain(|slot, _| *slot < at);
                }
            }
            Edit::Clear => { self.bump(); self.pages.clear(); self.len.set(0); }
            Edit::Sort => {
                self.bump();
                let mut rows: Vec<_> = (0..self.len()).map(|index|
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
        let index = records.len();
        records.extend(1);
        let page = Rc::make_mut(&mut records.pages[index / ROWS]);
        page.replace(index % ROWS, stamp, &[word]);
    }
    records
}

/// `describe_record_array` 的结果：长度单元与尾页见证列、字缓冲的地址都是根来源
/// （`Cell`、`UnsafeCell` 或缓冲自己存的指针），不是引用的再借用；尾页可写时给出追加上界。
pub(crate) struct RecordArrayView {
    pub(crate) epoch: Serial,
    pub(crate) len: *mut usize,
    pub(crate) tail_stamps: *mut Serial,
    pub(crate) tail_words: *mut u64,
    pub(crate) limit: usize,
}

/// 记录数组页描述符的 O(1) 指纹。判据是"描述符不会再变"：`describe_record_array`
/// 的输出只取决于堆对象、容器代数、记录页布局（页地址与页数）、各页与堆的独占，
/// 以及能否就地写。长度以地址交付，不在描述内容里，区域就地追加不必换指纹。
/// `revision` 由 [`Records`] 在所有会改结构的路径上、以及被克隆（页从此共享）时换成
/// 线程内唯一的新值，`unique` 另行覆盖堆的引用计数变化。堆在独占时被原地改写（例如转成
/// 连续字再转回来），地址和容器代数都不变，只有 `revision` 能区分新旧。页失去独占只能经
/// 克隆持有它的 `Records`，已由 `revision` 覆盖；`tail_unique` 管尾页重新独占（快照释放），
/// 让快路径在下一次刷新就重开。
/// 区域代数、父列回滚次数与可否就地写不在这里：它们由 `ArrayLink::cached` 一起比较。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ArrayTag {
    /// 堆对象地址：共享时的写时复制和整值替换会换掉它；独占时的原地改写不会。
    heap: usize,
    /// 容器代数：只有整值替换刷新它；插入、删除、排序换的是元素见证。
    epoch: Serial,
    /// 记录页结构代数：页地址、页数、元素数、页的共享任一变化都会换新值，从不重复；
    /// 区域就地追加不换。
    revision: Serial,
    /// 堆是否独占；只有独占时 `describe_record_array` 才可能交付可写页地址。
    unique: bool,
    /// 尾页是否独占；与 `unique` 一起决定追加快路径能否开启。
    tail_unique: bool,
}

impl Packed {
    /// 记录数组的当前指纹。`Heap::Words` 尚未转成记录页，返回 `None` 表示必须重描述。
    pub(crate) fn record_array_tag(&self, offset: usize) -> Option<ArrayTag> {
        let heap = self.grid.heaps.get(&offset)?;
        let Heap::Records(items) = &**heap else { return None; };
        Some(ArrayTag {
            heap: Rc::as_ptr(heap) as usize,
            epoch: self.grid.epochs[&offset],
            revision: items.revision.get(),
            unique: Rc::strong_count(heap) == 1,
            tail_unique: items.pages.last().is_some_and(|page| Rc::strong_count(page) == 1),
        })
    }

    /// 逐页给出（见证、可写字、只读字）。可写字只在本页可就地写时非空；只读字对共享页也有效。
    /// 除了先把 `Heap::Words` 转成记录页，全程只经共享引用取地址，按引用计数判定独占；
    /// 交出的地址都是根来源，运行时之后的共享读不会令它们失效（见 [`RecordArrayView`]）。
    /// 字缓冲在宽度至少为 1 时一定在堆上（64 × 宽 > 内联容量 2），零宽时地址不被解引用。
    pub(crate) fn describe_record_array(&mut self, offset: usize, writable: bool,
        mut page: impl FnMut(*const Serial, *mut u64, *const u64)) -> RecordArrayView {
        let epoch = self.grid.epochs[&offset];
        let heap = self.grid.heaps.get_mut(&offset).unwrap();
        if let Heap::Words(grid, stamps) = &**heap {
            let converted = words_to_records(&grid.words, stamps);
            *Rc::make_mut(heap) = Heap::Records(converted);
        }
        let writable = writable && Rc::strong_count(heap) == 1;
        let Heap::Records(items) = &**heap else { unreachable!() };
        let count = items.pages.len();
        let mut view = RecordArrayView { epoch, len: items.len.as_ptr(),
            tail_stamps: std::ptr::null_mut(), tail_words: std::ptr::null_mut(), limit: 0 };
        for (number, entry) in items.pages.iter().enumerate() {
            let stamps = entry.witness_root();
            let words = entry.storage().words.as_ptr().cast_mut();
            if writable && Rc::strong_count(entry) == 1 {
                if number + 1 == count {
                    (view.tail_stamps, view.tail_words, view.limit) = (stamps, words, count * ROWS);
                }
                page(stamps.cast_const(), words, words.cast_const());
            } else {
                page(stamps.cast_const(), std::ptr::null_mut(), words.cast_const());
            }
        }
        view
    }

    /// 区域追加的慢路径：独占数组堆与尾页（必要时新建尾页），追加一个平铺元素并写入新见证。
    /// 调用方已备份父记录页并发好见证；元素字按会话布局排列。
    pub(crate) fn push_record_array(&mut self, offset: usize, width: usize, words: &[u64], stamp: Serial) {
        let heap = self.grid.unique(offset);
        if let Heap::Words(grid, stamps) = heap {
            *heap = Heap::Records(words_to_records(&grid.words, stamps));
        }
        let Heap::Records(items) = heap else { unreachable!() };
        items.push_words(width, words, stamp);
    }

    pub(crate) fn separate_record_array_page(&mut self, offset: usize, number: usize) {
        let heap = self.grid.unique(offset);
        if let Heap::Words(grid, stamps) = heap {
            *heap = Heap::Records(words_to_records(&grid.words, stamps));
        }
        let Heap::Records(items) = heap else { unreachable!() };
        // 写时复制会换掉这一页的分配，已发布的页地址随之失效。
        items.bump();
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

/// 嵌套在世界值里的动态数组的一页，以地址交付。元素可以含堆句柄：对应的格在 `words` 里只是占位，
/// 只有平铺的字段才能按链接得到的格偏移直接读写。页号越过末尾时 `count` 为 0，地址不可用。
/// 地址在世界的下一次结构修改、撤销登记之外的编辑或帧边界之前有效。
#[derive(Clone, Copy, Debug)]
pub struct NestedPage {
    pub words: *mut u64,
    pub witnesses: *const Serial,
    /// 本页实际存在的元素数与整个数组的元素数。
    pub count: usize,
    pub len: usize,
    /// 相邻元素相隔的格数。
    pub width: usize,
    pub epoch: Serial,
}

impl Records {
    fn nested(&self, number: usize, width: usize, epoch: Serial) -> NestedPage {
        let len = self.len();
        let mut page = NestedPage { words: std::ptr::null_mut(), witnesses: std::ptr::null(), count: 0, len, width, epoch };
        if let Some(entry) = self.pages.get(number) {
            page.count = (len - number * ROWS).min(ROWS);
            page.witnesses = entry.witness_root();
            page.words = entry.storage().words.as_ptr().cast_mut();
        }
        page
    }
}

impl Packed {
    /// 只读取得一页。位置逐层复验见证；写穿返回的地址无效。
    pub(crate) fn nested_page(&self, path: &[(Step, Witness)], number: usize) -> Result<NestedPage> {
        let (mut grid, mut at, mut shape) = self.grid.locate(0, &self.shape, path)?;
        while let Plan::Large(_) = shape.plan {
            let Heap::Large(item) = &*grid.heaps[&at] else { unreachable!() };
            (grid, at, shape) = (&item.grid, 0, &item.shape);
        }
        let Plan::Array(element) = &shape.plan else { return Err(InvalidLocation) };
        let Heap::Records(items) = &*grid.heaps[&at] else { return Err(InvalidLocation) };
        Ok(items.nested(number, element.cells, grid.epochs[&at]))
    }

    /// 把沿途各层与目标页都换成独占的一份，再取得可写的一页。位置须先经 `nested_page` 复验，页须存在。
    pub(crate) fn nested_page_mut(&mut self, path: &[(Step, Witness)], number: usize) -> NestedPage {
        let (resolved, shape) = self.resolve_path(path).unwrap();
        let Plan::Array(element) = &shape.plan else { unreachable!() };
        let width = element.cells;
        let grid = self.grid.follow_mut(&resolved);
        let epoch = grid.epochs[&resolved.at];
        let Heap::Records(items) = grid.unique(resolved.at) else { unreachable!() };
        items.bump();
        Rc::make_mut(&mut items.pages[number]);
        items.nested(number, width, epoch)
    }
}
