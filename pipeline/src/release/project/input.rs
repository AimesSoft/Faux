use super::*;

// 只有语法和区间完全由原文字节决定。缓存不进入归档，不携带依赖解析、
// 类型结果和目标绑定。派生时始终在候选的模块清单和来源上重新核对这些信息。
pub(super) type Parsed = Arc<(ast::File, faux::SourceRanges)>;

pub(super) fn parse(path: &str, text: &str) -> Check<Parsed> {
    faux::parse_with_ranges(text)
        .map(Arc::new)
        .map_err(|e| format!("{path}:{e}"))
}

#[derive(Clone)]
pub(super) struct Input {
    pub(super) source: SourceFile,
    pub(super) parsed: Parsed,
}

impl std::ops::Deref for Input {
    type Target = SourceFile;

    fn deref(&self) -> &Self::Target {
        &self.source
    }
}

impl Input {
    pub(super) fn new(source: SourceFile) -> Check<Self> {
        let parsed = parse(&source.path, &source.text)?;
        Ok(Self { source, parsed })
    }

    pub(super) fn revise(&mut self, syntax: &ast::File) -> Check<()> {
        let (text, parsed) = writeback::write(&self.text, &self.parsed, syntax)
            .map_err(|why| format!("{}:{why}", self.path))?;
        self.source.text = text;
        self.parsed = Arc::new(parsed);
        Ok(())
    }
}

impl Document {
    pub(super) fn parse(&self) -> Check<Parsed> {
        self.parsed
            .get_or_init(|| parse(&self.path, &self.text))
            .clone()
    }

    pub(super) fn input(&self) -> Check<Input> {
        let source = SourceFile {
            path: self.path.clone(),
            text: self.text.clone(),
            is_mod: self.is_mod,
        };
        Ok(Input {
            source,
            parsed: self.parse()?,
        })
    }
}

impl Release {
    pub(super) fn original(&self, at: usize, source: &SourceFile) -> Check<Parsed> {
        if let Some(snapshot) = &self.archive.project
            && let Some(doc) = snapshot.documents()?.get(at)
            && doc.text == source.text
        {
            return doc.parse();
        }
        parse(&source.path, &source.text)
    }

    pub(super) fn inputs(&self, files: &[SourceFile]) -> Check<Vec<Input>> {
        let mut known = BTreeMap::new();
        if let Some(snapshot) = &self.archive.project {
            for doc in snapshot.documents()? {
                known.insert(doc.text.as_str(), doc);
            }
        }
        files
            .iter()
            .cloned()
            .map(|source| match known.get(source.text.as_str()) {
                Some(&doc) => Ok(Input {
                    source,
                    parsed: doc.parse()?,
                }),
                None => Input::new(source),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(release: &Release, index: usize) -> &Parsed {
        release.snapshot().unwrap().documents().unwrap()[index]
            .parsed
            .get()
            .unwrap()
            .as_ref()
            .unwrap()
    }

    #[test]
    fn syntax_is_shared_by_exact_bytes_only_and_does_not_pin_the_parent() {
        let source = |name: &str, text: &str| SourceFile {
            path: format!("{name}.fox"),
            text: format!("module {name} : sim\n{text}\n"),
            is_mod: false,
        };
        let base = Release::compile_project(&[
            source("math", "fn factor()->i32 { 2 }"),
            source("quote", "fn read()->i32 { math.factor() }"),
        ])
        .unwrap();
        let old = Arc::downgrade(parsed(&base, 0));
        let mut files = base.project_files().unwrap();
        files[1].path = "nested/quote.fox".into();
        files[0].text = files[0].text.replace("{ 2 }", "{ 4 }");
        let changed = base
            .with_project_files(&files, &BTreeMap::new(), &json!([]))
            .unwrap();
        assert!(!Arc::ptr_eq(parsed(&base, 0), parsed(&changed, 0)));
        assert!(Arc::ptr_eq(parsed(&base, 1), parsed(&changed, 1)));
        drop(base);
        assert!(old.upgrade().is_none());
        assert_eq!(
            changed
                .instantiate()
                .unwrap()
                .invoke("quote::read", &[])
                .unwrap(),
            4
        );
        files[0].text.insert_str(0, "// 备注\r\n");
        let text = changed
            .with_project_files(&files, &BTreeMap::new(), &json!([]))
            .unwrap();
        assert!(!Arc::ptr_eq(parsed(&changed, 0), parsed(&text, 0)));
        assert!(Arc::ptr_eq(parsed(&changed, 1), parsed(&text, 1)));
        assert_eq!(changed.version(), text.version());
        assert_ne!(changed.project_revision(), text.project_revision());
        let reopened = Release::decode_project(&text.encode_project().unwrap()).unwrap();
        assert_eq!(reopened.encode().unwrap(), text.encode().unwrap());
        assert!(!Arc::ptr_eq(parsed(&reopened, 1), parsed(&text, 1)));
        let later = reopened
            .edit(&json!([{"revise":"math::factor","body":"{6}"}]))
            .unwrap();
        assert!(Arc::ptr_eq(parsed(&later, 1), parsed(&reopened, 1)));
        assert_eq!(
            later
                .instantiate()
                .unwrap()
                .invoke("quote::read", &[])
                .unwrap(),
            6
        );
    }
}
