use super::Id;
use std::collections::BTreeSet;
use std::sync::Arc;

/// 装载期冻结的身份域。输入是完整的规范身份（已含模块或所属注册表），
/// 而非显示名。按身份排序后从零编号；编号只在当前已链接会话内有意义。
/// `resolve` 仅用于装载或跨表示转换，执行形和原生区域只保存解析后的整数。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DenseIds(Arc<[String]>);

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
/// 装载器用会话借出的 `&RuntimeIds` 解析符号；若须在入口闭包中持有，克隆本值即可，
/// 五个身份域都只增加引用计数，不重新编号或复制字符串。内容相等可用于拒绝编号不符的镜像，
/// 不能以内容相等代替装载、布局或执行形版本检查。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeIds {
    pub components: DenseIds,
    pub resources: DenseIds,
    pub fields: DenseIds,
    pub entries: DenseIds,
    pub variants: DenseIds,
}

impl RuntimeIds {
    /// 判断两个装载产物是否借用或克隆自同一组会话表，耗时与身份数量无关。
    /// 原生直接版在降级时保留会话表的克隆，普通桥在挂接时用此方法核对，
    /// 再用会话表解释整数。独立序列化的镜像须在装载时验证编号内容，
    /// 并重新绑定到会话表；此方法不验证布局或恢复版本。
    pub fn shares_tables_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.components.0, &other.components.0)
            && Arc::ptr_eq(&self.resources.0, &other.resources.0)
            && Arc::ptr_eq(&self.fields.0, &other.fields.0)
            && Arc::ptr_eq(&self.entries.0, &other.entries.0)
            && Arc::ptr_eq(&self.variants.0, &other.variants.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_ids_share_the_session_tables() {
        let ids = RuntimeIds {
            components: ["潮庭::Reef".to_owned(), "潮庭::Mote".to_owned()].into_iter().collect(),
            ..RuntimeIds::default()
        };
        let linked = ids.clone();
        assert!(ids.shares_tables_with(&linked));
        let rebuilt = RuntimeIds { components: ["潮庭::Reef".to_owned(), "潮庭::Mote".to_owned()].into_iter().collect(), ..ids.clone() };
        assert_eq!(ids, rebuilt);
        assert!(!ids.shares_tables_with(&rebuilt));
        drop(ids);
        assert_eq!(linked.components.resolve("潮庭::Reef"), Some(1));
        let changed = RuntimeIds { components: ["潮庭::Reef".to_owned()].into_iter().collect(), ..RuntimeIds::default() };
        assert_ne!(linked, changed);
    }
}
