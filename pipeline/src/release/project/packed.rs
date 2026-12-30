//! 收到的归档先按完整规则核验。运行时只需保留配对身份和不可变的规范字节，
//! 普通工作与导出无需常驻原文索引、语法树和范围表。首次查询和编辑共用一次展开。
use super::*;
use serde_json::value::{RawValue, to_raw_value};
use std::sync::OnceLock;

#[derive(Clone)]
pub(super) enum Files {
    Open(Vec<Document>),
    Packed {
        bytes: Box<RawValue>,
        opened: OnceLock<Check<Vec<Document>>>,
    },
}

impl Serialize for Files {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Open(files) => files.serialize(out),
            Self::Packed { bytes, .. } => bytes.serialize(out),
        }
    }
}

impl<'de> Deserialize<'de> for Files {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Vec::<Document>::deserialize(input).map(Self::Open)
    }
}

impl Snapshot {
    pub(super) fn documents(&self) -> Check<&[Document]> {
        match &self.files {
            Files::Open(files) => Ok(files),
            Files::Packed { bytes, opened } => opened
                .get_or_init(|| decode_document(bytes.get().as_bytes()))
                .as_deref()
                .map_err(Clone::clone),
        }
    }

    // 只给从源码恢复逻辑节点、重建旧索引的构造过程使用。
    pub(super) fn constructing(&mut self) -> Check<&mut [Document]> {
        match &mut self.files {
            Files::Open(files) => Ok(files),
            Files::Packed { .. } => Err("已核验的工程不能原地修改".into()),
        }
    }
}

impl Release {
    pub(in crate::release) fn pack_project(mut self) -> Check<Self> {
        if let Some(project) = &mut Arc::make_mut(&mut self.archive).project {
            let snapshot = Arc::make_mut(project);
            let bytes = to_raw_value(&snapshot.files).map_err(|e| e.to_string())?;
            snapshot.files = Files::Packed {
                bytes,
                opened: OnceLock::new(),
            };
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile() -> Release {
        Release::compile_project(&[SourceFile {
            path: "源/费用.fox".into(),
            text: "// 数量\r\nmodule price : sim\r\nfn cost(x:i32)->i32 { x*2 }\r\n".into(),
            is_mod: false,
        }])
        .unwrap()
    }

    fn is_cold(release: &Release) -> bool {
        matches!(&release.snapshot().unwrap().files, Files::Packed { opened, .. } if opened.get().is_none())
    }

    #[test]
    fn validated_archive_only_opens_sources_on_inspection_or_edit() {
        let project = compile();
        let archive = project.encode().unwrap();
        let source = project.encode_project().unwrap();
        let loaded = Release::decode(&archive).unwrap();
        assert!(is_cold(&loaded));
        loaded.check_project_base(&project).unwrap();
        let _program = loaded.load_program(Default::default()).unwrap();
        let mut live = loaded.instantiate().unwrap();
        assert_eq!(live.invoke("price::cost", &[json!(5)]).unwrap(), 10);
        assert_eq!(live.current_release().unwrap().encode().unwrap(), archive);
        assert_eq!(loaded.encode_project().unwrap(), source);
        assert!(is_cold(&loaded));
        let inspected = loaded.inspect("price::cost").unwrap();
        assert_eq!(inspected, project.inspect("price::cost").unwrap());
        assert!(!is_cold(&loaded));
        assert!(
            loaded.snapshot().unwrap().documents().unwrap()[0]
                .parsed
                .get()
                .is_none()
        );
        assert_eq!(loaded.encode().unwrap(), archive);
        let again = Release::decode(&archive).unwrap();
        let changed = again
            .edit(&json!([{"revise":"price::cost","body":"{x*4}"}]))
            .unwrap();
        assert!(!is_cold(&again));
        let original = &again.snapshot().unwrap().documents().unwrap()[0];
        let first_parse = original.parsed.get().unwrap().as_ref().unwrap();
        assert!(Arc::ptr_eq(first_parse, &original.parse().unwrap()));
        assert_eq!(
            changed.project_files().unwrap()[0].text,
            project.project_files().unwrap()[0]
                .text
                .replace("x*2", "x*4")
        );
        assert_eq!(again.encode().unwrap(), archive);
    }

    #[test]
    fn recomputing_a_source_revision_cannot_bypass_initial_validation() {
        let mut release = compile();
        let snapshot = Arc::make_mut(
            Arc::make_mut(&mut release.archive)
                .project
                .as_mut()
                .unwrap(),
        );
        let doc = &mut snapshot.constructing().unwrap()[0];
        doc.text = doc.text.replace("x*2", "x*9");
        doc.index["content"] = json!(digest(doc.text.as_bytes()));
        snapshot.revision = snapshot.identity().unwrap();
        assert!(Release::decode(&release.encode().unwrap()).is_err());
        assert!(Release::decode_project(&release.encode_project().unwrap()).is_err());
    }
}
