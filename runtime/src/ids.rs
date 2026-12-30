use super::Id;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::collections::BTreeSet;
use std::sync::Arc;

/// 装载期冻结的身份域。输入是完整的规范身份（已含模块或所属注册表），而非显示名。
/// 编号分两段：本体段在前，放本体程序的全部身份；模组段在后，放模组新增的身份；
/// 两段内各自按身份排序、连续编号。本体段的编号只取决于本体程序，与装了哪些模组无关，
/// 所以 AOT 编好的本体镜像可以把本体编号当常量，装载时只核对会话表的本体段与镜像记录的一致。
/// 没有模组时只有本体段。编号只在当前已链接会话内有意义；
/// `resolve` 仅用于装载或跨表示转换，执行形和原生区域只保存解析后的整数。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DenseIds {
    names: Arc<[String]>,
    /// 本体段的长度；`names[..base]` 与 `names[base..]` 各自有序。
    base: usize,
}

impl<'de> Deserialize<'de> for DenseIds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename = "DenseIds")]
        struct Raw {
            names: Arc<[String]>,
            base: usize,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.base > raw.names.len() {
            return Err(de::Error::custom(format!(
                "DenseIds base ({}) exceeds names.len() ({})",
                raw.base,
                raw.names.len()
            )));
        }
        if raw.names.len().saturating_sub(1) > Id::MAX as usize {
            return Err(de::Error::custom("DenseIds length exceeds Id::MAX"));
        }
        let (core, added) = raw.names.split_at(raw.base);
        if !core.windows(2).all(|pair| pair[0] < pair[1])
            || !added.windows(2).all(|pair| pair[0] < pair[1])
            || added.iter().any(|name| core.binary_search(name).is_ok())
        {
            return Err(de::Error::custom(
                "DenseIds segments must be strictly sorted and disjoint",
            ));
        }
        Ok(Self {
            names: raw.names,
            base: raw.base,
        })
    }
}

impl FromIterator<String> for DenseIds {
    /// 只有本体段的身份域。
    fn from_iter<T: IntoIterator<Item = String>>(names: T) -> Self {
        let unique: BTreeSet<_> = names.into_iter().collect();
        assert!(unique.len().saturating_sub(1) <= Id::MAX as usize, "装载身份数超限");
        let names: Arc<[String]> = unique.into_iter().collect();
        Self { base: names.len(), names }
    }
}

impl DenseIds {
    /// 本体段沿用 `base` 的全部身份和编号，其余身份按序接在后面。
    pub fn layered(base: &Self, names: impl IntoIterator<Item = String>) -> Self {
        assert_eq!(base.base, base.names.len(), "本体编号表只有本体段");
        let added: BTreeSet<_> = names.into_iter().filter(|name| base.resolve(name).is_none()).collect();
        assert!((base.names.len() + added.len()).saturating_sub(1) <= Id::MAX as usize, "装载身份数超限");
        let names: Arc<[String]> = base.names.iter().cloned().chain(added).collect();
        Self { base: base.names.len(), names }
    }
    /// 按会话编号遍历，包含当前版本已撤下、仍在本体镜像中占号的身份。
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (Id, &str)> {
        self.names.iter().enumerate().map(|(id, name)| (id as Id, name.as_str()))
    }
    pub fn resolve(&self, identity: &str) -> Option<Id> {
        let (core, added) = self.names.split_at(self.base);
        core.binary_search_by(|name| name.as_str().cmp(identity)).map(|index| index as Id)
            .or_else(|_| added.binary_search_by(|name| name.as_str().cmp(identity)).map(|index| (self.base + index) as Id))
            .ok()
    }
    /// 将整数还原为规范身份，用于存档或呈现；不把会话内编号当持久身份。
    pub fn identity(&self, id: Id) -> Option<&str> { self.names.get(id as usize).map(String::as_str) }
    /// 本段身份是否逐个、按同一编号出现在 `self` 的本体段。
    fn keeps(&self, base: &Self) -> bool {
        self.names.get(..base.names.len()) == Some(&base.names[..])
    }
}

/// 两个后端共用的装载产物。各域独立从零编号，注册表条目存作 `Scalar::Registry`。
/// 装载器用会话借出的 `&RuntimeIds` 解析符号；若须在入口闭包中持有，克隆本值即可，
/// 五个身份域都只增加引用计数，不重新编号或复制字符串。内容相等可用于拒绝编号不符的镜像，
/// 不能以内容相等代替装载、布局或执行形版本检查。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
        Arc::ptr_eq(&self.components.names, &other.components.names)
            && Arc::ptr_eq(&self.resources.names, &other.resources.names)
            && Arc::ptr_eq(&self.fields.names, &other.fields.names)
            && Arc::ptr_eq(&self.entries.names, &other.entries.names)
            && Arc::ptr_eq(&self.variants.names, &other.variants.names)
    }

    /// 以 `base`（本体程序的编号）为本体段重新编号本会话的身份，模组新增的接在各域后段。
    pub fn layered(&self, base: &Self) -> Self {
        let layer = |base: &DenseIds, session: &DenseIds| DenseIds::layered(base, session.names.iter().cloned());
        Self {
            components: layer(&base.components, &self.components),
            resources: layer(&base.resources, &self.resources),
            fields: layer(&base.fields, &self.fields),
            entries: layer(&base.entries, &self.entries),
            variants: layer(&base.variants, &self.variants),
        }
    }

    /// 本会话五个域的本体段是否与 `base` 逐个、同号一致。镜像按本体编号编进常量时，
    /// 装载前用它核对；不一致整份镜像不能用。
    pub fn keeps(&self, base: &Self) -> bool {
        self.components.keeps(&base.components) && self.resources.keeps(&base.resources)
            && self.fields.keeps(&base.fields) && self.entries.keeps(&base.entries) && self.variants.keeps(&base.variants)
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

    #[test]
    fn base_identities_keep_their_numbers_when_mods_add_more() {
        let base = RuntimeIds {
            entries: ["salt".to_owned(), "glowweed".to_owned()].into_iter().collect(),
            ..RuntimeIds::default()
        };
        // 模组加的 inkweed 按名字排在本体两项之间，但编号接在本体段之后。
        let session = RuntimeIds {
            entries: ["salt".to_owned(), "inkweed".to_owned(), "glowweed".to_owned(), "dew".to_owned()].into_iter().collect(),
            ..RuntimeIds::default()
        }.layered(&base);
        assert_eq!(base.entries.resolve("glowweed"), Some(0));
        assert_eq!(base.entries.resolve("salt"), Some(1));
        assert_eq!(session.entries.resolve("glowweed"), Some(0));
        assert_eq!(session.entries.resolve("salt"), Some(1));
        assert_eq!(session.entries.resolve("dew"), Some(2));
        assert_eq!(session.entries.resolve("inkweed"), Some(3));
        assert_eq!(session.entries.identity(3), Some("inkweed"));
        assert_eq!(session.entries.resolve("missing"), None);
        assert!(session.keeps(&base));
        // 不分段地重排会把本体编号挪走，核对不通过。
        let flat = RuntimeIds {
            entries: ["salt".to_owned(), "inkweed".to_owned(), "glowweed".to_owned(), "dew".to_owned()].into_iter().collect(),
            ..RuntimeIds::default()
        };
        assert!(!flat.keeps(&base));
        assert!(base.keeps(&base));
    }

    #[test]
    fn serde_json_roundtrip_for_dense_and_runtime_ids() {
        let base = RuntimeIds {
            components: ["core::Pos".to_owned(), "core::Vel".to_owned()].into_iter().collect(),
            resources: ["core::Clock".to_owned()].into_iter().collect(),
            fields: ["x".to_owned(), "y".to_owned()].into_iter().collect(),
            entries: ["glowweed".to_owned(), "salt".to_owned()].into_iter().collect(),
            variants: ["None".to_owned(), "Some".to_owned()].into_iter().collect(),
        };
        let session = RuntimeIds {
            components: ["core::Pos".to_owned(), "core::Vel".to_owned(), "mod::Aura".to_owned()]
                .into_iter()
                .collect(),
            resources: ["core::Clock".to_owned(), "mod::Weather".to_owned()].into_iter().collect(),
            fields: ["x".to_owned(), "y".to_owned(), "alpha".to_owned()].into_iter().collect(),
            entries: [
                "salt".to_owned(),
                "inkweed".to_owned(),
                "glowweed".to_owned(),
                "dew".to_owned(),
            ]
            .into_iter()
            .collect(),
            variants: ["None".to_owned(), "Some".to_owned(), "Extra".to_owned()]
                .into_iter()
                .collect(),
        }
        .layered(&base);

        let empty_json = serde_json::to_string(&DenseIds::default()).unwrap();
        let empty_back: DenseIds = serde_json::from_str(&empty_json).unwrap();
        assert_eq!(empty_back, DenseIds::default());

        let json = serde_json::to_string(&session).unwrap();
        let decoded: RuntimeIds = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, session);
        assert!(decoded.keeps(&base));
        assert_eq!(decoded.entries.resolve("glowweed"), Some(0));
        assert_eq!(decoded.entries.resolve("salt"), Some(1));
        assert_eq!(decoded.entries.resolve("dew"), Some(2));
        assert_eq!(decoded.entries.resolve("inkweed"), Some(3));
        assert_eq!(decoded.entries.identity(2), Some("dew"));
        assert_eq!(decoded.fields.resolve("alpha"), Some(2));
    }

    #[test]
    fn serde_json_rejects_corrupted_dense_ids() {
        let base_oob = r#"{"names":["a","b"],"base":3}"#;
        let err = serde_json::from_str::<DenseIds>(base_oob).unwrap_err();
        assert!(err.to_string().contains("base"));

        let empty_base_oob = r#"{"names":[],"base":1}"#;
        assert!(serde_json::from_str::<DenseIds>(empty_base_oob).is_err());

        let unsorted_core = r#"{"names":["b","a"],"base":2}"#;
        assert!(serde_json::from_str::<DenseIds>(unsorted_core).is_err());

        let unsorted_added = r#"{"names":["a","z","m"],"base":1}"#;
        assert!(serde_json::from_str::<DenseIds>(unsorted_added).is_err());

        let duplicate_across_segments = r#"{"names":["a","b","a"],"base":2}"#;
        assert!(serde_json::from_str::<DenseIds>(duplicate_across_segments).is_err());
    }
}
