//! 同一执行版本的两份工程各自定位故障。运行时查已核对的对应记录，无需文本前端。
use faux::SourceFile;
use faux_pipeline::{FaultMap, evolution::Error, release::Release};
use serde_json::{Value, json};

fn initial() -> Release {
    Release::compile_project(&[SourceFile {
        path: "math.fox".into(),
        text: "module math : sim\nfn divide(n:i32)->i32 { 42 / n }\n".into(),
        is_mod: false,
    }])
    .unwrap()
}

fn move_file(base: &Release) -> Release {
    let mut files = base.project_files().unwrap();
    files[0].path = "业务/除法.fox".into();
    files[0].text =
        "// 说明\r\nmodule math : sim\r\nfn divide(n:i32)->i32 {\r\n\t42 / n\r\n}\r\n".into();
    let moved = base
        .with_project_files(&files, &Default::default(), &json!([]))
        .unwrap();
    assert_eq!(base.version(), moved.version());
    assert_ne!(base.project_revision(), moved.project_revision());
    Release::decode_project(&moved.encode_project().unwrap()).unwrap()
}

#[test]
fn execution_and_serialized_fault_maps_retain_their_snapshot() {
    let base = initial();
    let moved = move_file(&base);
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let mut diagnostics = Vec::new();
    for (release, path, line, column) in [
        (&moved, "业务/除法.fox", 4, 2),
        (&base, "math.fox", 2, 25),
        (&moved.without_project(), "math.fox", 2, 28),
    ] {
        let mut live = release.instantiate().unwrap();
        let Error::Fault(fault) = live.invoke("math::divide", &[json!(0)]).unwrap_err() else {
            panic!("没有捕获除零故障");
        };
        let loaded = release.load(&script).unwrap();
        let info = loaded.resolve_fault_info(&fault);
        assert_eq!(info.file.as_deref(), Some(path));
        assert_eq!((info.line, info.col), (Some(line), Some(column)));
        assert_eq!(live.revision().loaded().resolve_fault_info(&fault), info);
        let encoded = serde_json::to_value(loaded.fault_map()).unwrap();
        let decoded: FaultMap = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(decoded.resolve_fault_info(&fault), info);
        let report = loaded.dump_fault(fault).unwrap();
        if let Some(revision) = release.project_revision() {
            assert_eq!(encoded["projectRevision"], revision);
            assert_eq!(report["projectRevision"], revision);
            assert_eq!(report["projectSource"]["path"], path);
            let range: std::ops::Range<usize> =
                serde_json::from_value(report["projectSource"]["range"].clone()).unwrap();
            assert_eq!(&release.project_files().unwrap()[0].text[range], "42 / n");
        } else {
            assert!(encoded.get("projectRevision").is_none());
            assert!(report.get("projectSource").is_none());
        }
        diagnostics.push(report["semanticSite"].clone());
    }
    assert!(diagnostics[0] != Value::Null && diagnostics.windows(2).all(|w| w[0] == w[1]));
}
