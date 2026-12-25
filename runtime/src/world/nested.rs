use super::*;

impl Fast {
    /// 取得世界值里任意深度的动态数组的一页，供生成代码直接读。`array` 逐层复验见证。
    /// 与 [`Fast::with_array_page`] 不同，元素可以含文本、数组等堆句柄，见 [`NestedPage`]。
    pub fn nested_page(&self, array: &Place, number: usize) -> Result<NestedPage> {
        let (key, index, stamp, path) = self.array_cell(array)?;
        let page = self.pages.now.get(key).ok_or(InvalidLocation)?;
        let Page::Rows(rows) = &page.rows else { return Err(InvalidLocation) };
        rows.get(index).and_then(Option::as_ref).filter(|cell| cell.install == stamp).ok_or(InvalidLocation)?
            .data.nested_page(path, number)
    }

    /// 同 [`Fast::nested_page`]，但先登记所属安装页的撤销并分离沿途与目标页，返回的字可写。
    /// 分离会换掉与快照共用的页，此前取得的地址都要重取。页号越过末尾时位置失效。
    pub fn nested_page_mut(&mut self, array: &Place, number: usize) -> Result<NestedPage> {
        if self.nested_page(array, number)?.count == 0 { return Err(InvalidLocation); }
        let (key, index, _, path) = self.array_cell(array)?;
        let page = self.pages.now.get_mut(key).unwrap();
        if self.pages.active && !page.dirty { Pages::save(&mut self.pages.undo, &mut self.pages.copies, key, page); }
        let Page::Rows(rows) = &mut page.rows else { unreachable!() };
        Ok(rows[index].as_mut().unwrap().data.nested_page_mut(path, number))
    }

    /// 装载时把一条经过下标的固定路径（`None` 表示下标）换算成最后一层元素里的格偏移和格数。
    /// 元素里经过间接值或和型分支的位置没有固定偏移，返回 `None`。
    pub fn link_nested_span(&self, kind: Kind, path: &[Option<Id>]) -> Option<(usize, usize)> {
        let columns = self.columns.get(&kind)?;
        let (mut shape, rest) = match path.split_first() {
            Some((Some(field), rest)) if columns.sides.contains_key(field) => (&columns.sides[field].0, rest),
            _ => (&columns.base, path),
        };
        let mut offset = 0;
        for step in rest {
            match (step, &shape.plan) {
                (Some(field), Plan::Fields(fields)) => {
                    let (delta, child) = fields.get(field)?;
                    offset += delta;
                    shape = child;
                }
                (None, Plan::Array(element)) => (offset, shape) = (0, element),
                _ => return None,
            }
        }
        Some((offset, shape.cells))
    }
}
