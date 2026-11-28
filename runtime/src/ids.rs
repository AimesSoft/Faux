use super::Id;
use std::collections::BTreeSet;

/// 装载期冻结的身份域。输入是完整的规范身份（已含模块或所属注册表），
/// 而非显示名。按身份排序后从零编号；编号只在当前已链接会话内有意义。
/// `resolve` 仅用于装载或跨表示转换，执行形和原生区域只保存解析后的整数。
#[derive(Debug, Default)]
pub struct DenseIds(Vec<String>);

impl FromIterator<String> for DenseIds {
    fn from_iter<T: IntoIterator<Item = String>>(names: T) -> Self {
        let unique: BTreeSet<_> = names.into_iter().collect();
        assert!(unique.len().saturating_sub(1) <= Id::MAX as usize, "装载身份数超限");
        Self(unique.into_iter().collect())
    }
}

impl DenseIds {
    pub fn resolve(&self, identity: &str) -> Option<Id> {
        self.0.binary_search_by(|name| name.as_str().cmp(identity)).ok().map(|index| index as Id)
    }
    /// 将整数还原为规范身份，用于存档或呈现；不把会话内编号当持久身份。
    pub fn identity(&self, id: Id) -> Option<&str> { self.0.get(id as usize).map(String::as_str) }
}

/// 两个后端共用的装载产物。各域独立从零编号，注册表条目存作 `Scalar::Registry`。
#[derive(Debug, Default)]
pub struct RuntimeIds {
    pub components: DenseIds,
    pub resources: DenseIds,
    pub fields: DenseIds,
    pub entries: DenseIds,
    pub variants: DenseIds,
}
