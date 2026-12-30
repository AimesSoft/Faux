//! 发布物的行列号和引入路径属于逻辑定义。工程查询另给本次快照的相对路径和
//! 原文字节区间。注释、换行和文件移动可以只改变这里的 projectSource。
use super::*;

impl Release {
    pub(crate) fn stamp(&self, item: &mut Value) {
        if let Some(revision) = self.project_revision() {
            item["projectRevision"] = json!(revision);
        }
    }

    fn project_definition(&self, name: &str) -> Option<(&str, &Value)> {
        // 扩展字段的限定名以类型开头。应查字段实际的贡献模块。
        let pkg = self.origins.get(name)?.get("module")?.as_str()?;
        let at = self.modules().iter().position(|module| module.pkg == pkg)?;
        let (path, index) = self.source_mapping(at)?;
        let def = index.get("definitions")?.get(name)?;
        Some((path, def))
    }

    pub(in crate::release) fn project_site(&self, owner: &str, key: &str) -> Option<Value> {
        self.project_revision()?;
        let (path, def) = self.project_definition(owner)?;
        let range = Self::site_range(def, key)?;
        Some(json!({"path":path, "range":range}))
    }

    pub(in crate::release) fn site_range<'a>(def: &'a Value, key: &str) -> Option<&'a Value> {
        let range = if key == "$entry" {
            def.get("clauseRange").or_else(|| def.get("range"))?
        } else {
            let sites = def.get("sites")?.as_array()?;
            let i = sites
                .binary_search_by(|record| record["key"].as_str().cmp(&Some(key)))
                .ok()?;
            sites[i].get("range")?
        };
        (!range.is_null()).then_some(range)
    }

    pub(super) fn project_order(&self, owner: &str, i: usize) -> Option<Value> {
        self.project_revision()?;
        let (path, def) = self.project_definition(owner)?;
        let range = def.get("orderRanges")?.get(i)?;
        Some(json!({"path":path, "range":range}))
    }

    fn site_list(&self, name: &str, items: &mut Value) {
        if let Some(items) = items.as_array_mut() {
            for item in items {
                if let Some(key) = item["key"].as_str()
                    && let Some(location) =
                        self.project_site(item["owner"].as_str().unwrap_or(name), key)
                {
                    item["projectSource"] = location;
                }
            }
        }
    }

    pub(in crate::release) fn annotate_query(&self, name: &str, result: &mut Value) {
        if self.project_revision().is_none() {
            return;
        }
        self.stamp(result);
        if let Some(at) = result.get("index").and_then(Value::as_u64)
            && let Some((path, _)) = self.source_mapping(at as usize)
        {
            result["projectSource"] = json!({"path":path});
        }
        let Some((path, def)) = self.project_definition(name) else {
            return;
        };
        let mut source = json!({"path":path});
        for field in [
            "range",
            "selectorRange",
            "targetRange",
            "conditionRange",
            "clauseRange",
        ] {
            if let Some(value) = def.get(field) {
                source[field] = value.clone();
            }
        }
        result["projectSource"] = source;
        // 词法索引包括没有独立执行节点的签名和标注。它们不进入供补丁使用的 uses。
        let mut references = Vec::new();
        for i in 0..self.modules().len() {
            if let Some((path, index)) = self.source_mapping(i)
                && let Some(items) = index["lexical"].as_array()
            {
                for item in items.iter().filter(|item| item["target"] == name) {
                    references
                        .push(json!({"path":path, "range":item["range"],"node":item["node"]}));
                }
            }
        }
        result["lexicalUses"] = Value::Array(references);
        if let Some(choice) = def.get("explicitlyRetargeted") {
            result["explicitlyRetargeted"] = choice.clone();
        }
        if let Some(orders) = result.get_mut("order").and_then(Value::as_array_mut) {
            for (i, order) in orders.iter_mut().enumerate() {
                if let Some(location) = self.project_order(name, i) {
                    order["projectSource"] = location;
                }
            }
        }
        if let Some(target) = result.get_mut("editableTarget")
            && let (Some(owner), Some(key)) = (target["owner"].as_str(), target["key"].as_str())
            && let Some(location) = self.project_site(owner, key)
        {
            // editableTarget 仍可原样用作编辑地址。
            result["targetSource"] = location;
        }
        for field in [
            "sites",
            "uses",
            "defaultUses",
            "layers",
            "unknown",
            "registrations",
            "registryChecks",
        ] {
            if let Some(items) = result.get_mut(field) {
                self.site_list(name, items);
            }
        }
        if let Some(writers) = result.get_mut("writers") {
            for field in ["possible", "unknown"] {
                if let Some(items) = writers.get_mut(field) {
                    self.site_list(name, items);
                }
            }
        }
        if let Some(arguments) = result
            .get_mut("defaultArguments")
            .and_then(Value::as_object_mut)
        {
            for arg in arguments.values_mut() {
                if let Some(uses) = arg.get_mut("uses") {
                    self.site_list(name, uses);
                }
            }
        }
    }
}
